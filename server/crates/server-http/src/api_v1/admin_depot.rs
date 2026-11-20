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

use super::{JSON_BODY_LIMIT, UPLOAD_BODY_LIMIT, admin_system, limits, not_implemented};
use crate::registry::{BodyKind, Contract, Csrf, Method, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/admin/depot",
            admin_system("depot:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminDepots>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/depot",
            admin_system("depot:new", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminDepotCreate>()
                .response_shape::<AdminDepot>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/depot/upload",
            admin_system("depot:upload:new", false),
            Contract::new(ResponseKind::Json, &[200], limits(UPLOAD_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminDepotUpload>()
                .response_shape::<AdminDepotUploaded>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
