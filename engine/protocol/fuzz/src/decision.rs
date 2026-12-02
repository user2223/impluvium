// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Decisions of the protected Rust input on saved files, in a form the
//! independent TypeScript reader can reproduce line by line. A decision is
//! accept or reject with reason and field, plus the semantic result:
//! the projected field values, the number of valid signatures, or the number
//! of warnings. The saved layout is `<class>/<name>/<file>.bin` with class
//! `binary` or `json` (name: message), or `envelope` (name: payload type).

use crate::{case::digest, testkeys};
use impluvium_protocol::{
    decode::{self, Diagnostic, InputLimit, Projection, Value as Projected},
    limits::{Kind, MessageKind, Occurrence},
    manifest::{self, Profile},
};
use serde_json::{Map, Value, json};
use std::{io::Read, path::Path};

/// Input bound shared with the reference reader; larger files are skipped by both.
pub const LIMIT: usize = 65_536;

fn preserve_enum(field: &str) -> bool {
    matches!(
        field,
        "Header.hash_algorithm"
            | "Chunking.algorithm"
            | "Entry.type"
            | "ReleaseDescriptor.kind"
            | "LaunchOption.platform"
            | "SetupStep.platform"
            | "VersionSummary.kind"
    )
}

/// The known fields of a projection as JSON, with defaults filled in.
pub fn observation(projection: &Projection) -> Value {
    let mut object = Map::new();
    for rule in projection.message.fields() {
        let values: Vec<_> = projection
            .fields
            .iter()
            .filter(|(number, _)| *number == rule.number)
            .filter_map(|(_, value)| {
                if let Kind::Enum(values) = rule.kind {
                    let unknown = match value {
                        Projected::Enum(number) => !values.iter().any(|(_, known)| known == number),
                        Projected::UnknownEnumName(_) => true,
                        _ => false,
                    };
                    if unknown && rule.occurrence == Occurrence::Repeated {
                        return None;
                    }
                    if unknown && !preserve_enum(rule.diagnostic) {
                        return Some(json!(0));
                    }
                }
                Some(match value {
                    Projected::Uint32(n) => json!(n),
                    Projected::Uint64(n) => json!(n.to_string()),
                    Projected::Int32(n) | Projected::Enum(n) => json!(n),
                    Projected::Int64(n) => json!(n.to_string()),
                    Projected::Bool(b) => json!(b),
                    Projected::String(s) => json!(s),
                    Projected::Bytes(b) => json!(hex::encode(b)),
                    // The reference reader keeps an unknown name of a version kind as an
                    // object and any other preserved unknown name as the bare string.
                    Projected::UnknownEnumName(name)
                        if rule.diagnostic == "VersionSummary.kind" =>
                    {
                        json!({"unknownName": name})
                    }
                    Projected::UnknownEnumName(name) => json!(name),
                    Projected::Message(message) => observation(message),
                    Projected::MapEntry(key, value) => json!({"key": key, "value": value}),
                })
            })
            .collect();
        let value = if matches!(rule.occurrence, Occurrence::Repeated | Occurrence::Map) {
            Value::Array(values)
        } else if let Some(value) = values.into_iter().next() {
            value
        } else {
            match rule.kind {
                Kind::Message(_) => continue,
                Kind::String | Kind::Bytes => json!(""),
                Kind::Bool => json!(false),
                Kind::Uint64 | Kind::Int64 => json!("0"),
                _ => json!(0),
            }
        };
        object.insert(rule.name.to_owned(), value);
    }
    Value::Object(object)
}

fn rejection(diagnostic: Diagnostic) -> Value {
    json!({
        "accepted": false,
        "reason": format!("{:?}", diagnostic.reason),
        "field": diagnostic.field,
    })
}

/// Raw binary profile and projection of a message.
pub fn binary(kind: MessageKind, bytes: &[u8]) -> Value {
    match decode::project_binary(kind, bytes, InputLimit::body(LIMIT)) {
        Ok(projection) => json!({"accepted": true, "value": observation(&projection)}),
        Err(diagnostic) => rejection(diagnostic),
    }
}

/// Raw JSON profile and projection of a message.
pub fn json(kind: MessageKind, bytes: &[u8]) -> Value {
    match decode::project_json(kind, bytes, InputLimit::body(LIMIT)) {
        Ok(projection) => json!({"accepted": true, "value": observation(&projection)}),
        Err(diagnostic) => rejection(diagnostic),
    }
}

/// Envelope authentication under the fixed keys, then the payload's raw profile.
pub fn envelope(purpose: usize, bytes: &[u8]) -> Value {
    let found = match testkeys::authenticate(purpose, bytes) {
        Ok(found) => found,
        Err(diagnostic) => return rejection(diagnostic),
    };
    let payload = if found.length == 0 {
        &[][..]
    } else {
        &bytes[found.offset..found.offset + found.length]
    };
    let limit = InputLimit::payload(testkeys::payload_limit(purpose));
    match decode::project_binary(testkeys::payload_kind(purpose), payload, limit) {
        Ok(_) => json!({"accepted": true, "validKeys": found.valid_keys}),
        Err(diagnostic) => rejection(diagnostic),
    }
}

