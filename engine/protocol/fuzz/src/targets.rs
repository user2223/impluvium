// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! The fuzz targets. Each takes one case, calls only protocol crate
//! functions, and returns `Err` when an invariant breaks. Panics are caught
//! by the driver. Besides "never panic and stay bounded", the invariants are
//! relations that must hold between layers: the pre-check and the projection
//! agree, a validly signed payload authenticates and decodes exactly like the
//! bare payload, and every call is deterministic.

use crate::{
    case::{Case, Input},
    testkeys, typed,
};
use impluvium_protocol::{
    api::{self, Codec},
    decode::{self, Diagnostic, InputLimit},
    descriptor, envelope,
    limits::MessageKind,
    manifest::{self, Profile},
    path,
    proof::user_code::{self, UserCode},
    ticket,
};
use std::fmt::Debug;

pub struct Target {
    pub name: &'static str,
    pub inputs: &'static [Input],
    pub run: fn(&Case) -> Result<(), String>,
    /// Relative cost of one execution; a run divides its iteration budget by it.
    pub cost: u64,
}

pub static TARGETS: &[Target] = &[
    Target {
        name: "precheck_binary",
        inputs: &[Input::Binary],
        run: |case| precheck(case, false),
        cost: 1,
    },
    Target {
        name: "precheck_json",
        inputs: &[Input::Json],
        run: |case| precheck(case, true),
        cost: 1,
    },
    Target {
        name: "typed_binary",
        inputs: &[Input::Binary],
        run: |case| typed_decode(case, false),
        cost: 1,
    },
    Target {
        name: "typed_json",
        inputs: &[Input::Json],
        run: |case| typed_decode(case, true),
        cost: 1,
    },
    Target {
        name: "api_fields",
        inputs: &[Input::Binary, Input::Json],
        run: api_fields,
        cost: 1,
    },
    Target {
        name: "connect_json",
        inputs: &[Input::Json],
        run: connect_json,
        cost: 1,
    },
    Target {
        name: "envelope_authenticate",
        inputs: &[Input::Envelope],
        run: envelope_authenticate,
        cost: 1,
    },
    Target {
        name: "signed_roundtrip",
        inputs: &[Input::Payload],
        run: signed_roundtrip,
        cost: 10,
    },
    Target {
        name: "payload_validators",
        inputs: &[Input::Payload],
        run: payload_validators,
        cost: 1,
    },
    Target {
        name: "text_validators",
        inputs: &[Input::Text],
        run: text_validators,
        cost: 1,
    },
];

fn verdict<T>(result: Result<T, Diagnostic>) -> String {
    match result {
        Ok(_) => "accept".to_owned(),
        Err(d) if d.field.is_empty() => format!("reject {:?}", d.reason),
        Err(d) => format!("reject {:?} {}", d.reason, d.field),
    }
}

/// The decision a case file's `expect:` line names, for the targets whose
/// subject has one: `accept`, or `reject REASON [FIELD]`.
pub fn observed(target: &str, case: &Case) -> Option<String> {
    match target {
        "precheck_binary" => Some(verdict(scan(case, false, limits(case.variant)))),
        "precheck_json" => Some(verdict(scan(case, true, limits(case.variant)))),
        "envelope_authenticate" => Some(verdict(testkeys::authenticate(
            purpose_of(case),
            &case.payload,
        ))),
        "text_validators" => {
            let text = String::from_utf8_lossy(&case.payload);
            Some(verdict(
                path::validate_base(&text, "Entry.path").and_then(|()| windows_components(&text)),
            ))
        }
        _ => None,
    }
}

pub fn find(name: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|target| target.name == name)
}

fn same<T: PartialEq + Debug>(left: &T, right: &T, what: &str) -> Result<(), String> {
    if left == right {
        Ok(())
    } else {
        Err(format!("{what}: {left:?} versus {right:?}"))
    }
}

