// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Registry inventory serialization and deterministic client route export.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use server_api_types::export::ShapeRoot;
use server_domain::policy::Policy;

use crate::registry::{
    AnswerKind, BodyKind, Contract, Csrf, HeaderSpec, ParamSpec, ParamType, Registry, RouteInfo,
    SocketFrames, SocketInfo,
};
use crate::router::FallbackInfo;

/// Renders the inventory as pretty-printed JSON.
pub fn render(registry: &Registry) -> String {
    let routes: Vec<Value> = registry.inventory().iter().map(route_json).collect();
    let websockets: Vec<_> = registry
        .socket_inventory()
        .into_iter()
        .map(socket_json)
        .collect();
    let fallbacks: Vec<Value> = registry.fallbacks().iter().map(fallback_json).collect();
    let connect: Vec<_> = registry
        .connect_inventory()
        .iter()
        .map(|info| {
            json!({
                "method": "POST",
                "path": info.path,
                "transport": "connect",
                "access_token": info.limit.access_token,
                "limits": {
                    "max_request_body_bytes": info.limit.request_bytes,
                    "max_response_body_bytes": info.limit.response_bytes,
                },
            })
        })
        .collect();
    let document = json!({
        "routes": routes, "websockets": websockets, "connect": connect, "fallbacks": fallbacks
    });
    serde_json::to_string_pretty(&document).unwrap_or_default()
}

fn socket_json(info: &SocketInfo) -> Value {
    json!({
        "method": SocketInfo::METHOD,
        "path": info.path.as_str(),
        "transport": "websocket",
        "upgrade_status": SocketInfo::STATUS,
        "policy": policy_json(&info.policy),
        "csrf": { "mode": SocketInfo::CSRF.as_str() },
        "server_to_client": frame_shapes(&info.server_to_client),
        "client_to_server": frame_shapes(&info.client_to_server),
    })
}

fn frame_shapes(frames: &SocketFrames) -> Value {
    json!({
        "text": frames.text_shape().map(ShapeRoot::name),
        "json": frames.json_shape().map(ShapeRoot::name),
    })
}

/// Serializes one inventory entry.
pub fn route_json(info: &RouteInfo) -> Value {
    let mut entry = json!({
        "method": info.method,
        "path": info.path,
        "policy": policy_json(&info.policy),
        "contract": contract_json(&info.contract),
    });
    if info.method == "GET" && !info.contract.allows_head() {
        entry["head"] = json!(false);
    }
    entry
}

fn fallback_json(info: &FallbackInfo) -> Value {
    json!({ "kind": info.kind, "status": info.status, "policy": policy_json(&info.policy) })
}

fn policy_json(policy: &Policy) -> Value {
    match (policy.public_reason(), policy.requirement()) {
        (Some(reason), _) => json!({ "access": "public", "reason": reason }),
        (None, Some(requirement)) => {
            let mut value = json!({
                "access": "protected",
                "rights": requirement.rights().iter().map(|right| right.as_str()).collect::<Vec<_>>(),
                "session": requirement.session().as_str(),
                "mfa": requirement.mfa().as_str(),
                "fresh_login_within_secs": requirement.fresh_login_within_secs(),
            });
            if !requirement.any_rights().is_empty() {
                value["any_rights"] = json!(
                    requirement
                        .any_rights()
                        .iter()
                        .map(|right| right.as_str())
                        .collect::<Vec<_>>()
                );
            }
            value
        }
        (None, None) => json!({ "access": "denied" }),
    }
}

fn params_json(params: &[ParamSpec]) -> Vec<Value> {
    params
        .iter()
        .map(|param| json!({ "name": param.name, "type": param.kind.as_str() }))
        .collect()
}

