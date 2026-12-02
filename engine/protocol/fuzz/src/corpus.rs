// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! The seed corpus. It is read from the checked-in negative and vector corpus
//! at run time (no copy that could drift), plus a few synthetic seeds that
//! make every target start from something, plus saved regression cases.
//! Inputs given only as recipes are skipped; the recipes describe very large
//! or highly repetitive bodies that bounded fuzzing does not need.

use crate::{
    case::{Case, CaseFile, Input},
    targets::Target,
    testkeys,
};
use impluvium_protocol::limits::MessageKind;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The default bound for one input, in bytes.
pub const MAX_INPUT: usize = 65_536;

const TEXT_SEEDS: [&str; 18] = [
    "",
    "a",
    "dir/file.txt",
    "dir//file",
    "/absolute",
    "../escape",
    "dir/./file",
    "C:\\drive",
    "back\\slash",
    "CON",
    "aux.txt",
    "trailing.",
    "trailing ",
    "caf\u{e9}/CAF\u{c9}",
    "\u{202e}rtl",
    "ABCD-EFGH",
    "ab cd-ef gh",
    "link\n../target",
];

pub fn testdata_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata")
}

pub fn regressions_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("regressions")
}

fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn hex_field(input: &Value, key: &str, max: usize) -> Option<Vec<u8>> {
    let bytes = hex::decode(input.get(key)?.as_str()?).ok()?;
    (bytes.len() <= max).then_some(bytes)
}

/// The payload (field 2) of a signed envelope, if the front of it parses.
pub fn envelope_payload(bytes: &[u8]) -> Option<Vec<u8>> {
    for (start, end) in crate::mutate::fields(bytes) {
        let mut at = start;
        let tag = crate::mutate::varint(&bytes[..end], &mut at)?;
        if tag == (2 << 3) | 2 {
            let length = usize::try_from(crate::mutate::varint(&bytes[..end], &mut at)?).ok()?;
            return bytes.get(at..at.checked_add(length)?).map(<[u8]>::to_vec);
        }
    }
    None
}

fn add_case(case: &Value, max: usize, out: &mut Vec<Case>) {
    let Some(input) = case.get("input") else {
        return;
    };
    if let Some(kind) = input
        .get("message")
        .and_then(Value::as_str)
        .and_then(MessageKind::from_name)
    {
        if let Some(bytes) = hex_field(input, "wireHex", max) {
            out.push(Case::new(Input::Binary, kind, 0, bytes));
        }
        if let Some(bytes) = hex_field(input, "rawJsonHex", max) {
            out.push(Case::new(Input::Json, kind, 0, bytes));
        }
    }
    let purpose = input
        .get("purpose")
        .and_then(Value::as_str)
        .and_then(testkeys::purpose_index);
    if let (Some(purpose), Some(bytes)) = (purpose, hex_field(input, "envelopeHex", max)) {
        if let Some(payload) = envelope_payload(&bytes) {
            let kind = testkeys::payload_kind(purpose);
            out.push(Case::new(Input::Payload, kind, purpose as u8, payload));
        }
        out.push(Case::new(
            Input::Envelope,
            MessageKind::Envelope,
            purpose as u8,
            bytes,
        ));
    }
}

/// Seeds from the checked-in vector and negative corpus.
pub fn load_testdata(dir: &Path, max: usize) -> Result<Vec<Case>, String> {
    let index = read_json(&dir.join("INDEX.json"))?;
    let groups = index
        .get("groups")
        .and_then(Value::as_array)
        .ok_or("INDEX.json has no groups")?;
    let mut cases = Vec::new();
    for group in groups {
        let Some(file) = group.get("file").and_then(Value::as_str) else {
            continue;
        };
        let wanted = ["profile-", "behavior-", "signed-", "diagnostic-", "large-"]
            .iter()
            .any(|prefix| file.starts_with(*prefix));
        if !wanted || file.contains('/') || file.contains('\\') {
            continue;
        }
        let shard = read_json(&dir.join(file))?;
        for case in shard
            .get("cases")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
        {
            add_case(case, max, &mut cases);
        }
    }
    Ok(cases)
}

/// Synthetic seeds: every message kind empty in both codecs, a validly signed
/// empty envelope per payload type, and path-like text.
pub fn builtin() -> Vec<Case> {
    let mut cases = Vec::new();
    for kind in MessageKind::ALL {
        cases.push(Case::new(Input::Binary, *kind, 0, Vec::new()));
        cases.push(Case::new(Input::Json, *kind, 0, b"{}".to_vec()));
    }
    for purpose in 0..testkeys::PURPOSES.len() {
        let kind = testkeys::payload_kind(purpose);
        cases.push(Case::new(Input::Payload, kind, purpose as u8, Vec::new()));
        if let Some(signed) = testkeys::sign(purpose, b"") {
            let envelope = MessageKind::Envelope;
            cases.push(Case::new(Input::Envelope, envelope, purpose as u8, signed));
        }
    }
    for text in TEXT_SEEDS {
        cases.push(Case::new(
            Input::Text,
            MessageKind::Envelope,
            0,
            text.as_bytes().to_vec(),
        ));
    }
    cases
}

/// Saved case files in a directory (`*.case`), sorted by file name.
pub fn load_files(dir: &Path) -> Result<Vec<CaseFile>, String> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "case"))
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files
        .iter()
        .map(|path| {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Case::parse_file(&text).map_err(|e| format!("{}: {e}", path.display()))
        })
        .collect()
}

/// Saved cases in a directory with the target each names and the decision its
/// `expect:` line asks for, if any.
pub fn load_expecting(dir: &Path) -> Result<Vec<(String, Case, Option<String>)>, String> {
    Ok(load_files(dir)?
        .into_iter()
        .map(|file| (file.target, file.case, file.expect))
        .collect())
}

/// Saved cases in a directory (`*.case`), sorted by file name, with the target each names.
pub fn load_cases(dir: &Path) -> Result<Vec<(String, Case)>, String> {
    Ok(load_expecting(dir)?
        .into_iter()
        .map(|(target, case, _)| (target, case))
        .collect())
}

/// Every seed the checked-in data offers: synthetic, vector corpus, regressions.
pub fn all_seeds(max: usize) -> Result<Vec<Case>, String> {
    let mut seeds = builtin();
    seeds.extend(load_testdata(&testdata_dir(), max)?);
    seeds.extend(
        load_cases(&regressions_dir())?
            .into_iter()
            .map(|(_, case)| case),
    );
    // The bound applies to every seed, however it was made.
    seeds.retain(|case| case.payload.len() <= max);
    Ok(seeds)
}

/// The seeds a target consumes.
pub fn for_target(target: &Target, seeds: &[Case]) -> Vec<Case> {
    seeds
        .iter()
        .filter(|case| target.inputs.contains(&case.input))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_payload_reads_field_two() {
        // payload type a and payload xyz
        let bytes = [0x0a, 0x01, b'a', 0x12, 0x03, b'x', b'y', b'z'];
        assert_eq!(envelope_payload(&bytes), Some(b"xyz".to_vec()));
        assert_eq!(envelope_payload(&[0x0a, 0x01, b'a']), None);
        assert_eq!(envelope_payload(&[]), None);
    }

    #[test]
    fn synthetic_seeds_cover_every_target() {
        let seeds = builtin();
        for target in crate::targets::TARGETS {
            assert!(!for_target(target, &seeds).is_empty(), "{}", target.name);
        }
    }
}
