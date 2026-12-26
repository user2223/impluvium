// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `PATCH /api/v1/admin/settings` and `POST /api/v1/admin/settings/logo`: the name and the logo of
//! the server.
//!
//! A picture is uploaded first and shown only once the settings name it. Its bytes decide what it
//! is; the content type of the request does not count.

use std::sync::Arc;

use server_api_types::contracts::admin_settings::{AdminSettingsLogo, AdminSettingsPatch};
use server_api_types::contracts::object::BinaryUpload;
use server_api_types::contracts::server::{GeneralSettings, ServerSettings};
use server_api_types::{ErrorCode, FieldError};
use server_domain::object::ObjectPurpose;
use server_domain::ports::instance::{Appearance, AppearanceError, Instance};
use server_domain::ports::objects::ObjectError;
use server_domain::record_id::ObjectId;

use super::admin_auth::actor;
use super::server::shown;
use super::{JSON_BODY_LIMIT, admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    BinaryBody, ClientAddress, Context, JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, bind,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    PatchAdminSettings {
        state: Arc<dyn Instance>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminSettingsPatch>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<ServerSettings>,
        method: Method::Patch,
        path: "/api/v1/admin/settings",
        policy: admin_system("settings:update"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

fn invalid(field: &str) -> HttpError {
    let field = FieldError::new(field, "invalid");
    HttpError::with_fields(ErrorCode::InvalidRequestBody, vec![field])
}

fn appearance(settings: GeneralSettings) -> Result<Appearance, HttpError> {
    let logo = settings
        .m_logo_object_id
        .map(|id| ObjectId::parse(&id).ok_or_else(|| invalid("mLogoObjectId")))
        .transpose()?;
    Ok(Appearance {
        name: settings.server_name,
        logo,
    })
}

async fn change(
    context: Context<PatchAdminSettings>,
    (): (),
    (): (),
    body: AdminSettingsPatch,
) -> Result<JsonReply<ServerSettings>, HttpError> {
    if let Some(settings) = body.general_settings {
        let by = actor(context.principal.principal(), context.headers);
        let changed = context.state.set_appearance(appearance(settings)?, by);
        changed.await.map_err(|error| match error {
            AppearanceError::InvalidName => invalid("serverName"),
            AppearanceError::UnknownLogo => invalid("mLogoObjectId"),
            AppearanceError::Unavailable => HttpError::new(ErrorCode::NotReady),
        })?;
    }
    let settings = context.state.settings().await;
    let settings = settings.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(shown(settings)))
}

crate::endpoint! {
    PostAdminSettingsLogo {
        state: Arc<dyn Instance>,
        params: Nothing,
        query: Nothing,
        body: BinaryBody,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminSettingsLogo>,
        method: Method::Post,
        path: "/api/v1/admin/settings/logo",
        policy: admin_system("settings:update"),
        limits: limits(ObjectPurpose::ServerLogo.max_bytes()),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

/// Why a picture was not kept.
pub(super) fn refused_picture(error: ObjectError) -> HttpError {
    HttpError::new(match error {
        ObjectError::Empty => ErrorCode::BadRequest,
        ObjectError::TooLarge => ErrorCode::PayloadTooLarge,
        ObjectError::UnsupportedFormat => ErrorCode::UnsupportedMediaType,
        ObjectError::Storage | ObjectError::Store(_) => ErrorCode::NotReady,
    })
}

async fn upload_logo(
    context: Context<PostAdminSettingsLogo>,
    (): (),
    (): (),
    body: BinaryUpload,
) -> Result<JsonReply<AdminSettingsLogo>, HttpError> {
    let logo = context.state.upload_logo(body.bytes).await;
    logo.map(|id| JsonReply(AdminSettingsLogo { id: id.to_string() }))
        .map_err(refused_picture)
}

pub(super) fn routes(instance: &Arc<dyn Instance>) -> Vec<Route> {
    vec![
        bind::<PatchAdminSettings>(Arc::clone(instance), change).expect("the route is valid"),
        bind::<PostAdminSettingsLogo>(Arc::clone(instance), upload_logo)
            .expect("the route is valid"),
    ]
}
