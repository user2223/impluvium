// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET /api/v1/store`: the games of the server, for everybody with an account, and
//! `GET /api/v1/store/featured`: those that administrators recommend.
//!
//! Both lists know who asks and leave out what this account may not see, also from the count.
//! Tags come with the page on which an administrator enters them, so their route has no handler
//! yet.

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::catalog::CatalogTags;
use server_api_types::contracts::object::ObjectReference;
use server_api_types::contracts::store::{
    FeaturedGames, GameCard, GameList, GameListQuery, GameOrder,
};
use server_api_types::time::Day;
use server_domain::ports::UnixMicros;
use server_domain::ports::catalog::{Card, CardOrder, CardQuery, Cards, Catalog, Viewer};
use server_domain::ports::library::ListWindow;
use server_domain::principal::Principal;
use server_domain::record_id::ObjectId;

use super::admin_auth::time;
use super::admin_library::number;
use super::{account_right, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    Context, JsonReply, NoCookies, NoHeaders, Nothing, QueryInput, bind, placeholder,
};
use crate::registry::{Csrf, Method, ParamType, Route};

/// The account that asks. Access without one, such as a token, is refused instead of reading
/// without the rules for its owner.
pub(super) fn viewer(principal: &Principal) -> Result<Viewer, HttpError> {
    Viewer::of(principal).ok_or_else(|| HttpError::new(ErrorCode::Unauthenticated))
}

pub(super) fn asked(query: GameListQuery) -> Result<CardQuery, HttpError> {
    let window = query.window();
    let (skip, take) = window.map_err(|_| HttpError::new(ErrorCode::InvalidQuery))?;
    Ok(CardQuery {
        name: query.query.filter(|text| !text.is_empty()),
        order: match query.sort {
            None | Some(GameOrder::Name) => CardOrder::Name,
            Some(GameOrder::Newest) => CardOrder::Newest,
            Some(GameOrder::Released) => CardOrder::Released,
        },
        window: ListWindow::new(skip, take),
    })
}

pub(super) fn card(card: Card) -> GameCard {
    GameCard {
        id: card.id.to_string(),
        name: card.name,
        added: time(card.added_at),
        cover: card.cover.map(reference),
    }
}

pub(super) fn reference(id: ObjectId) -> ObjectReference {
    ObjectReference(id.to_string())
}

/// The day in UTC, which is how the server keeps a day without a time.
pub(super) fn day(micros: UnixMicros) -> Option<Day> {
    Day::from_unix_millis(micros.div_euclid(1000))
}

pub(super) fn list(cards: Cards) -> GameList {
    GameList {
        results: cards.games.into_iter().map(card).collect(),
        count: number(cards.total),
    }
}

crate::endpoint! {
    GetStore {
        state: Arc<dyn Catalog>,
        params: Nothing,
        query: QueryInput<GameListQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<GameList>,
        method: Method::Get,
        path: "/api/v1/store",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("query", ParamType::String), scalar("sort", ParamType::String), scalar("skip", ParamType::String), scalar("limit", ParamType::String)],
    }
}

async fn games(
    context: Context<GetStore>,
    (): (),
    query: GameListQuery,
    (): (),
) -> Result<JsonReply<GameList>, HttpError> {
    let cards = context
        .state
        .cards(viewer(context.principal.principal())?, asked(query)?);
    let cards = cards.await;
    let cards = cards.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(list(cards)))
}

crate::endpoint! {
    GetStoreFeatured {
        state: Arc<dyn Catalog>,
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

async fn featured(
    context: Context<GetStoreFeatured>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<FeaturedGames>, HttpError> {
    let viewer = viewer(context.principal.principal())?;
    let games = context.state.featured(viewer).await;
    let games = games.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(FeaturedGames(
        games.into_iter().map(card).collect(),
    )))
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

pub(super) fn routes(catalog: &Arc<dyn Catalog>) -> Vec<Route> {
    vec![
        bind::<GetStore>(Arc::clone(catalog), games).expect("the route is valid"),
        bind::<GetStoreFeatured>(Arc::clone(catalog), featured).expect("the route is valid"),
        placeholder::<GetStoreTags>().expect("the route is valid"),
    ]
}
