// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The library and the collections of the account that asks.
//!
//! A collection of another account answers like one that does not exist, for administrators as
//! well. The library has its own path and cannot be reached by an id. Games that are hidden from
//! the account are neither listed nor counted, and cannot be added. They stay in the collections
//! and are back as soon as somebody may see them again.
//!
//! Adding a game that is there already and removing one that is not change nothing, so a request
//! can be sent again when its answer got lost.

use std::sync::Arc;

use server_api_types::contracts::collection::{
    CollectionCreate, CollectionCreated, CollectionGameId, CollectionGames, CollectionOverview,
    CollectionQuery, CollectionSummary, LibrarySummary,
};
use server_api_types::contracts::store::{GameList, GameListQuery};
use server_api_types::{ErrorCode, FieldError};
use server_domain::ports::StoreError;
use server_domain::ports::collections::{CollectionName, Collections, OwnList};
use server_domain::principal::Principal;
use server_domain::record_id::{CollectionId, GameId};

use super::admin_library::number;
use super::store::{asked, list, viewer};
use super::{JSON_BODY_LIMIT, account_right, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    Context, Id, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing, PathInput,
    QueryInput, bind,
};
use crate::registry::{Csrf, Method, ParamType, Route};

fn missing() -> HttpError {
    HttpError::new(ErrorCode::NotFound)
}

fn not_ready(_: StoreError) -> HttpError {
    HttpError::new(ErrorCode::NotReady)
}

fn collection(id: &str) -> Result<OwnList, HttpError> {
    CollectionId::parse(id)
        .map(OwnList::Collection)
        .ok_or_else(missing)
}

