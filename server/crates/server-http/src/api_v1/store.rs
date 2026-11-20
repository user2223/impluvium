// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Store listing and filters, guarded by store:read for browsers, store sessions and personal
//! tokens and devices. The policy refuses service tokens; later handlers apply that
//! account's age restrictions to the list and featured cards, and return only Game content in
//! the paged list. Featured cards need no type filter. Tags are sorted by name.
//! Query defaults are skip=0, take=10 (at most 50), sort=default, order=desc and
//! companyActions=published,developed. Default/newest sort by release date, recent by import
//! date, name by name. Tags, platforms and company actions are comma-separated. Unknown
//! platform names are ignored; a filter containing only unknown platforms yields no results.
//! The paging validator refuses negative and malformed integers rather than using parseInt's
//! partial coercion. Only the list is paged. Age-filtered answers must
//! remain no-store.
//! Administrators are exempt from age restrictions. For restricted accounts a game must
//! have at least one age rating and no banned organization/rating pair to be visible.

use server_api_types::contracts::catalog::CatalogTags;
use server_api_types::contracts::store::{FeaturedGames, StoreQuery, StoreResponse};

use super::{account_right, limits};
use crate::registry::typed::{JsonReply, NoCookies, NoHeaders, Nothing, QueryInput, placeholder};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetStore {
        state: (),
        params: Nothing,
        query: QueryInput<StoreQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<StoreResponse>,
        method: Method::Get,
        path: "/api/v1/store",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("skip", ParamType::String), scalar("take", ParamType::String), csv("tags"), csv("platform"), scalar("company", ParamType::String), csv("companyActions"), scalar("sort", ParamType::String), scalar("order", ParamType::String)],
    }
}

crate::endpoint! {
    GetStoreFeatured {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<FeaturedGames>,
        method: Method::Get,
        path: "/api/v1/store/featured",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetStoreTags {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CatalogTags>,
        method: Method::Get,
        path: "/api/v1/store/tags",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetStore>().expect("the route is valid"),
        placeholder::<GetStoreFeatured>().expect("the route is valid"),
        placeholder::<GetStoreTags>().expect("the route is valid"),
    ]
}