/// Serializes the stable server inventory contract.
pub fn contract_json(contract: &Contract) -> Value {
    let csrf = match contract.csrf_mode() {
        Csrf::Exempt(reason) => json!({ "mode": "exempt", "reason": reason }),
        other => json!({ "mode": other.as_str() }),
    };
    let limits = contract.limits();
    let mut value = json!({
        "path_params": params_json(contract.path_params()),
        "query_params": params_json(contract.query_params()),
        "request_body": contract.request_body_kind().as_str(),
        "response": contract.response().as_str(),
        "success_statuses": contract.success_statuses(),
        "csrf": csrf,
        "limits": {
            "max_body_bytes": limits.max_body_bytes,
            "timeout_ms": u64::try_from(limits.timeout.as_millis()).unwrap_or(u64::MAX),
        },
    });
    // The named shapes, the cookie and the cache rule are listed only where a contract
    // declares them.
    if let Some(object) = value.as_object_mut() {
        let shapes = [
            ("request_shape", contract.request_shape_name()),
            ("query_shape", contract.query_shape_name()),
            ("response_shape", contract.response_shape_name()),
        ];
        for (key, name) in shapes {
            if let Some(name) = name {
                object.insert(key.to_owned(), json!(name));
            }
        }
        if contract.session_cookie_is_set() {
            object.insert("sets_session_cookie".to_owned(), json!(true));
        }
        if contract.is_no_store() {
            object.insert("no_store".to_owned(), json!(true));
        }
    }
    value
}

/// Routes deliberately outside the browser client contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientExclusion {
    /// Registered HTTP method; HEAD is derived from GET.
    pub method: crate::registry::Method,
    /// Exact registered template.
    pub path: &'static str,
    /// Why this route has no client-map entry.
    pub reason: ExclusionReason,
}

/// Typed reasons for excluding a server route from the client map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExclusionReason {
    /// Supervisor probe, outside the versioned application API.
    HealthProbe,
    /// Top-level browser navigation, outside the fetch client.
    BrowserNavigation,
}

impl ExclusionReason {
    /// Stable inventory explanation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HealthProbe => "Supervisor health probe outside the versioned API",
            Self::BrowserNavigation => "Top-level browser navigation outside the fetch client",
        }
    }
}

/// Exhaustive exclusions: additions outside `/api/v1` must be classified here.
pub const CLIENT_EXCLUSIONS: &[ClientExclusion] = &[
    ClientExclusion {
        method: crate::registry::Method::Get,
        path: "/api/health/live",
        reason: ExclusionReason::HealthProbe,
    },
    ClientExclusion {
        method: crate::registry::Method::Get,
        path: "/api/health/ready",
        reason: ExclusionReason::HealthProbe,
    },
    ClientExclusion {
        method: crate::registry::Method::Get,
        path: "/auth/callback/oidc",
        reason: ExclusionReason::BrowserNavigation,
    },
    ClientExclusion {
        method: crate::registry::Method::Get,
        path: "/auth/oidc",
        reason: ExclusionReason::BrowserNavigation,
    },
    ClientExclusion {
        method: crate::registry::Method::Get,
        path: "/auth/signout",
        reason: ExclusionReason::BrowserNavigation,
    },
];

const HEADER: &str = "// SPDX-FileCopyrightText: 2026 the impluvium contributors\n\
// SPDX-License-Identifier: AGPL-3.0-only\n\
\n\
// Generated by `cargo xtask api-routes`. Do not edit.\n";

const TYPES: &str = r#"
import type * as S from "../shapes";

