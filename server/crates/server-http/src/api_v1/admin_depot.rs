// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Depot administration uses the exact scoped system rights, without a setup alternative.
//! Later handlers list all scalar depot records, create an endpoint with a generated key,
//! and register an unimported game version from a JSON manifest and file list. Upload does
//! not receive file bytes and does not start an import task. Validate the existing game,
//! manifest v2, sixteen-byte key/IV arrays, unsigned byte counts and ranges. Manifest sizes
//! and offsets use decimal strings instead of imprecise JSON numbers. Inherited depot clients
//! send JSON numbers; accepting them on input remains an open point for the later handler.
//! Chunks form a dictionary as in real manifests; Nitro's literal chunks.string validator
//! is a bug and is not preserved. The complete body limit also bounds this dictionary.
//! Bound manifest JSON to 32 MiB. Redact keys, IVs and credential-bearing endpoints, and
//! keep all depot answers no-store. Never grant an implicit admin:manage to system tokens.

use server_api_types::contracts::admin_depot::{
    AdminDepot, AdminDepotCreate, AdminDepotUpload, AdminDepotUploaded, AdminDepots,
};

use super::{JSON_BODY_LIMIT, UPLOAD_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, placeholder};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminDepot {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminDepots>,
        method: Method::Get,
        path: "/api/v1/admin/depot",
        policy: admin_system("depot:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminDepot {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminDepotCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminDepot>,
        method: Method::Post,
        path: "/api/v1/admin/depot",
        policy: admin_system("depot:new", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminDepotUpload {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminDepotUpload>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminDepotUploaded>,
        method: Method::Post,
        path: "/api/v1/admin/depot/upload",
        policy: admin_system("depot:upload:new", false),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdminDepot>().expect("the route is valid"),
        placeholder::<PostAdminDepot>().expect("the route is valid"),
        placeholder::<PostAdminDepotUpload>().expect("the route is valid"),
    ]
}
