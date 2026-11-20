// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News administration uses scoped system news:read/create/delete rights, without setup.
//! Later reads share the public news query, ordering, search and projections (see news.rs).
//! The tags query is an array encoded as repeated keys, recorded explicitly in the registry.
//! The later extractor must refuse a nonempty single tags=x with 400, as Nitro does, rather
//! than promote it to a singleton array; a single empty tags= is treated as no filter.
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

use super::{UPLOAD_BODY_LIMIT, admin_system, limits, not_implemented};
use crate::registry::{BodyKind, Contract, Csrf, Method, ParamType, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/admin/news",
            admin_system("news:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<NewsList>()
                .query_shape::<NewsQuery>()
                .query_param("limit", ParamType::String)
                .query_param("skip", ParamType::String)
                .query_param("order", ParamType::String)
                .query_param("tags", ParamType::StringArray)
                .query_param("search", ParamType::String),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/news",
            admin_system("news:create", false),
            Contract::new(ResponseKind::Json, &[200], limits(UPLOAD_BODY_LIMIT))
                .response_shape::<NewsArticle>()
                .request_body(BodyKind::Multipart)
                .request_shape::<NewsCreateForm>()
                .csrf(Csrf::Required),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/news/{id}",
            admin_system("news:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<NewsArticle>()
                .path_param("id", ParamType::String),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Delete,
            "/api/v1/admin/news/{id}",
            admin_system("news:delete", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<NewsDeleted>()
                .path_param("id", ParamType::String)
                .csrf(Csrf::Required),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
