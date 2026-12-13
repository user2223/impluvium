// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use super::*;

/// A bounded projection of known fields. Message presence and wire order are retained;
/// unknown fields have no representation here. Missing scalar defaults are implicit.
#[derive(Clone, Debug, PartialEq)]
pub struct Projection {
    pub message: MessageKind,
    pub fields: Vec<(u32, Value)>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Uint32(u32),
    Uint64(u64),
    Int32(i32),
    Int64(i64),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
    Enum(i32),
    UnknownEnumName(String),
    Message(Projection),
    MapEntry(String, String),
}

fn preserve_enum(rule: &FieldRule) -> bool {
    matches!(
        rule.diagnostic,
        "Header.hash_algorithm"
            | "Chunking.algorithm"
            | "Entry.type"
            | "ReleaseDescriptor.kind"
            | "LaunchOption.platform"
            | "SetupStep.platform"
            | "VersionSummary.kind"
    )
}

impl Projection {
    /// Encode the checked decode view for another protobuf runtime. This drops
    /// unknown fields and applies the profile's enum rules. It is not the
    /// original signed input and must never replace signature or identity bytes.
    pub fn to_binary(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }
    fn write(&self, out: &mut Vec<u8>) {
        for (number, value) in &self.fields {
            let Some(rule) = self.message.fields().iter().find(|r| r.number == *number) else {
                continue;
            };
            if let Kind::Enum(values) = rule.kind {
                let n = match value {
                    Value::Enum(n) => Some(*n),
                    // Generated enums cannot retain JSON names. Keep an
                    // unlisted numeric value for chapter-specific unknown
                    // handling; the original name remains in Projection.
                    Value::UnknownEnumName(_) => {
                        let mut sentinel = i32::MIN;
                        while values.iter().any(|(_, n)| *n == sentinel) {
                            sentinel += 1;
                        }
                        Some(sentinel)
                    }
                    _ => None,
                };
                if let Some(n) = n {
                    enumeration(out, rule, n);
                    continue;
                }
            }
            match value {
                Value::Uint32(n) => scalar(out, *number, u64::from(*n)),
                Value::Uint64(n) => scalar(out, *number, *n),
                Value::Int32(n) | Value::Enum(n) => scalar(out, *number, i64::from(*n) as u64),
                Value::Int64(n) => scalar(out, *number, *n as u64),
                Value::Bool(b) => scalar(out, *number, u64::from(*b)),
                Value::String(s) => len(out, *number, s.as_bytes()),
                Value::Bytes(b) => len(out, *number, b),
                Value::Message(m) => {
                    let prefix = begin_length(out, *number);
                    m.write(out);
                    finish_length(out, prefix);
                }
                Value::MapEntry(k, v) => map_entry(out, *number, k.as_bytes(), v.as_bytes()),
                Value::UnknownEnumName(_) => {}
            }
        }
    }
}
/// Apply encoding.md §4 to a numeric enum value of a known field.
pub(super) fn enumeration(out: &mut Vec<u8>, rule: &FieldRule, n: i32) {
    let Kind::Enum(values) = rule.kind else {
        return;
    };
    let listed = values.iter().any(|(_, v)| *v == n);
    if rule.occurrence == Occurrence::Repeated && !listed {
        return;
    }
    let n = if listed || preserve_enum(rule) { n } else { 0 };
    scalar(out, rule.number, i64::from(n) as u64);
}
pub(super) fn map_entry(out: &mut Vec<u8>, number: u32, key: &[u8], value: &[u8]) {
    let prefix = begin_length(out, number);
    len(out, 1, key);
    len(out, 2, value);
    finish_length(out, prefix);
}
/// A fixed ten-byte placeholder avoids allocating a temporary child buffer.
/// Moving the suffix is bounded by depth 64.
pub(super) fn begin_length(out: &mut Vec<u8>, number: u32) -> usize {
    varint(out, (u64::from(number) << 3) | 2);
    let prefix = out.len();
    out.extend_from_slice(&[0; 10]);
    prefix
}
pub(super) fn finish_length(out: &mut Vec<u8>, prefix: usize) {
    let mut length = (out.len() - prefix - 10) as u64;
    let mut encoded = [0; 10];
    let mut size = 0;
    loop {
        encoded[size] = (length & 127) as u8;
        length >>= 7;
        if length != 0 {
            encoded[size] |= 128;
        }
        size += 1;
        if length == 0 {
            break;
        }
    }
    out[prefix..prefix + size].copy_from_slice(&encoded[..size]);
    out.copy_within(prefix + 10.., prefix + size);
    out.truncate(out.len() - (10 - size));
}
pub(super) fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
pub(super) fn scalar(out: &mut Vec<u8>, field: u32, n: u64) {
    varint(out, u64::from(field) << 3);
    varint(out, n);
}
pub(super) fn len(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    varint(out, (u64::from(field) << 3) | 2);
    varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

macro_rules! protected {
    ($($name:ident),* $(,)?) => {
        $(impl private::Sealed for $name {}
        impl ProtectedMessage for $name { const KIND: MessageKind = MessageKind::$name; })*
    };
}

use crate::proto::impluvium::v2::{
    BeginSessionRequest, BeginSessionResponse, CompleteSessionRequest, CompleteSessionResponse,
    Connected, DepotEndpoint, DepotTicketClaims, Device, Discovery, ErrorInfo, GameSummary,
    GetGameRequest, GetGameResponse, GetVersionRequest, GetVersionResponse, Heartbeat,
    KeyFingerprint, LibraryChanged, ListDevicesRequest, ListDevicesResponse, ListLibraryRequest,
    ListLibraryResponse, ListVersionsRequest, ListVersionsResponse, OpenDownloadRequest,
    OpenDownloadResponse, PairingProof, PollPairingRequest, PollPairingResponse, ProtocolVersion,
    RefreshTicketRequest, RefreshTicketResponse, ResyncRequired, RevokeDeviceRequest,
    RevokeDeviceResponse, RevokeSelfRequest, RevokeSelfResponse, ServerEvent, SessionEnded,
    SessionProof, StartPairingRequest, StartPairingResponse, Superseded, VersionSummary,
};
protected!(
    StartPairingRequest,
    StartPairingResponse,
    PollPairingRequest,
    PollPairingResponse,
    BeginSessionRequest,
    BeginSessionResponse,
    CompleteSessionRequest,
    CompleteSessionResponse,
    RevokeSelfRequest,
    RevokeSelfResponse,
    ListDevicesRequest,
    ListDevicesResponse,
    Device,
    RevokeDeviceRequest,
    RevokeDeviceResponse,
    Discovery,
    ProtocolVersion,
    KeyFingerprint,
    OpenDownloadRequest,
    OpenDownloadResponse,
    DepotEndpoint,
    RefreshTicketRequest,
    RefreshTicketResponse,
    ErrorInfo,
    ServerEvent,
    Connected,
    Heartbeat,
    ResyncRequired,
    SessionEnded,
    Superseded,
    LibraryChanged,
    ListLibraryRequest,
    ListLibraryResponse,
    GameSummary,
    GetGameRequest,
    GetGameResponse,
    ListVersionsRequest,
    ListVersionsResponse,
    VersionSummary,
    GetVersionRequest,
    GetVersionResponse,
    SessionProof,
    PairingProof,
    DepotTicketClaims
);
use crate::proto::impluvium::manifest::v3::{
    Chunk, Chunking, Command, EmulatorRef, Entry, Header, LaunchOption, Manifest,
    ReleaseDescriptor, SetupStep,
};
protected!(
    ReleaseDescriptor,
    LaunchOption,
    Command,
    EmulatorRef,
    SetupStep,
    Manifest,
    Header,
    Chunking,
    Entry,
    Chunk
);
use crate::proto::impluvium::signed::v1::{Envelope, Signature};
protected!(Envelope, Signature);
use buffa_types::Timestamp;
protected!(Timestamp);