export type BodyCodec = "none" | "json" | "form" | "multipart" | "binary";
export type AnswerCodec = "json" | "text" | "empty" | "redirect" | "binary" | "stream";
export type RequestBody<C extends BodyCodec, D> = {
  codec: C;
  descriptor: D;
  input: C extends "none" ? never : C extends "multipart" ? FormData
    : C extends "binary" ? Blob | ArrayBuffer | Uint8Array : D;
};
export type Answer<S extends number, K extends AnswerCodec, D> = {
  status: S;
  kind: K;
  descriptor: D;
  body: K extends "json" ? D : K extends "text" ? string : K extends "binary" ? Blob
    : K extends "stream" ? ReadableStream<Uint8Array> : never;
};
export type Route<M extends string, P extends string, Params, Query, Body, Answers,
  Head extends boolean = M extends "GET" ? true : false> = {
  method: M;
  template: P;
  head: Head;
  params: Params;
  query: Query;
  body: Body;
  answers: Answers;
};
export type ParamMetadata = {
  name: string;
  type: "string" | "uuid" | "integer" | "boolean" | "string-array";
  validation: "text" | "hyphenated-uuid" | "boolean" | "array" | "unsigned-decimal";
  representation: "string" | "number" | "boolean" | "array";
  min?: number;
  max?: number;
};
export type QueryFieldMetadata = ParamMetadata & { codec: "scalar" | "repeated-key" | "csv" };
export type HeaderMetadata = { name: string; descriptor: string };
export type SessionCookieMetadata = {
  secure_name: string;
  plain_name: string;
  path: "/";
  http_only: true;
  same_site: "Lax";
  secure: "external-https";
  max_age: "seconds";
};
export type PolicyMetadata =
  | { access: "public"; reason: string }
  | { access: "denied" }
  | { access: "protected"; rights: readonly string[]; any_rights?: readonly string[];
      session: string; mfa: string; fresh_login_within_secs: number | null };
type AnswerMetadata<A> = A extends {
  status: infer S extends number; kind: infer K extends AnswerCodec;
} ? { status: S; kind: K; shape: string | null; headers: readonly HeaderMetadata[] } : never;
export type RegistryMetadata<M extends { [K in keyof M]: {
  method: string; template: string; head: boolean;
  body: { codec: BodyCodec }; answers: { status: number; kind: AnswerCodec };
} }> = { [K in keyof M]: {
  method: M[K]["method"];
  path: M[K]["template"];
  head: M[K]["head"];
  params: readonly ParamMetadata[];
  query: { codec: "url-encoded"; shape: string | null; fields: readonly QueryFieldMetadata[] };
  request: { codec: M[K]["body"]["codec"]; shape: string | null; headers: readonly HeaderMetadata[] };
  answers: readonly AnswerMetadata<M[K]["answers"]>[];
  session_cookie: SessionCookieMetadata | null;
  policy: PolicyMetadata;
  csrf: { mode: "not_applicable" | "required" | "same_origin_get" | "exempt"; reason?: string };
  limits: { max_body_bytes: number; timeout_ms: number };
  no_store: boolean;
} };
"#;

const SOCKET_TYPES: &str = r#"
import type * as S from "../shapes";
import type { PolicyMetadata } from "./routes";

/** JSON messages are text frames whose payload has been decoded. */
export type SocketMessages<Text, Json> = { text: Text; json: Json };
export type SocketContract<Path extends string, Server, Client> = {
  path: Path;
  serverToClient: Server;
  clientToServer: Client;
};
type FrameShapes = { text: string | null; json: string | null };
type SocketMetadata = { [Path in keyof RegistrySocketMap]: {
  method: "GET";
  path: Path;
  transport: "websocket";
  upgrade_status: 101;
  policy: PolicyMetadata;
  csrf: { mode: "required" };
  server_to_client: FrameShapes;
  client_to_server: FrameShapes;
} };
"#;

fn param_metadata(param: &ParamSpec) -> Value {
    let (validation, representation) = match param.kind {
        ParamType::String => ("text", "string"),
        ParamType::Uuid => ("hyphenated-uuid", "string"),
        ParamType::Integer => ("unsigned-decimal", "number"),
        ParamType::Boolean => ("boolean", "boolean"),
        ParamType::StringArray => ("array", "array"),
    };
    let mut value = json!({
        "name": param.name, "type": param.kind.as_str(),
        "validation": validation, "representation": representation,
    });
    if param.kind == ParamType::Integer {
        value["min"] = json!(0);
        value["max"] = json!(u32::MAX);
    }
    value
}