/// Full manifest verification (base profile): envelope, payload, semantics.
pub fn manifest_document(bytes: &[u8]) -> Value {
    match manifest::verify(bytes, &testkeys::keys().content, Profile::Base) {
        Ok((_, warnings)) => json!({"accepted": true, "warnings": warnings.len()}),
        Err(diagnostic) => rejection(diagnostic),
    }
}

/// Relative paths (with `/`) of all saved inputs below `root`, sorted bytewise.
pub fn saved_inputs(root: &Path) -> Result<Vec<String>, String> {
    if !root.is_dir() {
        return Err(format!("{} is not a readable directory", root.display()));
    }
    let mut found = Vec::new();
    // A class directory may be absent; one that exists must be readable throughout.
    let read = |path: &Path| -> Result<Option<Vec<std::fs::DirEntry>>, String> {
        match std::fs::read_dir(path) {
            Ok(entries) => entries
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    };
    for class in ["binary", "json", "envelope"] {
        for name in read(&root.join(class))?.unwrap_or_default() {
            let Some(name_text) = name.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let files = read(&name.path())?
                .ok_or_else(|| format!("{class}/{name_text} vanished while listing"))?;
            for file in files {
                if let Some(file_text) = file.file_name().to_str()
                    && file_text.ends_with(".bin")
                {
                    found.push(format!("{class}/{name_text}/{file_text}"));
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The decisions for one saved input: `(stage, decision)` pairs.
pub fn decide(root: &Path, relative: &str) -> Result<Vec<(&'static str, Value)>, String> {
    let parts: Vec<&str> = relative.split('/').collect();
    let [class, name, _file] = parts.as_slice() else {
        return Err(format!("unexpected layout: {relative}"));
    };
    // At most one byte more than the bound is read, to classify larger files.
    let mut bytes = Vec::new();
    std::fs::File::open(root.join(relative))
        .and_then(|file| file.take(LIMIT as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{relative}: {e}"))?;
    let stages: &[&'static str] = match *class {
        "binary" => &["binary"],
        "json" => &["json"],
        _ if *name == "manifest" => &["envelope", "document"],
        _ => &["envelope"],
    };
    let mut out = Vec::new();
    for stage in stages {
        let decision = if bytes.len() > LIMIT {
            json!({"skipped": "too_large"})
        } else {
            match *stage {
                "binary" | "json" => {
                    let kind = MessageKind::from_name(name)
                        .ok_or_else(|| format!("unknown message in {relative}"))?;
                    if *stage == "binary" {
                        binary(kind, &bytes)
                    } else {
                        json(kind, &bytes)
                    }
                }
                other => {
                    let purpose = testkeys::purpose_index(name)
                        .ok_or_else(|| format!("unknown payload type in {relative}"))?;
                    if other == "envelope" {
                        envelope(purpose, &bytes)
                    } else {
                        manifest_document(&bytes)
                    }
                }
            }
        };
        out.push((*stage, decision));
    }
    Ok(out)
}

/// One JSON line per decision, sorted by input then stage.
pub fn dump(root: &Path) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for relative in saved_inputs(root)? {
        for (stage, decision) in decide(root, &relative)? {
            let mut line = match decision {
                Value::Object(map) => map,
                other => return Err(format!("decision is not an object: {other}")),
            };
            line.insert("input".to_owned(), json!(relative));
            line.insert("stage".to_owned(), json!(stage));
            lines.push(Value::Object(line).to_string());
        }
    }
    Ok(lines)
}

/// The file name of a saved input.
pub fn file_name(bytes: &[u8]) -> String {
    format!("{:016x}.bin", digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejections_carry_reason_and_field() {
        // A repeated singular field of the envelope.
        let wire = [0x0a, 0x01, b'a', 0x0a, 0x01, b'b'];
        let decision = binary(MessageKind::Envelope, &wire);
        assert_eq!(decision["accepted"], false);
        assert!(decision["reason"].is_string() && decision["field"].is_string());
    }

    #[test]
    fn accepted_projections_list_known_fields() {
        let wire = [0x0a, 0x01, b'a'];
        let decision = binary(MessageKind::Envelope, &wire);
        assert_eq!(decision["accepted"], true);
        assert_eq!(decision["value"]["payload_type"], "a");
    }

    #[test]
    fn projections_use_the_reference_representation() {
        let map = json(MessageKind::Command, br#"{"env":{"A":"B"}}"#);
        assert_eq!(map["accepted"], true, "{map}");
        assert_eq!(map["value"]["env"], json!([{"key": "A", "value": "B"}]));
        let header = json(
            MessageKind::Header,
            br#"{"hashAlgorithm":"NO_SUCH_ALGORITHM"}"#,
        );
        assert_eq!(header["accepted"], true, "{header}");
        assert_eq!(header["value"]["hash_algorithm"], "NO_SUCH_ALGORITHM");
    }

    #[test]
    fn valid_envelopes_report_their_signatures() {
        let signed = testkeys::sign(3, b"").unwrap();
        let decision = envelope(3, &signed);
        assert_eq!(decision["accepted"], true);
        assert_eq!(decision["validKeys"], 1);
    }

    #[test]
    fn file_names_depend_on_content() {
        assert_ne!(file_name(b"a"), file_name(b"b"));
        assert!(file_name(b"a").ends_with(".bin"));
    }
}
