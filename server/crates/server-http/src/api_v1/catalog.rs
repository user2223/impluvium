// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET /api/v1/games/{id}`: what the page of a game shows.
//!
//! A game that this account may not see answers like one that does not exist. The folder of a
//! game and its source are nobody's business here. Companies and tags have no handler yet: they
//! come with the pages on which an administrator enters them.

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::catalog::{CompanyResponse, TagResponse};
use server_api_types::contracts::store::GameDetails;
use server_domain::ports::catalog::{CardDetails, Catalog};
use server_domain::record_id::GameId;

use super::admin_auth::time;
use super::store::{day, reference, viewer};
use super::{account_right, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    Context, Id, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, bind, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetGamesId {
        state: Arc<dyn Catalog>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<GameDetails>,
        method: Method::Get,
        path: "/api/v1/games/{id}",
        policy: account_right("store:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

fn details(game: CardDetails) -> GameDetails {
    GameDetails {
        id: game.card.id.to_string(),
        name: game.card.name,
        added: time(game.card.added_at),
        short_description: game.short_description,
        description: game.description,
        released: game.released_at.and_then(day),
        cover: game.card.cover.map(reference),
        banner: game.banner.map(reference),
        images: game.images.into_iter().map(reference).collect(),
    }
}

async fn game(
    context: Context<GetGamesId>,
    id: String,
    (): (),
    (): (),
) -> Result<JsonReply<GameDetails>, HttpError> {
    let viewer = viewer(context.principal.principal())?;
    let missing = || HttpError::new(ErrorCode::NotFound);
    let id = GameId::parse(&id).ok_or_else(missing)?;
    let found = context.state.details(viewer, id).await;
    let found = found.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    found.map(details).map(JsonReply).ok_or_else(missing)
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

pub(super) fn routes(catalog: &Arc<dyn Catalog>) -> Vec<Route> {
    vec![
        bind::<GetGamesId>(Arc::clone(catalog), game).expect("the route is valid"),
        placeholder::<GetCompaniesId>().expect("the route is valid"),
        placeholder::<GetTagsId>().expect("the route is valid"),
    ]
}