fn header_metadata(header: HeaderSpec) -> Value {
    let descriptor = match header {
        HeaderSpec::Location => "redirect target",
        HeaderSpec::ContentType => "wire media type",
        HeaderSpec::Etag => "object validator, possibly empty",
        HeaderSpec::IfNoneMatch => "optional conditional object validator",
        HeaderSpec::CacheControl => "cache directive",
        HeaderSpec::SetCookie => "session cookie mutation",
        HeaderSpec::PairingIntent => {
            "set to claim for browser requests without Origin or Fetch Metadata"
        }
    };
    json!({ "name": header.as_str(), "descriptor": descriptor })
}

/// Complete client metadata for one registered route; no handler is invoked.
pub fn client_metadata(info: &RouteInfo) -> Value {
    let contract = &info.contract;
    let headers: Vec<_> = contract
        .response_headers()
        .into_iter()
        .map(header_metadata)
        .collect();
    let answers: Vec<_> = contract
        .answers()
        .iter()
        .map(|answer| {
            let headers: Vec<_> = headers
                .iter()
                .filter(|header| {
                    answer.kind != AnswerKind::Empty || header["name"] != "Content-Type"
                })
                .cloned()
                .collect();
            json!({
                "status": answer.status, "kind": answer.kind.as_str(),
                "shape": answer.shape.as_ref().map(|shape| shape.name()), "headers": headers,
            })
        })
        .collect();
    let query: Vec<_> = contract
        .query_params()
        .iter()
        .map(|param| {
            let mut value = param_metadata(param);
            value["codec"] = json!(Contract::query_codec(param).as_str());
            value
        })
        .collect();
    let session_cookie = contract.session_cookie().map(|cookie| {
        json!({
            "secure_name": cookie.secure_name, "plain_name": cookie.plain_name,
            "path": cookie.path, "http_only": cookie.http_only, "same_site": cookie.same_site,
            "secure": "external-https", "max_age": "seconds",
        })
    });
    let common = contract_json(contract);
    json!({
        "method": info.method, "path": info.path, "head": info.method == "GET" && contract.allows_head(),
        "params": contract.path_params().iter().map(param_metadata).collect::<Vec<_>>(),
        "query": { "codec": "url-encoded", "shape": contract.query_shape_name(), "fields": query },
        "request": {
            "codec": contract.request_body_kind().as_str(), "shape": contract.request_shape_name(),
            "headers": contract.request_headers().into_iter().map(header_metadata).collect::<Vec<_>>(),
        },
        "answers": answers, "session_cookie": session_cookie,
        "policy": policy_json(&info.policy), "csrf": common["csrf"],
        "limits": common["limits"], "no_store": contract.is_no_store(),
    })
}

fn versioned(path: &str) -> bool {
    path == "/api/v1" || path.starts_with("/api/v1/")
}

fn validate_scope(inventory: &[RouteInfo]) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for exclusion in CLIENT_EXCLUSIONS {
        if versioned(exclusion.path) || !seen.insert((exclusion.method, exclusion.path)) {
            return Err(format!("invalid client exclusion: {}", exclusion.path));
        }
        if !inventory
            .iter()
            .any(|info| info.method == exclusion.method.as_str() && info.path == exclusion.path)
        {
            return Err(format!("stale client exclusion: {}", exclusion.path));
        }
    }
    for info in inventory {
        if !versioned(&info.path)
            && !CLIENT_EXCLUSIONS
                .iter()
                .any(|entry| entry.method.as_str() == info.method && entry.path == info.path)
        {
            return Err(format!("unclassified route: {} {}", info.method, info.path));
        }
    }
    Ok(())
}

fn shape_type(name: Option<&str>) -> String {
    name.map_or_else(|| "never".to_owned(), |name| format!("S.{name}"))
}

fn frame_type(frames: &SocketFrames) -> String {
    let text = shape_type(frames.text_shape().map(ShapeRoot::name));
    let json = shape_type(frames.json_shape().map(ShapeRoot::name));
    format!("SocketMessages<{text}, {json}>")
}

