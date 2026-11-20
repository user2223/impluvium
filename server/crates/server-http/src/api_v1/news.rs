// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News reads require an account and news:read. The desktop store web token has no news
//! right and its store header does not fetch news; do not expand its rights for these routes.
//! Both reads return full article scalar columns, tags and only author id/displayName.
//! Validate NewsParams; a missing article is 404. List tags are repeated query values, not CSV.
//! The later extractor must preserve tags as an array of repeated keys despite the registry's
//! String parameter metadata. Refuse a nonempty single tags=x with 400, as Nitro does; never
//! promote a scalar to a singleton array. Nitro treats a single empty tags= as no filter.
//! Validate NewsQuery::window: decimal paging rejects negatives, overflow and parseInt suffixes;
//! zero limit still means 10. Missing order is descending by publishedAt; skip defaults to 0.
//! Match ANY tag name and apply full-text search to ALL of title, description and content,
//! as the inherited manager does. No age filtering, count envelope or page cap is introduced.

use server_api_types::contracts::news::{NewsArticle, NewsList, NewsQuery};

use super::{account_right, limits, not_implemented};
use crate::registry::{Contract, Method, ParamType, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/news",
            account_right("news:read"),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<NewsList>()
                .query_shape::<NewsQuery>()
                .query_param("limit", ParamType::String)
                .query_param("skip", ParamType::String)
                .query_param("order", ParamType::String)
                .query_param("tags", ParamType::String)
                .query_param("search", ParamType::String),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/news/{id}",
            account_right("news:read"),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<NewsArticle>()
                .path_param("id", ParamType::String),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
