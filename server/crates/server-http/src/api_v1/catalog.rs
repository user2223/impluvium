// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Public catalog metadata requires store:read, including in the desktop store window.
//! The policy requires an account credential and rejects service tokens before the handler.
//! The game handler applies age restrictions before fetching details and answers 404 when
//! restricted or missing, includes only this account's play time, computes ratings and version
//! sizes in descending version order, preserves null size failures, and deduplicates platforms
//! from setups/launches. Versions themselves are deleted from the answer; do not expose their
//! manifests, file lists or launch commands. Company and tag lookups answer 404 when missing.
//! Convert all byte sizes and the review-count sum to decimal strings and dates to Timestamp.
//! Path ids are opaque nonempty strings validated with CatalogParams, not necessarily UUIDs.
//! Administrators are exempt from age restrictions. For restricted accounts a game must
//! have at least one age rating and no banned organization/rating pair to be visible.

use server_api_types::contracts::catalog::{CompanyResponse, GameResponse, TagResponse};

use super::{account_right, limits};
use crate::registry::typed::{
    Id, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetGamesId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<GameResponse>,
        method: Method::Get,
        path: "/api/v1/games/{id}",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetCompaniesId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CompanyResponse>,
        method: Method::Get,
        path: "/api/v1/companies/{id}",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetTagsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<TagResponse>,
        method: Method::Get,
        path: "/api/v1/tags/{id}",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetGamesId>().expect("the route is valid"),
        placeholder::<GetCompaniesId>().expect("the route is valid"),
        placeholder::<GetTagsId>().expect("the route is valid"),
    ]
}
