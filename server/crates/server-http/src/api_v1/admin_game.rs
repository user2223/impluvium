// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Game administration requires the named Nitro system right. Finished
//! admin browser sessions hold these rights; only system tokens with the scoped right pass.
//! Personal tokens, devices, store sessions and unfinished sign-ins are refused.
//!
//! `GET` and `PATCH /api/v1/admin/game/{id}` are the page on which an administrator edits a game.
//! A change names only what is different, takes effect as a whole or not at all, and tells which
//! field it could not take. Age restrictions do not apply here, and a removed game is not found.
//! Like the picture of an article, one of a game is uploaded first, and the change then names it.
//!
//! The routes for versions, age ratings and tags have no handler yet. Later handlers
//! scope every version operation to its game, refuse missing records and never select a fallback
//! record. Replacing age ratings validates the organization-specific vocabulary and returns the
//! full new array. Replacing tags returns 204. Version order must preserve base-before-delta for
//! each platform; return the ids actually reordered. Game/version deletion returns {}.
//!
//! All game administration answers are no-store because they carry library paths or commands.

use std::sync::Arc;

use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::admin_game::{
    AdminAgeRatings, AdminAgeRatingsPatch, AdminGame, AdminGameImage, AdminGamePatch,
    AdminGameTagsPatch, AdminVersionDelete, AdminVersionIds, AdminVersionList, AdminVersionOrder,
};
use server_api_types::contracts::object::{BinaryUpload, ObjectReference};
use server_api_types::time::Day;
use server_api_types::{ErrorCode, FieldError, Tri};
use server_domain::object::ObjectPurpose;
use server_domain::ports::UnixMicros;
use server_domain::ports::games::{EditError, EditedGame, GameField, Games};
use server_domain::ports::library::GamePatch;
use server_domain::record_id::{GameId, ObjectId};

