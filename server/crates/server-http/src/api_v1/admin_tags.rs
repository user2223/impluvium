// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tag administration uses the exact inherited system right. Creation
//! deliberately checks tags:read, not tags:create, matching Nitro. Only finished admin browser
//! sessions and scoped system tokens pass; personal tokens, devices and store sessions do not.
//! Later handlers validate AdminTagParams, sort the bare tag list by name ascending, create
//! from a string name, and return 404 when deletion removes nothing. Deletion returns 204.
//! Scalar tag answers contain no caller data or secrets; API default caching still applies.

use server_api_types::contracts::admin_tags::AdminTagCreate;
use server_api_types::contracts::catalog::{CatalogTag, CatalogTags};

use super::{JSON_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{
    Id, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing, PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminTags {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CatalogTags>,
        method: Method::Get,
        path: "/api/v1/admin/tags",
        policy: admin_system("tags:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminTags {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminTagCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CatalogTag>,
        method: Method::Post,
        path: "/api/v1/admin/tags",
        policy: admin_system("tags:read", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminTagsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/admin/tags/{id}",
        policy: admin_system("tags:delete", false),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdminTags>().expect("the route is valid"),
        placeholder::<PostAdminTags>().expect("the route is valid"),
        placeholder::<DeleteAdminTagsId>().expect("the route is valid"),
    ]
}
