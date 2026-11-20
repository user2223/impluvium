// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Library administration requires the scoped Nitro system right, with the setup:run
//! alternative on source routes only. System tokens receive only their mapped scoped rights
//! (legacy setup maps to setup:run), never an implicit admin:manage. Personal tokens never
//! receive admin:manage either. Personal tokens and devices are not system credentials;
//! finished admin browser sessions pass, while store sessions do not.
//!
//! Later list handlers search names case-insensitively and merge recognized comma-separated
//! filters: version.none, metadata.featured, metadata.noCarousel, metadata.emptyDescription.
//! Unknown filters are ignored. Default/newest sort by release, recent by import, name by name;
//! defaults skip=0, limit=24 capped at 50, order=desc. Validate integer paging without fractional
//! or negative coercion. Return results/count, exactly the loaded library and version/depot
//! projections, and status either offline or { noVersions, unimportedVersions }. Project the
//! game's library to id/name/backend only; library:read must never expose its source options.
//! The libraries answer maps source ids to unimported paths, excluding active imports, and
//! hasLibraries counts configured sources. No administration route applies age restrictions.
//!
//! Sources return stored options verbatim, including credentials/paths: redact Debug and keep
//! every answer no-store. Stored options may be any bounded JSON; create/update require an
//! object. Validate the backend enum, instantiate and test the provider before saving, then
//! register it. Update preserves the backend and replaces options/name; missing update is 400
//! before save or 404 after a race. Delete removes the provider and returns 204, or 404 when
//! missing. Working records flatten the Library columns; fsStats is optional, never null,
//! omitted on update and when unavailable on list/create. Byte counts use decimal strings.

use server_api_types::contracts::admin_library::{
    AdminLibrariesResponse, AdminLibraryQuery, AdminLibraryResponse, LibrarySourceCreate,
    LibrarySourceDelete, LibrarySourceList, LibrarySourcePatch, WorkingLibrarySource,
};

use super::{JSON_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{
    JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing, QueryInput, placeholder,
};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetAdminLibrary {
        state: (),
        params: Nothing,
        query: QueryInput<AdminLibraryQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminLibraryResponse>,
        method: Method::Get,
        path: "/api/v1/admin/library",
        policy: admin_system("library:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("query", ParamType::String), scalar("skip", ParamType::String), scalar("limit", ParamType::String), scalar("sort", ParamType::String), scalar("order", ParamType::String), csv("filters")],
    }
}

crate::endpoint! {
    GetAdminLibraryLibraries {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminLibrariesResponse>,
        method: Method::Get,
        path: "/api/v1/admin/library/libraries",
        policy: admin_system("library:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminLibrarySources {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<LibrarySourceList>,
        method: Method::Get,
        path: "/api/v1/admin/library/sources",
        policy: admin_system("library:sources:read", true),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminLibrarySources {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<LibrarySourceCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<WorkingLibrarySource>,
        method: Method::Post,
        path: "/api/v1/admin/library/sources",
        policy: admin_system("library:sources:new", true),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminLibrarySources {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<LibrarySourcePatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<WorkingLibrarySource>,
        method: Method::Patch,
        path: "/api/v1/admin/library/sources",
        policy: admin_system("library:sources:update", true),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminLibrarySources {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<LibrarySourceDelete>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/admin/library/sources",
        policy: admin_system("library:sources:delete", true),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdminLibrary>().expect("the route is valid"),
        placeholder::<GetAdminLibraryLibraries>().expect("the route is valid"),
        placeholder::<GetAdminLibrarySources>().expect("the route is valid"),
        placeholder::<PostAdminLibrarySources>().expect("the route is valid"),
        placeholder::<PatchAdminLibrarySources>().expect("the route is valid"),
        placeholder::<DeleteAdminLibrarySources>().expect("the route is valid"),
    ]
}
