// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Test-only process peer. Guards raw input before either protobuf runtime.

use buffa::Message;
use buffa_types::Timestamp;
use corpus::{Corpus, array, expected, text};
use impluvium_protocol::{
    api::Codec,
    decode::{self, InputLimit, Projection, ProtectedMessage, Value as Projected},
    limits::{Kind, MessageKind, Occurrence},
    proto::impluvium::{
        manifest::v3::{
            Chunk, Chunking, Command, EmulatorRef, Entry, Header, LaunchOption, Manifest,
            ReleaseDescriptor, SetupStep,
        },
        signed::v1::{Envelope, Signature},
        v2::{
            BeginSessionRequest, BeginSessionResponse, CompleteSessionRequest,
            CompleteSessionResponse, Connected, DepotEndpoint, DepotTicketClaims, Device,
            Discovery, ErrorInfo, GameSummary, GetGameRequest, GetGameResponse, GetVersionRequest,
            GetVersionResponse, Heartbeat, KeyFingerprint, LibraryChanged, ListDevicesRequest,
            ListDevicesResponse, ListLibraryRequest, ListLibraryResponse, ListVersionsRequest,
            ListVersionsResponse, OpenDownloadRequest, OpenDownloadResponse, PairingProof,
            PollPairingRequest, PollPairingResponse, ProtocolVersion, RefreshTicketRequest,
            RefreshTicketResponse, ResyncRequired, RevokeDeviceRequest, RevokeDeviceResponse,
            RevokeSelfRequest, RevokeSelfResponse, ServerEvent, SessionEnded, SessionProof,
            StartPairingRequest, StartPairingResponse, Superseded, VersionSummary,
        },
    },
};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{self, Read, Write};

