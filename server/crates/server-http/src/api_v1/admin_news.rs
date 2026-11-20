// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News administration uses scoped system news:read/create/delete rights, without setup.
//! Later reads share the public news query, ordering, search and projections (see news.rs).
//! The tags query is an array encoded as repeated keys, recorded explicitly in the registry.
//! A single tags=x is a one-element list; repeated keys preserve wire order.
//! An empty list (including a single empty tags=) equals an absent tag filter.
//! Validate NewsParams and return 404 for a missing article on GET. Deletion preserves the
//! inherited { success: true } even for an unknown id; delete the associated cover as system
//! only when an article exists, and never delete a fallback article or object.
//!
//! Creation is bounded multipart, never JSON: required title/description/content text, optional
//! tags text defaulting to "[]", parsed as a JSON string array; reject invalid JSON, nonarrays
//! and nonstring members with 400. This makes the manager's string[] expectation explicit.
//! Empty title/description/content are accepted. Last text part per name wins; arbitrary file
//! part names are accepted, the first nonempty filename is used and later files are ignored.
//! A file is optional. Create the cover with internal:read, connect or create tags by unique
//! name and connect authorId to the system account, include author id/displayName and tags,
//! and commit uploads only after article creation succeeds. Roll back pending uploads on error.
//! Do not expand the optional author relation into a full account or invent an update endpoint.

use server_api_types::contracts::news::{
    NewsArticle, NewsCreateForm, NewsDeleted, NewsList, NewsQuery,
};

use super::{UPLOAD_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{
    Id, JsonReply, MultipartBody, NoCookies, NoHeaders, Nothing, PathInput, QueryInput, placeholder,
};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetAdminNews {
        state: (),
        params: Nothing,
        query: QueryInput<NewsQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsList>,
        method: Method::Get,
        path: "/api/v1/admin/news",
        policy: admin_system("news:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [scalar("limit", ParamType::String), scalar("skip", ParamType::String), scalar("order", ParamType::String), scalar("tags", ParamType::StringArray), scalar("search", ParamType::String)],
    }
}

crate::endpoint! {
    PostAdminNews {
        state: (),
        params: Nothing,
        query: Nothing,
        body: MultipartBody<NewsCreateForm>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsArticle>,
        method: Method::Post,
        path: "/api/v1/admin/news",
        policy: admin_system("news:create", false),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminNewsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsArticle>,
        method: Method::Get,
        path: "/api/v1/admin/news/{id}",
        policy: admin_system("news:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminNewsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsDeleted>,
        method: Method::Delete,
        path: "/api/v1/admin/news/{id}",
        policy: admin_system("news:delete", false),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdminNews>().expect("the route is valid"),
        placeholder::<PostAdminNews>().expect("the route is valid"),
        placeholder::<GetAdminNewsId>().expect("the route is valid"),
        placeholder::<DeleteAdminNewsId>().expect("the route is valid"),
    ]
}
