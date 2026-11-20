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

use super::{JSON_BODY_LIMIT, LARGE_JSON_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{
    JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, QueryInput, placeholder,
};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetAdminImportGame {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminImportGames>,
        method: Method::Get,
        path: "/api/v1/admin/import/game",
        policy: admin_system("import:game:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminImportGame {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminImportGame>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminImportTask>,
        method: Method::Post,
        path: "/api/v1/admin/import/game",
        policy: admin_system("import:game:new", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminImportGameSearch {
        state: (),
        params: Nothing,
        query: QueryInput<AdminImportSearchQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminImportSearchResults>,
        method: Method::Get,
        path: "/api/v1/admin/import/game/search",
        policy: admin_system("import:game:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("q", ParamType::String)],
    }
}

crate::endpoint! {
    GetAdminImportMassversion {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminMassVersionGames>,
        method: Method::Get,
        path: "/api/v1/admin/import/massversion",
        policy: admin_system("import:version:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminImportMassversion {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminMassVersionImport>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminImportTask>,
        method: Method::Post,
        path: "/api/v1/admin/import/massversion",
        policy: admin_system("import:version:new", false),
        limits: limits(LARGE_JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminImportVersion {
        state: (),
        params: Nothing,
        query: QueryInput<AdminImportVersionQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminImportVersions>,
        method: Method::Get,
        path: "/api/v1/admin/import/version",
        policy: admin_system("import:version:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("id", ParamType::String)],
    }
}

crate::endpoint! {
    PostAdminImportVersion {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminImportVersion>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminImportTask>,
        method: Method::Post,
        path: "/api/v1/admin/import/version",
        policy: admin_system("import:version:new", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminImportVersionPreload {
        state: (),
        params: Nothing,
        query: QueryInput<AdminVersionPreloadQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminVersionPreload>,
        method: Method::Get,
        path: "/api/v1/admin/import/version/preload",
        policy: admin_system("import:version:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("id", ParamType::String), scalar("type", ParamType::String), scalar("version", ParamType::String)],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdminImportGame>().expect("the route is valid"),
        placeholder::<PostAdminImportGame>().expect("the route is valid"),
        placeholder::<GetAdminImportGameSearch>().expect("the route is valid"),
        placeholder::<GetAdminImportMassversion>().expect("the route is valid"),
        placeholder::<PostAdminImportMassversion>().expect("the route is valid"),
        placeholder::<GetAdminImportVersion>().expect("the route is valid"),
        placeholder::<PostAdminImportVersion>().expect("the route is valid"),
        placeholder::<GetAdminImportVersionPreload>().expect("the route is valid"),
    ]
}
