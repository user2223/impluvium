// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News reads require an account and news:read. The desktop store web token has no news
//! right and its store header does not fetch news; do not expand its rights for these routes.
//! Both reads return full article scalar columns, tags and only author id/displayName.
//! Validate NewsParams; a missing article is 404. List tags are repeated query values, not CSV.
//! A single tags=x is a one-element list; repeated keys preserve wire order.
//! An empty list (including a single empty tags=) equals an absent tag filter.
//! Validate NewsQuery::window: decimal paging rejects negatives, overflow and parseInt suffixes;
//! zero limit still means 10. Missing order is descending by publishedAt; skip defaults to 0.
//! Match ANY tag name and apply full-text search to ALL of title, description and content,
//! as the inherited manager does. No age filtering, count envelope or page cap is introduced.

use server_api_types::contracts::news::{NewsArticle, NewsList, NewsQuery};

use super::{account_right, limits};
use crate::registry::typed::{
    Id, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, QueryInput, placeholder,
};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetNews {
        state: (),
        params: Nothing,
        query: QueryInput<NewsQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsList>,
        method: Method::Get,
        path: "/api/v1/news",
        policy: account_right("news:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [scalar("limit", ParamType::String), scalar("skip", ParamType::String), scalar("order", ParamType::String), scalar("tags", ParamType::StringArray), scalar("search", ParamType::String)],
    }
}

crate::endpoint! {
    GetNewsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsArticle>,
        method: Method::Get,
        path: "/api/v1/news/{id}",
        policy: account_right("news:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetNews>().expect("the route is valid"),
        placeholder::<GetNewsId>().expect("the route is valid"),
    ]
}
