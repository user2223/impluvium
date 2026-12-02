// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Fixed, synthetic signing keys for fuzzing. They protect nothing: they let
//! a run produce validly signed envelopes and let the independent reference
//! reader derive the same public keys from the same seeds.

use buffa::Message;
use impluvium_protocol::{
    decode::Diagnostic,
    envelope::{self, AuthenticatedPayload, PayloadType},
    keys::{Content, DepotTicket, Device, KeyInput, Role, SigningKey, TicketStatus, TrustedKeySet},
    limits::MessageKind,
    proto::impluvium::signed::v1::{Envelope, KeyRole},
};
use std::sync::OnceLock;

pub const CONTENT_SEED: [u8; 32] = [0x11; 32];
pub const TICKET_SEED: [u8; 32] = [0x22; 32];
pub const DEVICE_SEED: [u8; 32] = [0x33; 32];

/// Payload types in the order of the `variant` selector.
pub const PURPOSES: [&str; 5] = ["manifest", "descriptor", "ticket", "session", "pairing"];

pub fn purpose_index(name: &str) -> Option<usize> {
    PURPOSES.iter().position(|purpose| *purpose == name)
}

pub fn payload_kind(purpose: usize) -> MessageKind {
    [
        MessageKind::Manifest,
        MessageKind::ReleaseDescriptor,
        MessageKind::DepotTicketClaims,
        MessageKind::SessionProof,
        MessageKind::PairingProof,
    ][purpose % PURPOSES.len()]
}

/// The registered payload size limit of a payload type.
pub fn payload_limit(purpose: usize) -> usize {
    match purpose % PURPOSES.len() {
        0 => envelope::MANIFEST.max_payload(),
        1 => envelope::RELEASE.max_payload(),
        2 => envelope::DEPOT_TICKET.max_payload(),
        3 => envelope::SESSION_PROOF.max_payload(),
        _ => envelope::PAIRING_PROOF.max_payload(),
    }
}

pub struct TestKeys {
    content_key: SigningKey<Content>,
    ticket_key: SigningKey<DepotTicket>,
    device_key: SigningKey<Device>,
    pub content: TrustedKeySet<Content>,
    pub ticket: TrustedKeySet<DepotTicket>,
    pub device: TrustedKeySet<Device>,
}

pub fn keys() -> &'static TestKeys {
    static KEYS: OnceLock<TestKeys> = OnceLock::new();
    KEYS.get_or_init(|| {
        let content_key = SigningKey::<Content>::from_seed(&CONTENT_SEED);
        let ticket_key = SigningKey::<DepotTicket>::from_seed(&TICKET_SEED);
        let device_key = SigningKey::<Device>::from_seed(&DEVICE_SEED);
        let content = TrustedKeySet::<Content>::new(&[KeyInput {
            public_key: &content_key.public_key(),
            role: KeyRole::Content,
            ticket_status: None,
        }])
        .expect("fixed content key");
        let ticket = TrustedKeySet::<DepotTicket>::new(&[KeyInput {
            public_key: &ticket_key.public_key(),
            role: KeyRole::DepotTicket,
            ticket_status: Some(TicketStatus::Current),
        }])
        .expect("fixed ticket key");
        let device = TrustedKeySet::<Device>::new(&[KeyInput {
            public_key: &device_key.public_key(),
            role: KeyRole::Device,
            ticket_status: None,
        }])
        .expect("fixed device key");
        TestKeys {
            content_key,
            ticket_key,
            device_key,
            content,
            ticket,
            device,
        }
    })
}

fn build<R: Role>(
    expected: PayloadType<R>,
    payload: &[u8],
    key: &SigningKey<R>,
) -> Option<Vec<u8>> {
    let signature = envelope::sign_payload(expected, payload, key).ok()?;
    let signed = Envelope {
        payload_type: expected.as_str().into(),
        payload: payload.to_vec(),
        signatures: vec![signature],
        ..Default::default()
    };
    Some(signed.encode_to_vec())
}

/// A validly signed envelope of the payload type, or `None` above its size limit.
pub fn sign(purpose: usize, payload: &[u8]) -> Option<Vec<u8>> {
    let k = keys();
    match purpose % PURPOSES.len() {
        0 => build(envelope::MANIFEST, payload, &k.content_key),
        1 => build(envelope::RELEASE, payload, &k.content_key),
        2 => build(envelope::DEPOT_TICKET, payload, &k.ticket_key),
        3 => build(envelope::SESSION_PROOF, payload, &k.device_key),
        _ => build(envelope::PAIRING_PROOF, payload, &k.device_key),
    }
}

/// Where the authenticated payload lies in the input, and how many keys vouched for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Authenticated {
    pub offset: usize,
    pub length: usize,
    pub valid_keys: usize,
}

fn summarize<R: Role>(
    bytes: &[u8],
    result: Result<AuthenticatedPayload<'_, '_, R>, Diagnostic>,
) -> Result<Authenticated, Diagnostic> {
    result.map(|authenticated| Authenticated {
        offset: (authenticated.payload().as_ptr() as usize).wrapping_sub(bytes.as_ptr() as usize),
        length: authenticated.payload().len(),
        valid_keys: authenticated.valid_keys().len(),
    })
}

/// The protected envelope entry point of the payload type, under the fixed keys.
pub fn authenticate(purpose: usize, bytes: &[u8]) -> Result<Authenticated, Diagnostic> {
    let k = keys();
    match purpose % PURPOSES.len() {
        0 => summarize(
            bytes,
            envelope::authenticate(bytes, envelope::MANIFEST, &k.content),
        ),
        1 => summarize(
            bytes,
            envelope::authenticate(bytes, envelope::RELEASE, &k.content),
        ),
        2 => summarize(
            bytes,
            envelope::authenticate(bytes, envelope::DEPOT_TICKET, &k.ticket),
        ),
        3 => summarize(
            bytes,
            envelope::authenticate(bytes, envelope::SESSION_PROOF, &k.device),
        ),
        _ => summarize(
            bytes,
            envelope::authenticate(bytes, envelope::PAIRING_PROOF, &k.device),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_envelopes_authenticate_for_every_payload_type() {
        for purpose in 0..PURPOSES.len() {
            let payload = b"payload bytes";
            let bytes = sign(purpose, payload).expect("small payload");
            let found = authenticate(purpose, &bytes).expect("valid signature");
            assert_eq!(&bytes[found.offset..found.offset + found.length], payload);
            assert_eq!(found.valid_keys, 1);
        }
    }

    #[test]
    fn another_payload_type_does_not_authenticate() {
        let bytes = sign(0, b"x").expect("small payload");
        assert!(authenticate(2, &bytes).is_err());
        assert!(authenticate(3, &bytes).is_err());
    }

    #[test]
    fn seeds_match_the_shared_reference_configuration() {
        let text = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("differential/keys.json"),
        )
        .expect("differential/keys.json");
        let config: serde_json::Value = serde_json::from_str(&text).expect("json");
        for (name, seed) in [
            ("content", CONTENT_SEED),
            ("ticket", TICKET_SEED),
            ("device", DEVICE_SEED),
        ] {
            assert_eq!(config["seeds"][name], hex::encode(seed), "{name}");
        }
    }
}