crate::endpoint! {
    GetCollection {
        state: Arc<dyn Collections>,
        params: Nothing,
        query: QueryInput<CollectionQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CollectionOverview>,
        method: Method::Get,
        path: "/api/v1/collection",
        policy: account_right("collections:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("game", ParamType::String)],
    }
}

crate::endpoint! {
    PostCollection {
        state: Arc<dyn Collections>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<CollectionCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CollectionCreated>,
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
        state: Arc<dyn Collections>,
        params: Nothing,
        query: QueryInput<GameListQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CollectionGames>,
        method: Method::Get,
        path: "/api/v1/collection/default",
        policy: account_right("collections:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("query", ParamType::String), scalar("sort", ParamType::String), scalar("skip", ParamType::String), scalar("limit", ParamType::String)],
    }
}

crate::endpoint! {
    PostCollectionDefaultEntry {
        state: Arc<dyn Collections>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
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
        state: Arc<dyn Collections>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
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
        state: Arc<dyn Collections>,
        params: PathInput<String, Id>,
        query: QueryInput<GameListQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CollectionGames>,
        method: Method::Get,
        path: "/api/v1/collection/{id}",
        policy: account_right("collections:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("query", ParamType::String), scalar("sort", ParamType::String), scalar("skip", ParamType::String), scalar("limit", ParamType::String)],
    }
}

crate::endpoint! {
    DeleteCollectionId {
        state: Arc<dyn Collections>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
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
        state: Arc<dyn Collections>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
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
        state: Arc<dyn Collections>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<CollectionGameId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/collection/{id}/entry",
        policy: account_right("collections:remove"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

async fn overview(
    context: Context<GetCollection>,
    (): (),
    query: CollectionQuery,
    (): (),
) -> Result<JsonReply<CollectionOverview>, HttpError> {
    let viewer = viewer(context.principal.principal())?;
    let invalid = || HttpError::new(ErrorCode::InvalidQuery);
    let game = query
        .game
        .map(|id| GameId::parse(&id).ok_or_else(invalid))
        .transpose()?;
    let lists = context.state.lists(viewer, game);
    let lists = lists.await.map_err(not_ready)?;
    let collections = lists.collections.into_iter().map(|one| CollectionSummary {
        id: one.id.to_string(),
        name: one.name,
        games: number(one.summary.games),
        has_game: one.summary.holds_game,
    });
    Ok(JsonReply(CollectionOverview {
        library: LibrarySummary {
            games: number(lists.library.games),
            has_game: lists.library.holds_game,
        },
        collections: collections.collect(),
    }))
}

async fn games(
    collections: &dyn Collections,
    principal: &Principal,
    own: OwnList,
    query: GameListQuery,
) -> Result<JsonReply<CollectionGames>, HttpError> {
    let found = collections.games(viewer(principal)?, own, asked(query)?);
    let found = found.await.map_err(not_ready)?.ok_or_else(missing)?;
    let GameList { results, count } = list(found.cards);
    Ok(JsonReply(CollectionGames {
        name: found.name,
        results,
        count,
    }))
}

async fn library(
    context: Context<GetCollectionDefault>,
    (): (),
    query: GameListQuery,
    (): (),
) -> Result<JsonReply<CollectionGames>, HttpError> {
    let principal = context.principal.principal();
    games(&*context.state, principal, OwnList::Library, query).await
}

async fn one(
    context: Context<GetCollectionId>,
    id: String,
    query: GameListQuery,
    (): (),
) -> Result<JsonReply<CollectionGames>, HttpError> {
    let principal = context.principal.principal();
    games(&*context.state, principal, collection(&id)?, query).await
}

async fn create(
    context: Context<PostCollection>,
    (): (),
    (): (),
    body: CollectionCreate,
) -> Result<JsonReply<CollectionCreated>, HttpError> {
    let viewer = viewer(context.principal.principal())?;
    let name = CollectionName::parse(&body.name).ok_or_else(|| {
        let field = FieldError::new("name", "invalid");
        HttpError::with_fields(ErrorCode::InvalidRequestBody, vec![field])
    })?;
    let id = context.state.create(viewer, name).await;
    let id = id.map_err(not_ready)?.to_string();
    Ok(JsonReply(CollectionCreated { id }))
}

/// Answers a change of a list. `false` means that there is no such list or game.
fn changed(answer: Result<bool, StoreError>) -> Result<NoContent, HttpError> {
    match answer {
        Ok(true) => Ok(NoContent),
        Ok(false) => Err(missing()),
        Err(error) => Err(not_ready(error)),
    }
}

async fn delete(
    context: Context<DeleteCollectionId>,
    id: String,
    (): (),
    (): (),
) -> Result<NoContent, HttpError> {
    let viewer = viewer(context.principal.principal())?;
    let id = CollectionId::parse(&id).ok_or_else(missing)?;
    changed(context.state.delete(viewer, id).await)
}

async fn add(
    collections: &dyn Collections,
    principal: &Principal,
    own: OwnList,
    game: &CollectionGameId,
) -> Result<NoContent, HttpError> {
    let viewer = viewer(principal)?;
    let game = GameId::parse(&game.id).ok_or_else(missing)?;
    changed(collections.add(viewer, own, game).await)
}

async fn take(
    collections: &dyn Collections,
    principal: &Principal,
    own: OwnList,
    game: &CollectionGameId,
) -> Result<NoContent, HttpError> {
    let viewer = viewer(principal)?;
    let game = GameId::parse(&game.id).ok_or_else(missing)?;
    changed(collections.remove(viewer, own, game).await)
}

async fn add_to_library(
    context: Context<PostCollectionDefaultEntry>,
    (): (),
    (): (),
    game: CollectionGameId,
) -> Result<NoContent, HttpError> {
    let principal = context.principal.principal();
    add(&*context.state, principal, OwnList::Library, &game).await
}

async fn take_from_library(
    context: Context<DeleteCollectionDefaultEntry>,
    (): (),
    (): (),
    game: CollectionGameId,
) -> Result<NoContent, HttpError> {
    let principal = context.principal.principal();
    take(&*context.state, principal, OwnList::Library, &game).await
}

async fn add_to_one(
    context: Context<PostCollectionIdEntry>,
    id: String,
    (): (),
    game: CollectionGameId,
) -> Result<NoContent, HttpError> {
    let principal = context.principal.principal();
    add(&*context.state, principal, collection(&id)?, &game).await
}

async fn take_from_one(
    context: Context<DeleteCollectionIdEntry>,
    id: String,
    (): (),
    game: CollectionGameId,
) -> Result<NoContent, HttpError> {
    let principal = context.principal.principal();
    take(&*context.state, principal, collection(&id)?, &game).await
}

pub(super) fn routes(collections: &Arc<dyn Collections>) -> Vec<Route> {
    let state = || Arc::clone(collections);
    vec![
        bind::<GetCollection>(state(), overview).expect("the route is valid"),
        bind::<PostCollection>(state(), create).expect("the route is valid"),
        bind::<GetCollectionDefault>(state(), library).expect("the route is valid"),
        bind::<PostCollectionDefaultEntry>(state(), add_to_library).expect("the route is valid"),
        bind::<DeleteCollectionDefaultEntry>(state(), take_from_library)
            .expect("the route is valid"),
        bind::<GetCollectionId>(state(), one).expect("the route is valid"),
        bind::<DeleteCollectionId>(state(), delete).expect("the route is valid"),
        bind::<PostCollectionIdEntry>(state(), add_to_one).expect("the route is valid"),
        bind::<DeleteCollectionIdEntry>(state(), take_from_one).expect("the route is valid"),
    ]
}
