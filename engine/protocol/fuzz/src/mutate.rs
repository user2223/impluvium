// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Deterministic input mutation: byte-level edits plus edits at the level of
//! wire fields and JSON members, where duplicate fields, split messages,
//! alias pairs, wrong wire types and unknown extensions come from.

use crate::{
    case::{Case, Input},
    generate,
    rng::Rng,
};
use impluvium_protocol::limits::MessageKind;

const BYTES: [u8; 16] = [
    0, 1, 0x7f, 0x80, 0xff, b'"', b'{', b'}', b',', b':', b'\\', b'[', b']', 0x0a, 0x12, 0x1a,
];
const JSON_VALUES: [&str; 9] = [
    "0", "\"\"", "null", "[]", "{}", "\"x\"", "-1", "1e400", "true",
];
const TEXT_PARTS: [&str; 10] = [
    "/", "..", "\\", ":", "\u{0}", "\u{e9}", "\u{202e}", "CON", " ", "a.",
];

pub fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for index in 0..10 {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// Byte ranges of the well-formed top-level fields at the front of wire bytes.
pub fn fields(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let Some(tag) = varint(bytes, &mut at) else {
            break;
        };
        let end = match tag & 7 {
            0 => varint(bytes, &mut at).map(|_| at),
            1 => Some(at + 8),
            5 => Some(at + 4),
            2 => varint(bytes, &mut at)
                .and_then(|length| usize::try_from(length).ok())
                .and_then(|length| at.checked_add(length)),
            _ => None,
        };
        match end {
            Some(end) if end <= bytes.len() => {
                found.push((start, end));
                at = end;
            }
            _ => break,
        }
    }
    found
}

fn wire_input(input: Input) -> bool {
    matches!(input, Input::Binary | Input::Envelope | Input::Payload)
}

fn insert_all(bytes: &mut Vec<u8>, at: usize, extra: &[u8]) {
    let tail = bytes.split_off(at.min(bytes.len()));
    bytes.extend_from_slice(extra);
    bytes.extend(tail);
}

/// Apply one to four edits, then cap the length.
pub fn mutate(rng: &mut Rng, case: &mut Case, donors: &[Case], max_len: usize) {
    for _ in 0..=rng.below(4) {
        apply(rng, case, donors);
    }
    case.payload.truncate(max_len);
}

fn apply(rng: &mut Rng, case: &mut Case, donors: &[Case]) {
    let mut bytes = std::mem::take(&mut case.payload);
    let length = bytes.len();
    match rng.below(14) {
        0 if length > 0 => {
            let at = rng.below(length);
            bytes[at] ^= 1 << rng.below(8);
        }
        1 if length > 0 => {
            let at = rng.below(length);
            bytes[at] = if rng.chance(2) {
                *rng.pick(&BYTES)
            } else {
                rng.byte()
            };
        }
        3 if length > 0 => {
            let start = rng.below(length);
            let end = (start + 1 + rng.below(16)).min(length);
            bytes.drain(start..end);
        }
        4 if length > 0 => {
            let start = rng.below(length);
            let end = (start + 1 + rng.below(32)).min(length);
            let piece = bytes[start..end].to_vec();
            let at = rng.below(length + 1);
            insert_all(&mut bytes, at, &piece);
        }
        5 => bytes.truncate(rng.below(length + 1)),
        6 if !donors.is_empty() => {
            let donor = &rng.pick(donors).payload;
            if !donor.is_empty() {
                let start = rng.below(donor.len());
                let end = (start + 1 + rng.below(64)).min(donor.len());
                let at = rng.below(length + 1);
                insert_all(&mut bytes, at, &donor[start..end]);
            }
        }
        7 => structural(rng, case, &mut bytes),
        8 if wire_input(case.input) => {
            let spans = fields(&bytes);
            if !spans.is_empty() {
                let (start, _) = *rng.pick(&spans);
                bytes[start] = (bytes[start] & !7) | rng.below(8) as u8;
            }
        }
        8 if case.input == Input::Json && length > 0 => {
            let at = rng.below(length);
            bytes[at] = *rng.pick(&BYTES);
        }
        9 if wire_input(case.input) => {
            let extra = generate::binary(rng, case.kind, 3);
            let at = if rng.chance(2) {
                bytes.len()
            } else {
                let spans = fields(&bytes);
                spans
                    .get(rng.below(spans.len() + 1))
                    .map_or(0, |span| span.0)
            };
            insert_all(&mut bytes, at, &extra);
        }
        9 if case.input == Input::Text => {
            let part = rng.pick(&TEXT_PARTS);
            let at = rng.below(length + 1);
            insert_all(&mut bytes, at, part.as_bytes());
        }
        10 if length > 0 => {
            let at = rng.below(length);
            let mut replacement = Vec::new();
            generate::put_varint(&mut replacement, generate::interesting(rng));
            bytes.drain(at..(at + 1 + rng.below(3)).min(length));
            insert_all(&mut bytes, at, &replacement);
        }
        11 => case.variant = rng.byte(),
        12 if matches!(case.input, Input::Binary | Input::Json) => {
            case.kind = *rng.pick(MessageKind::ALL);
        }
        13 if rng.chance(4) && wire_input(case.input) => {
            bytes = generate::binary(rng, case.kind, 0);
        }
        13 if rng.chance(4) && case.input == Input::Json => {
            bytes = generate::json(rng, case.kind, 0);
        }
        _ => {
            let at = rng.below(length + 1);
            let extra: Vec<u8> = (0..=rng.below(6)).map(|_| rng.byte()).collect();
            insert_all(&mut bytes, at, &extra);
        }
    }
    case.payload = bytes;
}

