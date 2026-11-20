// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Import routes use import:game:read/new and import:version:read/new, without setup.
//! Later game preparation returns unimported paths excluding active imports, with source
//! summaries (id/name/backend) only, never options or filesystem statistics. Validate nonempty
//! paths against the provider; reject duplicate metadata imports with 400. Submissions start
//! a task with optional metadata; absence means manual metadata. Search requires nonempty q, sorts by fuzzy score,
//! and returns 404 when no provider produced results. Provider ids remain extensible strings.
//!
//! Version preparation requires a nonempty game id and a configured library (404), returning
//! versions/type or 400 when unavailable. Mass preparation filters offline/empty games, so
//! versions is always present. Version and mass submissions start tasks, not synchronous
//! imports. Defaults are onlySetup=false, delta=false, requiredContent=[], setupMode=false.
//! A mass task processes in order, skips failed/empty preloads, chooses the first discovered
//! executable and forces delta=false/requiredContent=[]; the accepted displayName is currently
//! ignored by that loop. Preserve this distinction for later handlers. Preload validates its
//! three query strings and returns a discriminated executable array. Nitro wraps even invalid
//! discovery results in 500 through its broad catch; error mapping remains an open point.
//! Mass submissions accept up to 1 MiB of JSON because the UI preselects every pending version.
//! Contracts deliberately refuse explicit nulls; Nitro strips top-level nulls and the UI never
//! sends them. Keep preparation/task answers no-store. No age filtering.

use server_api_types::contracts::admin_import::{
    AdminImportGame, AdminImportGames, AdminImportSearchQuery, AdminImportSearchResults,
    AdminImportTask, AdminImportVersion, AdminImportVersionQuery, AdminImportVersions,
    AdminMassVersionGames, AdminMassVersionImport, AdminVersionPreload, AdminVersionPreloadQuery,
};

use super::{JSON_BODY_LIMIT, LARGE_JSON_BODY_LIMIT, admin_system, limits, not_implemented};
use crate::registry::{BodyKind, Contract, Csrf, Method, ParamType, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/admin/import/game",
            admin_system("import:game:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminImportGames>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/import/game",
            admin_system("import:game:new", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminImportGame>()
                .response_shape::<AdminImportTask>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/import/game/search",
            admin_system("import:game:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .query_shape::<AdminImportSearchQuery>()
                .query_param("q", ParamType::String)
                .response_shape::<AdminImportSearchResults>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/import/massversion",
            admin_system("import:version:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminMassVersionGames>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/import/massversion",
            admin_system("import:version:new", false),
            Contract::new(ResponseKind::Json, &[200], limits(LARGE_JSON_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminMassVersionImport>()
                .response_shape::<AdminImportTask>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/import/version",
            admin_system("import:version:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .query_shape::<AdminImportVersionQuery>()
                .query_param("id", ParamType::String)
                .response_shape::<AdminImportVersions>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/import/version",
            admin_system("import:version:new", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminImportVersion>()
                .response_shape::<AdminImportTask>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/import/version/preload",
            admin_system("import:version:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .query_shape::<AdminVersionPreloadQuery>()
                .query_param("id", ParamType::String)
                .query_param("type", ParamType::String)
                .query_param("version", ParamType::String)
                .response_shape::<AdminVersionPreload>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