fn socket_files(sockets: &[&SocketInfo]) -> Result<(String, BTreeMap<String, Value>), String> {
    let mut types = format!("{HEADER}{SOCKET_TYPES}\nexport interface RegistrySocketMap {{\n");
    let mut metadata = BTreeMap::new();
    for info in sockets {
        let path = info.path.as_str();
        if !versioned(path) {
            return Err(format!("unclassified WebSocket: {path}"));
        }
        let server = frame_type(&info.server_to_client);
        let client = frame_type(&info.client_to_server);
        types.push_str(&format!(
            "  {path:?}: SocketContract<{path:?}, {server}, {client}>;\n"
        ));
        metadata.insert(path.to_owned(), socket_json(info));
    }
    types.push_str("}\n\nexport const registrySockets = ");
    types.push_str(&serde_json::to_string_pretty(&metadata).map_err(|error| error.to_string())?);
    types.push_str(" as const satisfies SocketMetadata;\n");
    Ok((types, metadata))
}

fn route_type(info: &RouteInfo) -> String {
    let contract = &info.contract;
    let params: Vec<_> = contract
        .path_params()
        .iter()
        .map(|param| {
            let kind = match param.kind {
                ParamType::String | ParamType::Uuid => "string",
                ParamType::Integer => "number",
                ParamType::Boolean => "boolean",
                ParamType::StringArray => "string[]",
            };
            format!("{:?}: {kind}", param.name)
        })
        .collect();
    let params = if params.is_empty() {
        "never".to_owned()
    } else {
        format!("{{ {} }}", params.join("; "))
    };
    let answers: Vec<_> = contract
        .answers()
        .iter()
        .map(|answer| {
            let shape = shape_type(answer.shape.as_ref().map(|shape| shape.name()));
            // Empty alternatives belong to their own status, while JSON null stays JSON null.
            let shape = if answer.kind == AnswerKind::Json || answer.kind == AnswerKind::Binary {
                format!("Exclude<{shape}, undefined>")
            } else {
                shape
            };
            format!(
                "Answer<{}, {:?}, {shape}>",
                answer.status,
                answer.kind.as_str()
            )
        })
        .collect();
    let head_override = if info.method == "GET" && !contract.allows_head() {
        ", false"
    } else {
        ""
    };
    format!(
        "Route<{:?}, {:?}, {params}, {}, RequestBody<{:?}, {}>, {}{head_override}>",
        info.method,
        info.path,
        shape_type(contract.query_shape_name()),
        contract.request_body_kind().as_str(),
        shape_type(contract.request_shape_name()),
        answers.join(" | "),
    )
}

/// Generates the owned, sorted file set directly from the router's registry.
pub fn files(registry: &Registry) -> Result<BTreeMap<String, String>, String> {
    let inventory = registry.inventory();
    let sockets = registry.socket_inventory();
    validate_scope(&inventory)?;
    let roots = registry_roots(&inventory, &sockets);
    let declared: BTreeSet<_> = server_api_types::export::validate_registry_roots(&roots)?
        .into_iter()
        .collect();
    let mut routes = format!("{HEADER}{TYPES}\nexport interface RegistryRouteMap {{\n");
    let mut metadata = BTreeMap::new();
    for info in inventory.iter().filter(|info| versioned(&info.path)) {
        let contract = &info.contract;
        for root in contract.shape_roots() {
            if !declared.contains(root.name()) {
                return Err(format!(
                    "unresolved shape {} on {} {}",
                    root.name(),
                    info.method,
                    info.path
                ));
            }
        }
        if (contract.request_body_kind() != BodyKind::None
            && contract.request_shape_name().is_none())
            || (!contract.query_params().is_empty() && contract.query_shape_name().is_none())
            || contract
                .answers()
                .iter()
                .any(|answer| answer.kind == AnswerKind::Json && answer.shape.is_none())
        {
            return Err(format!("missing shape on {} {}", info.method, info.path));
        }
        let key = format!("{} {}", info.method, info.path);
        routes.push_str(&format!("  {key:?}: {};\n", route_type(info)));
        metadata.insert(key, client_metadata(info));
    }
    routes.push_str("}\n\nexport const registryRoutes = ");
    routes.push_str(&serde_json::to_string_pretty(&metadata).map_err(|error| error.to_string())?);
    routes.push_str(" as const satisfies RegistryMetadata<RegistryRouteMap>;\n");
    let excluded: Vec<_> = CLIENT_EXCLUSIONS
        .iter()
        .map(|entry| {
            json!({
                "method": entry.method.as_str(), "path": entry.path, "reason": entry.reason.as_str(),
            })
        })
        .collect();
    let (socket_types, websockets) = socket_files(&sockets)?;
    let inventory = json!({
        "routes": metadata, "websockets": websockets, "excluded": excluded, "head": "declared-per-route",
    });
    let inventory = serde_json::to_string_pretty(&inventory).map_err(|error| error.to_string())?;
    Ok(BTreeMap::from([
        ("routes.ts".to_owned(), routes),
        ("sockets.ts".to_owned(), socket_types),
        ("inventory.json".to_owned(), format!("{inventory}\n")),
        (
            "index.ts".to_owned(),
            format!("{HEADER}\nexport * from \"./routes\";\nexport * from \"./sockets\";\n"),
        ),
    ]))
}

