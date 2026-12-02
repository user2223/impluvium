// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Schema-driven input generators. They read the field table of a message and
//! produce mostly well-shaped wire bytes or JSON with deliberate defects:
//! wrong wire types, repeated singular fields, boundary lengths and numbers.

use crate::rng::Rng;
use impluvium_protocol::limits::{FieldRule, Kind, MessageKind, Occurrence};

const INTERESTING: [u64; 18] = [
    0,
    1,
    2,
    127,
    128,
    255,
    256,
    16_383,
    16_384,
    65_535,
    65_536,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    0x1_0000_0000,
    0x7fff_ffff_ffff_ffff,
    0x8000_0000_0000_0000,
    u64::MAX,
];

pub fn interesting(rng: &mut Rng) -> u64 {
    if rng.chance(4) {
        rng.next_u64()
    } else {
        *rng.pick(&INTERESTING)
    }
}

pub fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_tag(out: &mut Vec<u8>, number: u32, wire: u64) {
    put_varint(out, (u64::from(number) << 3) | wire);
}

fn put_length_delimited(out: &mut Vec<u8>, body: &[u8]) {
    put_varint(out, body.len() as u64);
    out.extend_from_slice(body);
}

fn random_bytes(rng: &mut Rng, most: usize) -> Vec<u8> {
    let length = rng.below(most + 1);
    (0..length).map(|_| rng.byte()).collect()
}

/// Bytes of a string value: valid, boundary-sized or not UTF-8.
fn text(rng: &mut Rng, limit: usize) -> Vec<u8> {
    match rng.below(9) {
        0 => Vec::new(),
        1 => b"a".to_vec(),
        2 => b"11111111-1111-1111-1111-111111111111".to_vec(),
        3 => b"dir/file.txt".to_vec(),
        4 if (1..=4096).contains(&limit) => vec![b'a'; limit],
        5 => vec![
            b'a';
            if (1..=4096).contains(&limit) {
                limit + 1
            } else {
                300
            }
        ],
        6 => vec![0xff, 0xc0, 0x80],
        7 => "caf\u{e9}/\u{4e2d}".as_bytes().to_vec(),
        _ => (0..rng.below(24))
            .map(|_| 0x20 + rng.byte() % 0x5f)
            .collect(),
    }
}

fn scalar_kind(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Uint32 | Kind::Uint64 | Kind::Int32 | Kind::Int64 | Kind::Bool | Kind::Enum(_)
    )
}

fn scalar_value(rng: &mut Rng, kind: Kind) -> u64 {
    match kind {
        Kind::Bool => rng.below(3) as u64,
        Kind::Enum(values) if !values.is_empty() && !rng.chance(4) => {
            values[rng.below(values.len())].1 as i64 as u64
        }
        _ => interesting(rng),
    }
}

fn unknown_field(rng: &mut Rng, out: &mut Vec<u8>) {
    let number = 1000 + rng.below(100) as u32;
    match rng.below(4) {
        0 => {
            put_tag(out, number, 0);
            put_varint(out, interesting(rng));
        }
        1 => {
            put_tag(out, number, 1);
            out.extend((0..8).map(|_| rng.byte()));
        }
        2 => {
            put_tag(out, number, 2);
            let body = random_bytes(rng, 16);
            put_length_delimited(out, &body);
        }
        _ => {
            put_tag(out, number, 5);
            out.extend((0..4).map(|_| rng.byte()));
        }
    }
}

