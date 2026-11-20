// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Company administration uses the named Nitro system right. Only finished
//! browser sessions and system tokens qualify; the latter need the named right too.
//!
//! Later handlers validate AdminCompanyParams and return 404 for missing companies/games.
//! List/create/patch return scalar CatalogCompany; detail flattens developed/published to id
//! arrays and returns distinct scalar games. Creation builds a manual metadata record and
//! internal-read logo/banner objects. Scalar patches whitelist the DTO, ignore a body id,
//! reject null and Prisma operation objects, and never forward arbitrary input to Prisma.
//! Refusing explicit nulls is deliberate: Nitro strips top-level nulls and the UI never sends them.
//! POST game requires developed or published and returns the scalar game plus selected
//! developer/publisher ids. PATCH toggles one relation; DELETE disconnects both; both are 204.
//! Company deletion is 204 and must not delete a fallback record.
//!
//! Banner/icon multipart bodies are bounded to 32 MiB including framing, after CSRF and
//! policy. Any file field name is accepted; only the first file is used and one is required.
//! Text parts are ignored. Later parsing/storage checks company existence (400 for an invalid
//! upload target), replaces its object, commits or dumps the staged upload, and returns
//! { id: objectReference }. These are metadata object ids, never file bytes or a company id.
//! Answers are no-store: related games carry library paths, and metadata updates are private.

use server_api_types::contracts::admin_company::{
    AdminCompanyCreate, AdminCompanyGame, AdminCompanyGameCreate, AdminCompanyGameDelete,
    AdminCompanyGamePatch, AdminCompanyImage, AdminCompanyImageForm, AdminCompanyList,
    AdminCompanyPatch, AdminCompanyResponse,
};
use server_api_types::contracts::catalog::CatalogCompany;

use super::{JSON_BODY_LIMIT, UPLOAD_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{
    Id, JsonBody, JsonReply, MultipartBody, NoContent, NoCookies, NoHeaders, Nothing, PathInput,
    placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminCompany {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminCompanyList>,
        method: Method::Get,
        path: "/api/v1/admin/company",
        policy: admin_system("company:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminCompany {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminCompanyCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CatalogCompany>,
        method: Method::Post,
        path: "/api/v1/admin/company",
        policy: admin_system("company:create", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminCompanyId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminCompanyResponse>,
        method: Method::Get,
        path: "/api/v1/admin/company/{id}",
        policy: admin_system("company:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminCompanyId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminCompanyPatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CatalogCompany>,
        method: Method::Patch,
        path: "/api/v1/admin/company/{id}",
        policy: admin_system("company:update", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminCompanyId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/admin/company/{id}",
        policy: admin_system("company:delete", false),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminCompanyIdBanner {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: MultipartBody<AdminCompanyImageForm>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminCompanyImage>,
        method: Method::Post,
        path: "/api/v1/admin/company/{id}/banner",
        policy: admin_system("company:update", false),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminCompanyIdIcon {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: MultipartBody<AdminCompanyImageForm>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminCompanyImage>,
        method: Method::Post,
        path: "/api/v1/admin/company/{id}/icon",
        policy: admin_system("company:update", false),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminCompanyIdGame {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminCompanyGameCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminCompanyGame>,
        method: Method::Post,
        path: "/api/v1/admin/company/{id}/game",
        policy: admin_system("company:update", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminCompanyIdGame {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminCompanyGamePatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Patch,
        path: "/api/v1/admin/company/{id}/game",
        policy: admin_system("company:update", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminCompanyIdGame {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminCompanyGameDelete>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/admin/company/{id}/game",
        policy: admin_system("company:update", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdminCompany>().expect("the route is valid"),
        placeholder::<PostAdminCompany>().expect("the route is valid"),
        placeholder::<GetAdminCompanyId>().expect("the route is valid"),
        placeholder::<PatchAdminCompanyId>().expect("the route is valid"),
        placeholder::<DeleteAdminCompanyId>().expect("the route is valid"),
        placeholder::<PostAdminCompanyIdBanner>().expect("the route is valid"),
        placeholder::<PostAdminCompanyIdIcon>().expect("the route is valid"),
        placeholder::<PostAdminCompanyIdGame>().expect("the route is valid"),
        placeholder::<PatchAdminCompanyIdGame>().expect("the route is valid"),
        placeholder::<DeleteAdminCompanyIdGame>().expect("the route is valid"),
    ]
}