fn registry_roots(routes: &[RouteInfo], sockets: &[&SocketInfo]) -> Vec<ShapeRoot> {
    routes
        .iter()
        .flat_map(|info| info.contract.shape_roots())
        .chain(sockets.iter().flat_map(|&info| info.shape_roots()))
        .cloned()
        .collect()
}

/// Exports retained registry roots and the supplemental core/runtime roots.
pub fn export_shapes(registry: &Registry, directory: &Path) -> Result<(), String> {
    let roots = registry_roots(&registry.inventory(), &registry.socket_inventory());
    server_api_types::export::validate_registry_roots(&roots)?;
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    for root in roots {
        root.export(directory)?;
    }
    server_api_types::export::export_roots(directory)
}

/// Reads every file recursively. Missing output directories are empty; other errors propagate.
pub fn read_files(directory: &Path) -> Result<BTreeMap<String, String>, String> {
    fn visit(
        root: &Path,
        directory: &Path,
        files: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if directory == root && error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(());
            }
            Err(error) => return Err(error.to_string()),
        };
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if kind.is_dir() {
                visit(root, &path, files)?;
            } else if kind.is_file() {
                let name = path
                    .strip_prefix(root)
                    .map_err(|error| error.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
                files.insert(name, bytes);
            } else {
                return Err("generated output contains a non-regular file".to_owned());
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    visit(directory, directory, &mut files)?;
    Ok(files)
}

/// Compares the complete recursive file set and exact bytes, without repairing anything.
pub fn compare_files(
    expected: &BTreeMap<String, String>,
    actual: &BTreeMap<String, String>,
) -> Result<(), String> {
    let missing: Vec<_> = expected
        .keys()
        .filter(|name| !actual.contains_key(*name))
        .collect();
    let stray: Vec<_> = actual
        .keys()
        .filter(|name| !expected.contains_key(*name))
        .collect();
    let changed: Vec<_> = expected
        .iter()
        .filter(|(name, bytes)| actual.get(*name).is_some_and(|found| found != *bytes))
        .map(|(name, _)| name)
        .collect();
    if missing.is_empty() && stray.is_empty() && changed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "route map drift (missing: {missing:?}, stray: {stray:?}, changed: {changed:?}); run cargo xtask api-routes"
        ))
    }
}

/// Writes the owned file set, or checks the existing set without writes.
pub fn synchronize(registry: &Registry, directory: &Path, check: bool) -> Result<(), String> {
    let expected = files(registry)?;
    let actual = read_files(directory)?;
    if check {
        return compare_files(&expected, &actual);
    }
    if directory.exists() {
        std::fs::remove_dir_all(directory).map_err(|error| error.to_string())?;
    }
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    for (name, content) in expected {
        std::fs::write(directory.join(name), content).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