use super::admin_auth::{actor, time};
use super::admin_settings::refused_picture;
use super::store::{day, reference};
use super::{JSON_BODY_LIMIT, LARGE_JSON_BODY_LIMIT, admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    BinaryBody, ClientAddress, Context, Id, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders,
    Nothing, PathInput, bind, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminGameId {
        state: Arc<dyn Games>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGame>,
        method: Method::Get,
        path: "/api/v1/admin/game/{id}",
        policy: admin_system("game:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminGameId {
        state: Arc<dyn Games>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminGamePatch>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<AdminGame>,
        method: Method::Patch,
        path: "/api/v1/admin/game/{id}",
        policy: admin_system("game:update"),
        limits: limits(LARGE_JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminGameId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Delete,
        path: "/api/v1/admin/game/{id}",
        policy: admin_system("game:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminGameIdAgeRatings {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminAgeRatingsPatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminAgeRatings>,
        method: Method::Patch,
        path: "/api/v1/admin/game/{id}/age-ratings",
        policy: admin_system("game:update"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminGameIdTags {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminGameTagsPatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Patch,
        path: "/api/v1/admin/game/{id}/tags",
        policy: admin_system("game:update"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminGameIdVersions {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminVersionList>,
        method: Method::Get,
        path: "/api/v1/admin/game/{id}/versions",
        policy: admin_system("game:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PatchAdminGameIdVersions {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminVersionOrder>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminVersionIds>,
        method: Method::Patch,
        path: "/api/v1/admin/game/{id}/versions",
        policy: admin_system("game:version:update"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminGameIdVersions {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminVersionDelete>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Delete,
        path: "/api/v1/admin/game/{id}/versions",
        policy: admin_system("game:version:delete"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminGameImage {
        state: Arc<dyn Games>,
        params: Nothing,
        query: Nothing,
        body: BinaryBody,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGameImage>,
        method: Method::Post,
        path: "/api/v1/admin/game/image",
        policy: admin_system("game:image:new"),
        limits: limits(ObjectPurpose::GameImage.max_bytes()),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminGameIdArchive {
        state: Arc<dyn Games>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/admin/game/{id}/archive",
        policy: admin_system("game:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

fn missing() -> HttpError {
    HttpError::new(ErrorCode::NotFound)
}

fn game_id(id: &str) -> Result<GameId, HttpError> {
    GameId::parse(id).ok_or_else(missing)
}

fn refused(field: &str, code: &str) -> HttpError {
    let field = FieldError::new(field, code);
    HttpError::with_fields(ErrorCode::InvalidRequestBody, vec![field])
}

const fn field_name(field: GameField) -> &'static str {
    match field {
        GameField::Name => "name",
        GameField::ShortDescription => "shortDescription",
        GameField::Description => "description",
        GameField::Cover => "cover",
        GameField::Banner => "banner",
        GameField::Images => "images",
    }
}

fn shown(game: EditedGame) -> AdminGame {
    AdminGame {
        id: game.listed.id.to_string(),
        name: game.listed.name,
        short_description: game.short_description,
        description: game.description,
        released: game.released_at.and_then(day),
        featured: game.featured,
        cover: game.cover.map(reference),
        banner: game.banner.map(reference),
        images: game.images.into_iter().map(reference).collect(),
        source_id: game.listed.source.to_string(),
        source_name: game.listed.source_name,
        folder: game.listed.folder,
        added: time(game.listed.added_at),
    }
}

/// The moment at which the day begins in UTC.
fn beginning(day: &str) -> Result<UnixMicros, HttpError> {
    let day: Day = day.parse().map_err(|_| refused("released", "invalid"))?;
    Ok(day.unix_millis() * 1000)
}

fn object(id: &ObjectReference, field: GameField) -> Result<ObjectId, HttpError> {
    ObjectId::parse(&id.0).ok_or_else(|| refused(field_name(field), "invalid"))
}

fn picture(
    change: Tri<ObjectReference>,
    field: GameField,
) -> Result<Option<Option<ObjectId>>, HttpError> {
    let change = change.into_option();
    change
        .map(|id| id.map(|id| object(&id, field)).transpose())
        .transpose()
}

async fn read(
    context: Context<GetAdminGameId>,
    id: String,
    (): (),
    (): (),
) -> Result<JsonReply<AdminGame>, HttpError> {
    let game = context.state.game(game_id(&id)?).await;
    let game = game.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    game.map(shown).map(JsonReply).ok_or_else(missing)
}

async fn edit(
    context: Context<PatchAdminGameId>,
    id: String,
    (): (),
    body: AdminGamePatch,
) -> Result<JsonReply<AdminGame>, HttpError> {
    let released_at = match body.released.into_option() {
        Some(Some(day)) => Some(Some(beginning(&day)?)),
        Some(None) => Some(None),
        None => None,
    };
    let patch = GamePatch {
        name: body.name,
        short_description: body.short_description,
        description: body.description,
        released_at,
        featured: body.featured,
        cover: picture(body.cover, GameField::Cover)?,
        banner: picture(body.banner, GameField::Banner)?,
        carousel: body
            .images
            .map(|images| {
                let ids = images.iter().map(|image| object(image, GameField::Images));
                ids.collect::<Result<_, _>>()
            })
            .transpose()?,
    };
    let by = actor(context.principal.principal(), context.headers);
    let edited = context.state.edit(game_id(&id)?, patch, by).await;
    edited
        .map(|game| JsonReply(shown(game)))
        .map_err(|error| match error {
            EditError::Invalid(field) => refused(field_name(field), "invalid"),
            EditError::OwnPicture(field) => refused(field_name(field), "own_picture"),
            EditError::NotFound => missing(),
            EditError::Unavailable => HttpError::new(ErrorCode::NotReady),
        })
}

async fn upload_picture(
    context: Context<PostAdminGameImage>,
    (): (),
    (): (),
    body: BinaryUpload,
) -> Result<JsonReply<AdminGameImage>, HttpError> {
    let picture = context.state.upload_picture(body.bytes).await;
    picture
        .map(|id| JsonReply(AdminGameImage { id: reference(id) }))
        .map_err(refused_picture)
}

/// Only hides the game. Its folder brings it back.
async fn remove(
    context: Context<PostAdminGameIdArchive>,
    id: String,
    (): (),
    (): (),
) -> Result<NoContent, HttpError> {
    let id = game_id(&id)?;
    let by = actor(context.principal.principal(), context.headers);
    match context.state.remove(id, by).await {
        Ok(true) => Ok(NoContent),
        Ok(false) => Err(missing()),
        Err(_) => Err(HttpError::new(ErrorCode::NotReady)),
    }
}

pub(super) fn routes(games: &Arc<dyn Games>) -> Vec<Route> {
    vec![
        bind::<GetAdminGameId>(Arc::clone(games), read).expect("the route is valid"),
        bind::<PatchAdminGameId>(Arc::clone(games), edit).expect("the route is valid"),
        placeholder::<DeleteAdminGameId>().expect("the route is valid"),
        bind::<PostAdminGameIdArchive>(Arc::clone(games), remove).expect("the route is valid"),
        placeholder::<PatchAdminGameIdAgeRatings>().expect("the route is valid"),
        placeholder::<PatchAdminGameIdTags>().expect("the route is valid"),
        placeholder::<GetAdminGameIdVersions>().expect("the route is valid"),
        placeholder::<PatchAdminGameIdVersions>().expect("the route is valid"),
        placeholder::<DeleteAdminGameIdVersions>().expect("the route is valid"),
        bind::<PostAdminGameImage>(Arc::clone(games), upload_picture).expect("the route is valid"),
    ]
}