/// Input size and message budgets selected by the case's `variant`.
fn limits(variant: u8) -> InputLimit {
    match variant % 6 {
        0 => InputLimit::body(65_536),
        1 => InputLimit::body(1_048_576),
        2 => InputLimit::response(4_194_304),
        3 => InputLimit::payload(8_192),
        4 => InputLimit::envelope(envelope::MANIFEST),
        _ => InputLimit::body(16),
    }
}

fn scan(case: &Case, json: bool, limit: InputLimit) -> Result<(), Diagnostic> {
    if json {
        decode::scan_json(case.kind, &case.payload, limit)
    } else {
        decode::scan_binary(case.kind, &case.payload, limit)
    }
}

fn precheck(case: &Case, json: bool) -> Result<(), String> {
    let limit = limits(case.variant);
    let first = scan(case, json, limit);
    same(
        &first,
        &scan(case, json, limit),
        "scan is not deterministic",
    )?;
    let projected = (if json {
        decode::project_json(case.kind, &case.payload, limit)
    } else {
        decode::project_binary(case.kind, &case.payload, limit)
    })
    .map(|_| ());
    same(&first, &projected, "scan and projection disagree")?;
    if case.payload.len() > limit.bytes {
        let expected = Err(Diagnostic {
            reason: limit.reason,
            field: limit.field,
        });
        same(
            &first,
            &expected,
            "an oversized input was not refused by size",
        )?;
    }
    Ok(())
}

