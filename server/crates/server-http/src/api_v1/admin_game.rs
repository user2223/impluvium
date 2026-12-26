// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Game administration requires the named Nitro system right. Finished
//! admin browser sessions hold these rights; only system tokens with the scoped right pass.
//! Personal tokens, devices, store sessions and unfinished sign-ins are refused.
//!
//! Later handlers validate AdminGameParams, scope every version operation to that game,
//! refuse missing records and never select a fallback record. Detail requires a library id,
//! omits dropletManifest and unloaded relations, orders versions by versionIndex ascending,
//! preserves nullable size failures, and omits unavailable unimportedVersions. Admin routes
//! do not apply age restrictions. Convert dates to Timestamp and all byte counts to DecU64.
//! Scalar patches whitelist the DTO fields, ignore a body id, reject null for nonnullable
//! columns and Prisma operation objects; do not forward arbitrary input to Prisma.
//! Refusing explicit nulls is deliberate: Nitro strips top-level nulls and the UI never sends them.
//! The scalar PATCH accepts up to 1 MiB of JSON for the complete Markdown mDescription;
//! other JSON requests keep the 64 KiB default.
//! Replacing age ratings validates the organization-specific vocabulary and returns the full
//! new array. Replacing tags returns 204. Version order must preserve base-before-delta for
//! each platform; return the ids actually reordered. Game/version deletion returns {}.
//!
//! Multipart bodies are buffered after CSRF and policy, bounded to 32 MiB including framing.
//! The 32 MiB cap covers the whole request, not each file. The current image UI sends all
//! selected files in one form; the later handler/UI must upload per file or show this total
//! limit. The registry checks only the content type/boundary and total length; a later parser
//! must inspect file parts in order.
//! Image upload accepts arbitrary file field names and required text id, rejects no files or
//! an unknown game, pushes all ids into mImageLibraryObjectIds and commits the staged objects.
//! Metadata accepts optional name/description text and the first optional file (UI: icon).
//! Missing text leaves fields unchanged; empty text is a value. Stage/pull/dump consistently.
//! Image deletion requires membership in the game's image library, deletes as system, and
//! updates cover/banner to the first remaining image where needed; never invent an object id.
//! The inherited image writes can return undefined after an update race: json-or-empty means
//! a selected JSON projection on 200 or no body on 204. Empty remaining image lists need a
//! storage decision for the nonnullable cover/banner columns; do not emit undefined fields.
//! All game administration answers are no-store because they carry library paths or commands.

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::admin_game::{
    AdminAgeRatings, AdminAgeRatingsPatch, AdminGameImageDelete, AdminGameImageForm,
    AdminGameImages, AdminGameMetadataForm, AdminGamePatch, AdminGameResponse, AdminGameTagsPatch,
    AdminVersionDelete, AdminVersionIds, AdminVersionList, AdminVersionOrder,
};
use server_api_types::contracts::catalog::CatalogGame;
use server_domain::ports::games::Games;
use server_domain::record_id::GameId;

use super::admin_auth::actor;
use super::{JSON_BODY_LIMIT, LARGE_JSON_BODY_LIMIT, UPLOAD_BODY_LIMIT, admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, Id, JsonBody, JsonOrEmpty, JsonReply, MultipartBody, NoContent,
    NoCookies, NoHeaders, Nothing, PathInput, bind, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminGameId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGameResponse>,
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
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<AdminGamePatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CatalogGame>,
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
    PostAdminGameIdMetadata {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: MultipartBody<AdminGameMetadataForm>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CatalogGame>,
        method: Method::Post,
        path: "/api/v1/admin/game/{id}/metadata",
        policy: admin_system("game:update"),
        limits: limits(UPLOAD_BODY_LIMIT),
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
        state: (),
        params: Nothing,
        query: Nothing,
        body: MultipartBody<AdminGameImageForm>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonOrEmpty<CatalogGame>,
        method: Method::Post,
        path: "/api/v1/admin/game/image",
        policy: admin_system("game:image:new"),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminGameImage {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminGameImageDelete>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonOrEmpty<AdminGameImages>,
        method: Method::Delete,
        path: "/api/v1/admin/game/image",
        policy: admin_system("game:image:delete"),
        limits: limits(JSON_BODY_LIMIT),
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

/// Only hides the game. Its folder brings it back.
async fn remove(
    context: Context<PostAdminGameIdArchive>,
    id: String,
    (): (),
    (): (),
) -> Result<NoContent, HttpError> {
    let id = GameId::parse(&id).ok_or_else(|| HttpError::new(ErrorCode::NotFound))?;
    let by = actor(context.principal.principal(), context.headers);
    match context.state.remove(id, by).await {
        Ok(true) => Ok(NoContent),
        Ok(false) => Err(HttpError::new(ErrorCode::NotFound)),
        Err(_) => Err(HttpError::new(ErrorCode::NotReady)),
    }
}

pub(super) fn routes(games: &Arc<dyn Games>) -> Vec<Route> {
    vec![
        placeholder::<GetAdminGameId>().expect("the route is valid"),
        placeholder::<PatchAdminGameId>().expect("the route is valid"),
        placeholder::<DeleteAdminGameId>().expect("the route is valid"),
        bind::<PostAdminGameIdArchive>(Arc::clone(games), remove).expect("the route is valid"),
        placeholder::<PatchAdminGameIdAgeRatings>().expect("the route is valid"),
        placeholder::<PostAdminGameIdMetadata>().expect("the route is valid"),
        placeholder::<PatchAdminGameIdTags>().expect("the route is valid"),
        placeholder::<GetAdminGameIdVersions>().expect("the route is valid"),
        placeholder::<PatchAdminGameIdVersions>().expect("the route is valid"),
        placeholder::<DeleteAdminGameIdVersions>().expect("the route is valid"),
        placeholder::<PostAdminGameImage>().expect("the route is valid"),
        placeholder::<DeleteAdminGameImage>().expect("the route is valid"),
    ]
}