/// Edits at the level of fields (wire) or members (JSON).
fn structural(rng: &mut Rng, case: &Case, bytes: &mut Vec<u8>) {
    if wire_input(case.input) {
        let spans = fields(bytes);
        if spans.is_empty() {
            return;
        }
        let (start, end) = *rng.pick(&spans);
        match rng.below(3) {
            // A repeated field is a duplicate, or a split message.
            0 => {
                let piece = bytes[start..end].to_vec();
                insert_all(bytes, end, &piece);
            }
            1 => {
                bytes.drain(start..end);
            }
            _ => {
                let (other_start, other_end) = *rng.pick(&spans);
                if other_start >= end {
                    let first = bytes[start..end].to_vec();
                    let middle = bytes[end..other_start].to_vec();
                    let second = bytes[other_start..other_end].to_vec();
                    let tail = bytes.split_off(other_end);
                    bytes.truncate(start);
                    bytes.extend(second);
                    bytes.extend(middle);
                    bytes.extend(first);
                    bytes.extend(tail);
                }
            }
        }
    } else if case.input == Input::Json {
        let Some(open) = bytes.iter().position(|byte| *byte == b'{') else {
            return;
        };
        let rules = case.kind.fields();
        let name = if rules.is_empty() || rng.chance(5) {
            "unknownMember"
        } else {
            let rule = rng.pick(rules);
            if rng.chance(2) {
                rule.json_name
            } else {
                rule.name
            }
        };
        let closes = bytes[open + 1..]
            .iter()
            .find(|byte| !byte.is_ascii_whitespace())
            == Some(&b'}');
        let mut member = format!("\"{name}\":{}", rng.pick(&JSON_VALUES));
        if !closes {
            member.push(',');
        }
        insert_all(bytes, open + 1, member.as_bytes());
    } else if !bytes.is_empty() {
        let at = rng.below(bytes.len());
        let end = (at + 1 + rng.below(8)).min(bytes.len());
        let piece = bytes[at..end].to_vec();
        insert_all(bytes, at, &piece);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_stop_at_the_first_malformed_field() {
        // field 1 varint 5, field 2 bytes "ab", then a truncated length.
        let bytes = [0x08, 0x05, 0x12, 0x02, b'a', b'b', 0x1a, 0x09, 0x01];
        assert_eq!(fields(&bytes), vec![(0, 2), (2, 6)]);
        assert!(fields(&[0x0b]).is_empty());
        assert!(fields(&[]).is_empty());
    }

    #[test]
    fn mutation_is_deterministic_and_bounded() {
        let seed = Case::new(
            Input::Binary,
            MessageKind::Envelope,
            0,
            vec![0x0a, 0x01, b'a', 0x12, 0x01, b'b'],
        );
        let run = |iteration| {
            let mut case = seed.clone();
            mutate(
                &mut Rng::for_execution(9, 1, iteration),
                &mut case,
                std::slice::from_ref(&seed),
                64,
            );
            case
        };
        let mut changed = 0;
        for iteration in 0..200 {
            let case = run(iteration);
            assert_eq!(case, run(iteration));
            assert!(case.payload.len() <= 64);
            changed += usize::from(case != seed);
        }
        assert!(changed > 150, "only {changed} of 200 inputs changed");
    }

    #[test]
    fn structural_edits_repeat_fields_and_members() {
        let mut found = false;
        for iteration in 0..200 {
            let mut bytes = vec![0x0a, 0x01, b'a'];
            let case = Case::new(Input::Binary, MessageKind::Envelope, 0, Vec::new());
            structural(&mut Rng::for_execution(1, 1, iteration), &case, &mut bytes);
            found |= bytes == [0x0a, 0x01, b'a', 0x0a, 0x01, b'a'];
        }
        assert!(found, "no run repeated the field");
        let mut json = b"{}".to_vec();
        let case = Case::new(Input::Json, MessageKind::Discovery, 0, Vec::new());
        structural(&mut Rng::new(5), &case, &mut json);
        assert!(json.len() > 2 && json[0] == b'{' && *json.last().unwrap() == b'}');
    }
}
