// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET /api/v1`, `GET /api/v1/settings` and `POST /api/v1/setup`.

use std::sync::Arc;

use server_api_types::contracts::server::{
    GeneralSettings, ServerInfo, ServerSettings, SetupRequest, StoreSettings,
};
use server_api_types::{ErrorCode, FieldError};
use server_domain::ports::accounts::{
    AccountField, Accounts, NewAccount, SetupAttempt, SetupError, TypedPassword,
};

use super::{JSON_BODY_LIMIT, account_right, limits, public};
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

type State = Arc<dyn Accounts>;

crate::endpoint! {
    GetServer {
        state: State,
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
    let server = context
        .state
        .instance_settings()
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?;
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
        state: State,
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

async fn get_settings(
    context: Context<GetSettings>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<ServerSettings>, HttpError> {
    let settings = context
        .state
        .instance_settings()
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(ServerSettings {
        general_settings: GeneralSettings {
            server_name: settings.name,
            m_logo_object_id: settings.logo.map(|logo| logo.to_string()),
        },
        store: StoreSettings {
            show_game_panel_text_decoration: settings.show_game_panel_text_decoration,
        },
    }))
}

crate::endpoint! {
    PostSetup {
        state: State,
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

fn field_error(field: AccountField) -> FieldError {
    let (name, code) = match field {
        AccountField::Username => ("username", "too_short"),
        AccountField::Email => ("email", "invalid"),
        AccountField::DisplayName => ("displayName", "invalid"),
        AccountField::Password => ("password", "too_short"),
    };
    FieldError::new(name, code)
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
            SetupError::Invalid(fields) => HttpError::with_fields(
                ErrorCode::InvalidRequestBody,
                fields.into_iter().map(field_error).collect(),
            ),
            SetupError::UsernameTaken => HttpError::new(ErrorCode::UsernameTaken),
            SetupError::Unavailable => HttpError::new(ErrorCode::NotReady),
        }),
    }
}

pub(super) fn routes(accounts: &State) -> Vec<Route> {
    let info = bind::<GetServer>(Arc::clone(accounts), get_server);
    // Needs the right `settings:read`: users, administrators and the store window of the desktop
    // client hold it; a token needs it explicitly.
    let settings = bind::<GetSettings>(Arc::clone(accounts), get_settings);
    let setup = bind::<PostSetup>(Arc::clone(accounts), set_up);
    [info, settings, setup]
        .into_iter()
        .map(|route| route.expect("the route is valid"))
        .collect()
}
