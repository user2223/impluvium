// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET /api/v1`, `GET /api/v1/settings` and `POST /api/v1/setup`.

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::server::{
    GeneralSettings, ServerInfo, ServerSettings, SetupRequest, StoreSettings,
};
use server_domain::ports::accounts::{
    Accounts, NewAccount, SetupAttempt, SetupError, TypedPassword,
};
use server_domain::ports::instance::{Instance, InstanceSettings};

use super::{JSON_BODY_LIMIT, account_right, invalid_fields, limits, public};
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing,
    WithSession, bind,
};
use crate::registry::{Csrf, Method, Route};

const SETTINGS_RIGHT: &str = "settings:read";

/// The source revision, if the build was told.
const GIT_REF: &str = match option_env!("IMPLUVIUM_GIT_REF") {
    Some(revision) => revision,
    None => "unknown",
};

crate::endpoint! {
    GetServer {
        state: Arc<dyn Instance>,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ServerInfo>,
        method: Method::Get,
        path: "/api/v1",
        policy: public("the name and version of the server, for sign-in pages and clients that look for a server"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

async fn get_server(
    context: Context<GetServer>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<ServerInfo>, HttpError> {
    let server = context.state.settings().await;
    let server = server.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(ServerInfo {
        app_name: "impluvium".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        git_ref: format!("#{GIT_REF}"),
        external: context.state.external_address().to_owned(),
        server_name: server.name,
        m_logo_object_id: server.logo.map(|logo| logo.to_string()),
    }))
}

crate::endpoint! {
    GetSettings {
        state: Arc<dyn Instance>,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ServerSettings>,
        method: Method::Get,
        path: "/api/v1/settings",
        policy: account_right(SETTINGS_RIGHT),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

/// The settings as every signed-in caller sees them.
pub(super) fn shown(settings: InstanceSettings) -> ServerSettings {
    ServerSettings {
        general_settings: GeneralSettings {
            server_name: settings.name,
            m_logo_object_id: settings.logo.map(|logo| logo.to_string()),
        },
        store: StoreSettings {
            show_game_panel_text_decoration: settings.show_game_panel_text_decoration,
        },
    }
}

async fn get_settings(
    context: Context<GetSettings>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<ServerSettings>, HttpError> {
    let settings = context.state.settings().await;
    let settings = settings.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(shown(settings)))
}

crate::endpoint! {
    PostSetup {
        state: Arc<dyn Accounts>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<SetupRequest>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: WithSession<NoContent>,
        method: Method::Post,
        path: "/api/v1/setup",
        policy: public("creates the first administrator; the code from the log of the server is the proof"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

async fn set_up(
    context: Context<PostSetup>,
    (): (),
    (): (),
    body: SetupRequest,
) -> Result<WithSession<NoContent>, HttpError> {
    let attempt = SetupAttempt {
        code: TypedPassword(body.code),
        account: NewAccount {
            username: body.username,
            email: body.email,
            display_name: body.display_name,
        },
        password: TypedPassword(body.password),
        address: context.headers.address,
    };
    match context.state.set_up(attempt).await {
        Ok(session) => Ok(WithSession(NoContent, super::auth::session_cookie(session))),
        Err(error) => Err(match error {
            SetupError::Finished => HttpError::new(ErrorCode::SetupFinished),
            SetupError::WrongCode => HttpError::new(ErrorCode::InvalidSetupCode),
            SetupError::Invalid(fields) => invalid_fields(fields),
            SetupError::UsernameTaken => HttpError::new(ErrorCode::UsernameTaken),
            SetupError::Unavailable => HttpError::new(ErrorCode::NotReady),
        }),
    }
}

pub(super) fn routes(accounts: &Arc<dyn Accounts>, instance: &Arc<dyn Instance>) -> Vec<Route> {
    let info = bind::<GetServer>(Arc::clone(instance), get_server);
    // Needs the right `settings:read`: users, administrators and the store window of the desktop
    // client hold it; a token needs it explicitly.
    let settings = bind::<GetSettings>(Arc::clone(instance), get_settings);
    let setup = bind::<PostSetup>(Arc::clone(accounts), set_up);
    [info, settings, setup]
        .into_iter()
        .map(|route| route.expect("the route is valid"))
        .collect()
}
