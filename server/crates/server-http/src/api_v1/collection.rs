// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Collections belong to the caller's account; service tokens have no account and are refused
//! by the policy gate. Named rights preserve the desktop store window's collection controls.
//! The list excludes the default library. Reads and additions apply age restrictions, and
//! only the default-library read loads this account's play time. All answers are no-store.
//!
//! Before any read, add, removal or deletion by id, verify ownership of the collection. In
//! particular the old upsert's owner filter on the update branch does not protect its create
//! branch: check the owner before creating an entry. Non-default routes must reject default
//! collection ids, including the real stored id, not just the literal default segment.
//! Literal /default and /default/entry paths take precedence over /{id} and /{id}/entry;
//! registry/path.rs already permits this overlap. Validate CollectionParams and CollectionGameId.
//! Create accepts a string name; entry writes accept JSON { id: gameId }. Keep the existing
//! answers: adding a non-default entry returns the entry, the other entry writes return {},
//! deleting a collection returns { success: true }. A missing removal returns 404 for a
//! non-default entry, while removing a missing default entry still returns {}. Never remove
//! a fallback record. The default library is created lazily for the caller when needed.
//! Administrators are exempt from age restrictions. For restricted accounts a game must
//! have at least one age rating and no banned organization/rating pair to be visible.

use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::collection::{
    Collection, CollectionCreate, CollectionDeleted, CollectionEntry, CollectionGameId,
    CollectionList, DefaultCollection,
};

use super::{JSON_BODY_LIMIT, account_right, limits};
use crate::registry::typed::{
    Id, JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetCollection {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CollectionList>,
        method: Method::Get,
        path: "/api/v1/collection",
        policy: account_right("collections:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostCollection {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<CollectionCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<Collection>,
        method: Method::Post,
        path: "/api/v1/collection",
        policy: account_right("collections:new"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetCollectionDefault {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<DefaultCollection>,
        method: Method::Get,
        path: "/api/v1/collection/default",
        policy: account_right("collections:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostCollectionDefaultEntry {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Post,
        path: "/api/v1/collection/default/entry",
        policy: account_right("library:add"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteCollectionDefaultEntry {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Delete,
        path: "/api/v1/collection/default/entry",
        policy: account_right("library:remove"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetCollectionId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<Collection>,
        method: Method::Get,
        path: "/api/v1/collection/{id}",
        policy: account_right("collections:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteCollectionId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CollectionDeleted>,
        method: Method::Delete,
        path: "/api/v1/collection/{id}",
        policy: account_right("collections:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostCollectionIdEntry {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CollectionEntry>,
        method: Method::Post,
        path: "/api/v1/collection/{id}/entry",
        policy: account_right("collections:add"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteCollectionIdEntry {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Delete,
        path: "/api/v1/collection/{id}/entry",
        policy: account_right("collections:remove"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetCollection>().expect("the route is valid"),
        placeholder::<PostCollection>().expect("the route is valid"),
        placeholder::<GetCollectionDefault>().expect("the route is valid"),
        placeholder::<PostCollectionDefaultEntry>().expect("the route is valid"),
        placeholder::<DeleteCollectionDefaultEntry>().expect("the route is valid"),
        placeholder::<GetCollectionId>().expect("the route is valid"),
        placeholder::<DeleteCollectionId>().expect("the route is valid"),
        placeholder::<PostCollectionIdEntry>().expect("the route is valid"),
        placeholder::<DeleteCollectionIdEntry>().expect("the route is valid"),
    ]
}
