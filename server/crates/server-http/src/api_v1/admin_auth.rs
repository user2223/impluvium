// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/auth`: the sign-in methods, the invitations and the links for a new password.
//!
//! The caller needs the right `admin:manage` and an Administration credential: an administrator's
//! browser session or a service token. Personal tokens and devices are refused even with that
//! right.
//!
//! Making an invitation needs more: a browser session whose sign-in is recent. Whoever got hold
//! of an older cookie, or of a token, must not be able to make an account of their own with it.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::admin_auth::{
    AdminAuthInfo, Invitation, InvitationCreate, InvitationDelete, InvitationList, NewInvitation,
};
use server_api_types::contracts::auth::LinkKind;
use server_api_types::time::Timestamp;
use server_api_types::{ErrorCode, FieldError};
use server_domain::policy::{MfaLevel, Policy, Requirement, Right, SessionKind};
use server_domain::ports::UnixMicros;
use server_domain::ports::accounts::Actor;
use server_domain::ports::invitations::{
    InvitationTerms, Invitations, InviteError, LinkPurpose, OpenLink,
};
use server_domain::principal::{Principal, Role};
use server_domain::record_id::InvitationId;

use super::user::SUPERLEVEL_SECS;
use super::{JSON_BODY_LIMIT, invalid_fields, limits};
use crate::auth::ClientIp;
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, bind,
};
use crate::registry::{Csrf, Method, Route};

type State = Arc<dyn Invitations>;

const ADMIN_RIGHT: &str = "admin:manage";
const PATH: &str = "/api/v1/admin/auth";
const INVITATION_PATH: &str = "/api/v1/admin/auth/invitation";

pub(super) fn admin() -> Policy {
    let right = Right::new(ADMIN_RIGHT).expect("the right name is valid");
    Policy::protected(
        Requirement::authenticated()
            .require_session(SessionKind::Administration)
            .require_rights(&[right])
            .expect("the list of rights is not empty"),
    )
}

fn in_browser() -> Requirement {
    let right = Right::new(ADMIN_RIGHT).expect("the right name is valid");
    Requirement::authenticated()
        .require_session(SessionKind::Interactive)
        .require_mfa(MfaLevel::Completed)
        .require_rights(&[right])
        .expect("the list of rights is not empty")
}

/// An administrator in the browser.
pub(super) fn browser_admin() -> Policy {
    Policy::protected(in_browser())
}

/// An administrator in the browser who signed in a moment ago.
pub(super) fn recent_admin() -> Policy {
    Policy::protected(
        in_browser()
            .require_fresh_login_within(SUPERLEVEL_SECS)
            .expect("the freshness is not zero"),
    )
}

crate::endpoint! {
    GetAdminAuth {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminAuthInfo>,
        method: Method::Get,
        path: PATH,
        policy: admin(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminAuthInvitation {
        state: State,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<InvitationList>,
        method: Method::Get,
        path: INVITATION_PATH,
        policy: admin(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminAuthInvitation {
        state: State,
        params: Nothing,
        query: Nothing,
        body: JsonBody<InvitationCreate>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<NewInvitation>,
        method: Method::Post,
        path: INVITATION_PATH,
        policy: recent_admin(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminAuthInvitation {
        state: State,
        params: Nothing,
        query: Nothing,
        body: JsonBody<InvitationDelete>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Delete,
        path: INVITATION_PATH,
        policy: admin(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

async fn info(
    _: Context<GetAdminAuth>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<AdminAuthInfo>, HttpError> {
    Ok(JsonReply(AdminAuthInfo {
        simple: true,
        open_id: None,
    }))
}

pub(super) fn time(micros: UnixMicros) -> Timestamp {
    Timestamp::from_unix_millis(micros / 1000)
        .or_else(|| Timestamp::from_unix_millis(0))
        .expect("the epoch is in range")
}

fn listed(link: OpenLink) -> Invitation {
    let (kind, is_admin, username, email) = match link.purpose {
        LinkPurpose::NewAccount(terms) => (
            LinkKind::Invitation,
            terms.role == Role::Admin,
            terms.username,
            terms.email,
        ),
        LinkPurpose::NewPassword { username, .. } => {
            (LinkKind::Password, false, Some(username), None)
        }
    };
    Invitation {
        id: link.id.to_string(),
        kind,
        is_admin,
        username,
        email,
        created: time(link.created),
        expires: time(link.expires),
    }
}

pub(super) fn actor(principal: &Principal, client: ClientIp) -> Actor {
    Actor {
        session: match principal {
            Principal::Session(session) => session.account().zip(session.key()),
            _ => None,
        },
        address: client.address,
    }
}

async fn list(
    context: Context<GetAdminAuthInvitation>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<InvitationList>, HttpError> {
    let invitations = context.state.open_links().await;
    let invitations = invitations.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(InvitationList(
        invitations.into_iter().map(listed).collect(),
    )))
}

/// The time from now on, nothing if it has passed.
fn seconds_until(time: Timestamp) -> Option<u32> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let left = u128::try_from(time.unix_millis())
        .ok()?
        .checked_sub(now.as_millis())?;
    let left = u32::try_from(left / 1000).unwrap_or(u32::MAX);
    (left > 0).then_some(left)
}

async fn create(
    context: Context<PostAdminAuthInvitation>,
    (): (),
    (): (),
    body: InvitationCreate,
) -> Result<JsonReply<NewInvitation>, HttpError> {
    let terms = InvitationTerms {
        role: if body.is_admin.unwrap_or(false) {
            Role::Admin
        } else {
            Role::User
        },
        username: body.username,
        email: body.email,
    };
    let lifetime_secs = seconds_until(body.expires).ok_or_else(|| {
        HttpError::with_fields(
            ErrorCode::InvalidRequestBody,
            vec![FieldError::new("expires", "past")],
        )
    })?;
    let by = actor(context.principal.principal(), context.headers);
    match context.state.invite(terms, lifetime_secs, by).await {
        Ok(new) => Ok(JsonReply(NewInvitation {
            invitation: listed(new.link),
            link: new.address,
        })),
        Err(error) => Err(match error {
            InviteError::Invalid(fields) => invalid_fields(fields),
            InviteError::UsernameTaken => HttpError::new(ErrorCode::UsernameTaken),
            InviteError::SessionEnded => HttpError::new(ErrorCode::Unauthenticated),
            InviteError::Unavailable => HttpError::new(ErrorCode::NotReady),
        }),
    }
}

async fn delete(
    context: Context<DeleteAdminAuthInvitation>,
    (): (),
    (): (),
    body: InvitationDelete,
) -> Result<JsonReply<EmptyObject>, HttpError> {
    let not_found = || HttpError::new(ErrorCode::NotFound);
    let id = InvitationId::parse(&body.id).ok_or_else(not_found)?;
    let by = actor(context.principal.principal(), context.headers);
    let removed = context.state.remove_link(id, by).await;
    if removed.map_err(|_| HttpError::new(ErrorCode::NotReady))? {
        Ok(JsonReply(EmptyObject {}))
    } else {
        Err(not_found())
    }
}

pub(super) fn routes(invitations: &State) -> Vec<Route> {
    [
        bind::<GetAdminAuth>((), info),
        bind::<GetAdminAuthInvitation>(Arc::clone(invitations), list),
        bind::<PostAdminAuthInvitation>(Arc::clone(invitations), create),
        bind::<DeleteAdminAuthInvitation>(Arc::clone(invitations), delete),
    ]
    .into_iter()
    .map(|route| route.expect("the route is valid"))
    .collect()
}