fn typed_decode(case: &Case, json: bool) -> Result<(), String> {
    let limit = limits(case.variant);
    let Some(decoded) = typed::decode(case.kind, &case.payload, limit, json) else {
        return Ok(());
    };
    let scanned = scan(case, json, limit);
    same(
        &decoded,
        &typed::decode(case.kind, &case.payload, limit, json).unwrap(),
        "typed decode is not deterministic",
    )?;
    match (&scanned, &decoded) {
        (Err(rejected), Err(failed)) => {
            same(rejected, failed, "pre-check and typed decode reasons")
        }
        (Err(rejected), Ok(())) => Err(format!(
            "pre-check rejected {rejected:?}, typed decode accepted"
        )),
        (Ok(()), Err(failed)) => Err(format!(
            "pre-check accepted, typed decode rejected {failed:?}"
        )),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn api_fields(case: &Case) -> Result<(), String> {
    let json = case.input == Input::Json;
    let codec = if json { Codec::Json } else { Codec::Binary };
    let limit = limits(case.variant);
    let first = api::precheck_fields(case.kind, codec, &case.payload, limit);
    same(
        &first,
        &api::precheck_fields(case.kind, codec, &case.payload, limit),
        "field pre-check is not deterministic",
    )?;
    if first.is_ok() {
        same(
            &scan(case, json, limit),
            &Ok(()),
            "field pre-check accepted what the raw pre-check refuses",
        )?;
    }
    match (case.kind, json) {
        (MessageKind::DepotEndpoint, _) => {
            let first = api::decode_depot_endpoint(codec, &case.payload).map(|_| ());
            let again = api::decode_depot_endpoint(codec, &case.payload).map(|_| ());
            same(
                &first,
                &again,
                "depot endpoint decoding is not deterministic",
            )?;
        }
        (MessageKind::ErrorInfo, false) => {
            let first = api::decode_error_info(&case.payload).map(|_| ());
            let again = api::decode_error_info(&case.payload).map(|_| ());
            same(&first, &again, "error detail decoding is not deterministic")?;
        }
        _ => {}
    }
    Ok(())
}

fn connect_json(case: &Case) -> Result<(), String> {
    let limit = limits(case.variant);
    let bytes = &case.payload;
    let body = decode::decode_error_body(bytes).map(|_| ());
    same(
        &body,
        &decode::decode_error_body(bytes).map(|_| ()),
        "error body decoding is not deterministic",
    )?;
    let document = decode::scan_json_document(bytes, limit);
    same(
        &document,
        &decode::scan_json_document(bytes, limit),
        "document scan is not deterministic",
    )?;
    let discovery = api::decode_discovery(bytes).map(|_| ());
    same(
        &discovery,
        &api::decode_discovery(bytes).map(|_| ()),
        "discovery decoding is not deterministic",
    )
}

fn purpose_of(case: &Case) -> usize {
    usize::from(case.variant & 7) % testkeys::PURPOSES.len()
}

fn profile_of(case: &Case) -> Profile {
    match (case.variant >> 3) % 3 {
        0 => Profile::Base,
        1 => Profile::WindowsPublication,
        _ => Profile::WindowsInstallation,
    }
}

fn envelope_authenticate(case: &Case) -> Result<(), String> {
    let bytes = case.payload.as_slice();
    let purpose = purpose_of(case);
    let first = testkeys::authenticate(purpose, bytes);
    same(
        &first,
        &testkeys::authenticate(purpose, bytes),
        "authentication is not deterministic",
    )?;
    if let Ok(found) = &first {
        if found.valid_keys == 0 || found.valid_keys > envelope::MAX_SIGNATURES {
            return Err(format!("authenticated without a valid key: {found:?}"));
        }
        let outside = found.length > 0
            && (found.offset > bytes.len() || found.length > bytes.len() - found.offset);
        if outside || found.length > testkeys::payload_limit(purpose) {
            return Err(format!("payload outside its bounds: {found:?}"));
        }
    }
    // The raw signing input follows its length formula for any split of the input.
    let split = usize::from(case.variant) % (bytes.len() + 1);
    let (payload_type, payload) = bytes.split_at(split);
    match envelope::pae(payload_type, payload) {
        Ok(message) => {
            let (type_length, body_length) = (payload_type.len(), payload.len());
            let expected = 10
                + type_length.to_string().len()
                + type_length
                + body_length.to_string().len()
                + body_length;
            if message.len() != expected || !message.starts_with(b"DSSEv1 ") {
                return Err(format!(
                    "signing input has {} bytes, expected {expected}",
                    message.len()
                ));
            }
        }
        Err(refused) => {
            if payload_type.len() <= envelope::MAX_PAYLOAD_TYPE {
                return Err(format!("signing input refused: {refused:?}"));
            }
        }
    }
    Ok(())
}

fn signed_roundtrip(case: &Case) -> Result<(), String> {
    let purpose = purpose_of(case);
    let payload = case.payload.as_slice();
    // Small envelopes have no room beyond their payload limit and framing.
    if purpose >= 2 && payload.len() > 3000 {
        return Ok(());
    }
    let Some(bytes) = testkeys::sign(purpose, payload) else {
        return Ok(());
    };
    let found = testkeys::authenticate(purpose, &bytes)
        .map_err(|refused| format!("a valid signature was refused: {refused:?}"))?;
    let span = found
        .offset
        .checked_add(found.length)
        .and_then(|end| bytes.get(found.offset..end));
    if !payload.is_empty() && span != Some(payload) {
        return Err("the authenticated payload differs from the signed payload".to_owned());
    }
    if found.length != payload.len() || found.valid_keys != 1 {
        return Err(format!("authentication summary {found:?}"));
    }
    if purpose == 0 {
        // A signed manifest must verify exactly like decoding its payload alone.
        let profile = profile_of(case);
        let direct = manifest::decode_payload(payload, profile).map(|(_, warnings)| warnings);
        let signed = manifest::verify(&bytes, &testkeys::keys().content, profile)
            .map(|(_, warnings)| warnings);
        same(
            &direct,
            &signed,
            "manifest verification and payload decoding",
        )?;
    }
    Ok(())
}

fn payload_validators(case: &Case) -> Result<(), String> {
    let payload = case.payload.as_slice();
    match purpose_of(case) {
        0 => {
            let profile = profile_of(case);
            let first = manifest::decode_payload(payload, profile);
            let summary = first.as_ref().map(|(_, warnings)| warnings).map_err(|d| *d);
            same(
                &summary,
                &manifest::decode_payload(payload, profile)
                    .as_ref()
                    .map(|(_, warnings)| warnings)
                    .map_err(|d| *d),
                "manifest decoding is not deterministic",
            )?;
            if let Ok((model, warnings)) = &first {
                // Validation of a decoded model is pure and repeatable.
                same(
                    &manifest::validate(model, profile),
                    &Ok(warnings.clone()),
                    "revalidating a decoded manifest",
                )?;
            }
        }
        1 => {
            let first = descriptor::decode_payload(payload).map(|d| d.payload().len());
            same(
                &first,
                &descriptor::decode_payload(payload).map(|d| d.payload().len()),
                "descriptor decoding is not deterministic",
            )?;
            if let Ok(length) = first {
                same(
                    &length,
                    &payload.len(),
                    "descriptor keeps the exact payload bytes",
                )?;
            }
        }
        2 => {
            let first = ticket::decode_payload(payload).map(|_| ());
            same(
                &first,
                &ticket::decode_payload(payload).map(|_| ()),
                "ticket decoding is not deterministic",
            )?;
        }
        other => {
            let kind = testkeys::payload_kind(other);
            let limit = InputLimit::payload(testkeys::payload_limit(other));
            let first = typed::decode(kind, payload, limit, false);
            same(
                &first,
                &typed::decode(kind, payload, limit, false),
                "proof decoding is not deterministic",
            )?;
        }
    }
    Ok(())
}

/// The Windows profile applies to each component of a path, not to the path.
fn windows_components(text: &str) -> Result<(), Diagnostic> {
    text.split('/')
        .try_for_each(|component| path::validate_windows_component(component, "Entry.path"))
}

fn text_validators(case: &Case) -> Result<(), String> {
    let text = String::from_utf8_lossy(&case.payload);
    let text: &str = &text;
    let base = path::validate_base(text, "Entry.path");
    same(
        &base,
        &path::validate_base(text, "Entry.path"),
        "base path check is not deterministic",
    )?;
    let (link, target) = text.split_once('\n').unwrap_or((text, text));
    let symlink = path::validate_symlink(link, target);
    same(
        &symlink,
        &path::validate_symlink(link, target),
        "symlink check is not deterministic",
    )?;
    let windows = windows_components(text);
    same(
        &windows,
        &windows_components(text),
        "Windows component check is not deterministic",
    )?;
    same(
        &path::collision_key(text),
        &path::collision_key(text),
        "collision key is not deterministic",
    )?;
    let code = UserCode::parse(text).map(|_| ());
    same(
        &code,
        &UserCode::parse(text).map(|_| ()),
        "user code parsing is not deterministic",
    )?;
    same(
        &user_code::normalize(text),
        &user_code::normalize(text),
        "normalization is not deterministic",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_names_are_unique_and_found() {
        for (index, target) in TARGETS.iter().enumerate() {
            assert!(find(target.name).is_some());
            assert!(
                TARGETS[..index]
                    .iter()
                    .all(|other| other.name != target.name)
            );
            assert!(!target.inputs.is_empty());
        }
    }

    #[test]
    fn valid_envelopes_satisfy_every_invariant() {
        for purpose in 0..testkeys::PURPOSES.len() {
            let signed = testkeys::sign(purpose, b"x").unwrap();
            let case = Case::new(
                Input::Envelope,
                MessageKind::Envelope,
                purpose as u8,
                signed,
            );
            assert_eq!(envelope_authenticate(&case), Ok(()));
            let case = Case::new(
                Input::Payload,
                MessageKind::Manifest,
                purpose as u8,
                b"x".to_vec(),
            );
            assert_eq!(signed_roundtrip(&case), Ok(()));
        }
    }

    #[test]
    fn broken_invariants_are_reported_not_hidden() {
        assert!(same(&1, &2, "probe").unwrap_err().contains("probe"));
    }
}