fn binary_field(rng: &mut Rng, rule: &FieldRule, depth: usize, out: &mut Vec<u8>) {
    if rng.chance(14) {
        // A known field with the wrong wire type must be rejected, never skipped.
        if scalar_kind(rule.kind) {
            put_tag(out, rule.number, 2);
            let body = random_bytes(rng, 3);
            put_length_delimited(out, &body);
        } else {
            put_tag(out, rule.number, 0);
            put_varint(out, interesting(rng));
        }
        return;
    }
    match rule.kind {
        kind if scalar_kind(kind) => {
            let packable = rule.occurrence == Occurrence::Repeated
                && matches!(kind, Kind::Uint32 | Kind::Enum(_));
            if packable && rng.chance(2) {
                let mut body = Vec::new();
                for _ in 0..rng.below(4) {
                    put_varint(&mut body, scalar_value(rng, kind));
                }
                put_tag(out, rule.number, 2);
                put_length_delimited(out, &body);
            } else {
                put_tag(out, rule.number, 0);
                put_varint(out, scalar_value(rng, kind));
            }
        }
        Kind::String => {
            put_tag(out, rule.number, 2);
            let body = text(rng, rule.value_limit);
            put_length_delimited(out, &body);
        }
        Kind::Bytes => {
            put_tag(out, rule.number, 2);
            let body = random_bytes(rng, 40);
            put_length_delimited(out, &body);
        }
        Kind::Message(inner) => {
            let body = if depth < 5 {
                binary(rng, inner, depth + 1)
            } else {
                Vec::new()
            };
            put_tag(out, rule.number, 2);
            put_length_delimited(out, &body);
        }
        Kind::Map { key, value } => {
            let mut entry = Vec::new();
            put_tag(&mut entry, 1, 2);
            let key = text(rng, key);
            put_length_delimited(&mut entry, &key);
            put_tag(&mut entry, 2, 2);
            let value = text(rng, value);
            put_length_delimited(&mut entry, &value);
            put_tag(out, rule.number, 2);
            put_length_delimited(out, &entry);
        }
        _ => {}
    }
}

fn copies(rng: &mut Rng) -> usize {
    match rng.below(10) {
        0..=4 => 0,
        5..=8 => 1,
        _ => 2 + rng.below(2),
    }
}

/// Wire bytes of a message, shaped by its field table.
pub fn binary(rng: &mut Rng, kind: MessageKind, depth: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for rule in kind.fields() {
        for _ in 0..copies(rng) {
            binary_field(rng, rule, depth, &mut out);
        }
    }
    if rng.chance(8) {
        unknown_field(rng, &mut out);
    }
    out
}

fn json_string(rng: &mut Rng) -> &'static str {
    const STRINGS: [&str; 9] = [
        "\"\"",
        "\"a\"",
        "\"11111111-1111-1111-1111-111111111111\"",
        "\"\\u0000\"",
        "\"\\ud800\"",
        "\"caf\u{e9}\"",
        "\"a\\/b\"",
        "\"\\u00e9\\n\"",
        "\"dir/file.txt\"",
    ];
    rng.pick(&STRINGS)
}

fn json_value(rng: &mut Rng, kind: Kind, depth: usize, out: &mut String) {
    if rng.chance(14) {
        const WRONG: [&str; 7] = ["null", "true", "[]", "{}", "1.5", "\"x\"", "-0"];
        out.push_str(rng.pick(&WRONG));
        return;
    }
    match kind {
        Kind::Uint32 | Kind::Int32 => {
            const NUMBERS: [&str; 9] = [
                "0",
                "1",
                "4294967295",
                "4294967296",
                "-1",
                "2147483648",
                "1.0",
                "\"7\"",
                "1e3",
            ];
            out.push_str(rng.pick(&NUMBERS));
        }
        Kind::Uint64 | Kind::Int64 => {
            const NUMBERS: [&str; 8] = [
                "\"0\"",
                "\"18446744073709551615\"",
                "\"18446744073709551616\"",
                "\"-9223372036854775808\"",
                "\"9223372036854775808\"",
                "5",
                "-5",
                "\"01\"",
            ];
            out.push_str(rng.pick(&NUMBERS));
        }
        Kind::Bool => out.push_str(rng.pick(&["true", "false", "\"true\"", "0", "1"])),
        Kind::Enum(values) => {
            if !values.is_empty() && !rng.chance(4) {
                if rng.chance(3) {
                    out.push_str(&values[rng.below(values.len())].1.to_string());
                } else {
                    out.push_str(&format!("\"{}\"", values[rng.below(values.len())].0));
                }
            } else {
                out.push_str(rng.pick(&["\"NO_SUCH_VALUE\"", "99", "-1", "\"\""]));
            }
        }
        Kind::String => out.push_str(json_string(rng)),
        Kind::Bytes => out.push_str(rng.pick(&[
            "\"\"", "\"AAAA\"", "\"AA==\"", "\"AA\"", "\"_-8\"", "\"+/8=\"", "\"!!\"", "\"A\"",
        ])),
        Kind::Message(MessageKind::Timestamp) if rng.chance(2) => out.push_str(rng.pick(&[
            "\"2024-01-01T00:00:00Z\"",
            "\"0001-01-01T00:00:00Z\"",
            "\"9999-12-31T23:59:59.999999999Z\"",
            "\"2024-02-30T00:00:00Z\"",
            "\"2024-01-01T00:00:00+23:59\"",
            "\"2024-01-01 00:00:00Z\"",
        ])),
        Kind::Message(inner) => {
            if depth < 5 {
                json_object(rng, inner, depth + 1, out);
            } else {
                out.push_str("{}");
            }
        }
        Kind::Map { .. } => {
            out.push('{');
            for index in 0..rng.below(3) {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&format!("\"k{}\":", rng.below(3)));
                out.push_str(json_string(rng));
            }
            out.push('}');
        }
    }
}