#[allow(dead_code)]
#[path = "../../../../crates/protocol/tests/support/corpus.rs"]
mod corpus;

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
fn observation(projection: &Projection) -> Value {
    let mut object = serde_json::Map::new();
    for rule in projection.message.fields() {
        let values: Vec<_> = projection
            .fields
            .iter()
            .filter(|(n, _)| *n == rule.number)
            .filter_map(|(_, v)| {
                if let Kind::Enum(values) = rule.kind {
                    let unknown = match v {
                        Projected::Enum(n) => !values.iter().any(|(_, v)| v == n),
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
                Some(match v {
                    Projected::Uint32(n) => json!(n),
                    Projected::Uint64(n) => json!(n.to_string()),
                    Projected::Int32(n) | Projected::Enum(n) => json!(n),
                    Projected::Int64(n) => json!(n.to_string()),
                    Projected::Bool(b) => json!(b),
                    Projected::String(s) => json!(s),
                    Projected::Bytes(b) => json!(hex::encode(b)),
                    Projected::UnknownEnumName(n) => json!({"unknownName": n}),
                    Projected::Message(m) => observation(m),
                    Projected::MapEntry(k, v) => json!([k, v]),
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
fn rejected(diagnostic: decode::Diagnostic) -> Value {
    json!({
        "accepted": false,
        "reason": format!("{:?}", diagnostic.reason),
        "field": diagnostic.field,
    })
}

fn exchange<M: ProtectedMessage + Serialize>(
    codec: Codec,
    bytes: &[u8],
    limit: InputLimit,
    fixed: Option<(&str, &Value)>,
) -> Value {
    let checked = match codec {
        Codec::Binary => decode::project_binary(M::KIND, bytes, limit),
        Codec::Json => decode::project_json(M::KIND, bytes, limit),
    };
    if let Some((id, fixed)) = fixed {
        let outcome = match &checked {
            Ok(projection) => json!({"value": observation(projection)}),
            Err(diagnostic) => {
                json!({"reason": format!("{:?}", diagnostic.reason), "field": diagnostic.field})
            }
        };
        assert_eq!(&outcome, fixed, "{id}");
    }

    // Call the public Rust reader on the original input, even for a rejected
    // projection. The TypeScript reader gets only the checked decode view.
    let result = match codec {
        Codec::Binary => decode::decode_binary::<M>(bytes, limit),
        Codec::Json => decode::decode_json::<M>(bytes, limit),
    };
    match result {
        Ok(model) => {
            let view = checked.expect("public reader accepted a rejected projection");
            json!({
                "accepted": true,
                "view": hex::encode(view.to_binary()),
                "wire": hex::encode(model.encode_to_vec()),
                "json": serde_json::to_string(&model).expect("ProtoJSON serialization"),
            })
        }
        Err(diagnostic) => rejected(diagnostic),
    }
}

fn connect_error(bytes: &[u8]) -> Value {
    match decode::decode_error_body(bytes) {
        Ok(body) => {
            let info = body.info().expect("typed error fixture");
            let wire = hex::encode(info.encode_to_vec());
            json!({
                "accepted": true, "view": wire, "wire": wire,
                "json": serde_json::to_string(info).unwrap(),
                "code": format!("{:?}", body.code()),
            })
        }
        Err(diagnostic) => rejected(diagnostic),
    }
}

fn request(input: &Value) -> Value {
    let message = text(&input["message"]);
    let codec = match text(&input["codec"]) {
        "binary" => Codec::Binary,
        "json" => Codec::Json,
        other => panic!("unknown codec {other}"),
    };
    let bytes = hex::decode(text(&input["hex"])).expect("request hex");
    if message == "ConnectError" {
        assert!(matches!(codec, Codec::Json));
        return connect_error(&bytes);
    }
    let kind = MessageKind::from_name(message).expect("request message");
    dispatch(kind, codec, &bytes, InputLimit::body(536_887_296), None)
}

fn dispatch(
    kind: MessageKind,
    codec: Codec,
    bytes: &[u8],
    limit: InputLimit,
    fixed: Option<(&str, &Value)>,
) -> Value {
    macro_rules! messages {
        ($($name:ident),* $(,)?) => {
            match kind {
                $(MessageKind::$name => exchange::<$name>(codec, bytes, limit, fixed),)*
            }
        };
    }
    messages!(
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
        DepotTicketClaims,
        ReleaseDescriptor,
        LaunchOption,
        Command,
        EmulatorRef,
        SetupStep,
        Manifest,
        Header,
        Chunking,
        Entry,
        Chunk,
        Envelope,
        Signature,
        Timestamp,
    )
}

fn corpus_shard(file: &str) -> Value {
    let corpus = Corpus::new();
    assert!(corpus.groups().iter().any(|name| name == file));
    assert!(
        file.starts_with("profile-")
            || matches!(file, "diagnostic-profile.json" | "large-limits-000.json")
    );
    let shard = corpus.pinned(file);
    let records: Vec<_> = array(&shard["cases"])
        .iter()
        .map(|case| {
            let operation = text(&case["operation"]);
            let (codec, field) = match operation {
                "scan-binary" | "binary-precheck" => (Codec::Binary, "wireHex"),
                "scan-json" | "json-precheck" => (Codec::Json, "rawJsonHex"),
                other => panic!("unclassified raw operation {other}"),
            };
            let input = &case["input"];
            let message = MessageKind::from_name(text(&input["message"])).unwrap();
            let limit = InputLimit::body(input["limit"].as_u64().unwrap_or(536_887_296) as usize);
            let bytes = corpus.bytes(&input[field]);
            let fixed = expected(&corpus, &shard, case);
            let result = if operation.ends_with("precheck") {
                // The largest boundary probes stop before model allocation.
                let scanned = match codec {
                    Codec::Binary => decode::scan_binary(message, &bytes, limit),
                    Codec::Json => decode::scan_json(message, &bytes, limit),
                };
                match scanned {
                    Ok(()) => json!({"accepted": true}),
                    Err(diagnostic) => rejected(diagnostic),
                }
            } else {
                dispatch(
                    message,
                    codec,
                    &bytes,
                    limit,
                    Some((text(&case["id"]), &fixed)),
                )
            };
            json!({"id": case["id"], "expected": fixed, "result": result})
        })
        .collect();
    json!(records)
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = if args.first().is_some_and(|arg| arg == "--corpus") {
        assert_eq!(args.len(), 2);
        corpus_shard(&args[1])
    } else {
        assert!(args.is_empty());
        let mut bytes = Vec::new();
        io::stdin()
            .take(16_777_217)
            .read_to_end(&mut bytes)
            .unwrap();
        assert!(bytes.len() <= 16_777_216);
        let requests: Vec<Value> = serde_json::from_slice(&bytes).expect("test requests");
        json!(requests.iter().map(request).collect::<Vec<_>>())
    };
    writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string(&result).unwrap()
    )
    .expect("write the response line");
}