fn json_object(rng: &mut Rng, kind: MessageKind, depth: usize, out: &mut String) {
    out.push('{');
    let mut first = true;
    for rule in kind.fields() {
        for _ in 0..copies(rng) {
            if !first {
                out.push(',');
            }
            first = false;
            // Either spelling is allowed alone; both together are a duplicate.
            let name = if rng.chance(2) {
                rule.json_name
            } else {
                rule.name
            };
            out.push_str(&format!("\"{name}\":"));
            if rule.occurrence == Occurrence::Repeated {
                out.push('[');
                for index in 0..rng.below(3) {
                    if index > 0 {
                        out.push(',');
                    }
                    json_value(rng, rule.kind, depth, out);
                }
                out.push(']');
            } else {
                json_value(rng, rule.kind, depth, out);
            }
        }
    }
    if rng.chance(8) {
        if !first {
            out.push(',');
        }
        out.push_str("\"unknownMember\":[1,{\"a\":null}]");
    }
    out.push('}');
}

/// Raw JSON of a message, shaped by its field table.
pub fn json(rng: &mut Rng, kind: MessageKind, depth: usize) -> Vec<u8> {
    let mut out = String::new();
    json_object(rng, kind, depth, &mut out);
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use impluvium_protocol::decode::{self, InputLimit};

    #[test]
    fn varints_use_the_shortest_form() {
        let mut out = Vec::new();
        put_varint(&mut out, 0);
        put_varint(&mut out, 127);
        put_varint(&mut out, 128);
        put_varint(&mut out, 300);
        assert_eq!(out, [0, 127, 0x80, 1, 0xac, 2]);
    }

    #[test]
    fn generators_are_deterministic_and_produce_acceptable_inputs() {
        let limit = InputLimit::body(65_536);
        let (mut binary_ok, mut json_ok) = (0, 0);
        for iteration in 0..400 {
            for kind in MessageKind::ALL {
                let wire = binary(&mut Rng::for_execution(1, 2, iteration), *kind, 0);
                assert_eq!(
                    wire,
                    binary(&mut Rng::for_execution(1, 2, iteration), *kind, 0)
                );
                binary_ok += usize::from(decode::scan_binary(*kind, &wire, limit).is_ok());
                let raw = json(&mut Rng::for_execution(1, 3, iteration), *kind, 0);
                json_ok += usize::from(decode::scan_json(*kind, &raw, limit).is_ok());
            }
        }
        // Defective inputs are the point, yet a useful share must pass the pre-check.
        assert!(binary_ok > 100, "binary accepted {binary_ok}");
        assert!(json_ok > 10, "json accepted {json_ok}");
    }
}
