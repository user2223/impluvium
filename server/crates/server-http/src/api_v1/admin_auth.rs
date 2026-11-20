// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/auth`: the sign-in methods and the invitations.
//!
//! The caller needs the right `admin:manage` and an Administration credential: an administrator's
//! browser session or a service token. Personal tokens and devices are refused even with that
//! right. The first-run setup also calls the method overview and the creation of an invitation
//! with the setup token. How the setup credential reaches these routes is still open; until
//! that decision is made, the setup token is not accepted here.
//!
//! The list of invitations and the creation of one carry invitation ids and links, so both are
//! marked `no_store`.

use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::admin_auth::{
    AdminAuthInfo, Invitation, InvitationCreate, InvitationDelete, InvitationList,
};
use server_domain::policy::{Policy, Requirement, Right, SessionKind};

use super::{JSON_BODY_LIMIT, limits};
use crate::registry::typed::{JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, placeholder};
use crate::registry::{Csrf, Method, Route};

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

// How the first-run setup reaches the method overview and the invitation creation below is still
// open and is decided together with the setup credential; the policy here is today's rule.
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
        state: (),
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
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<InvitationCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<Invitation>,
        method: Method::Post,
        path: INVITATION_PATH,
        policy: admin(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminAuthInvitation {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<InvitationDelete>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Delete,
        path: INVITATION_PATH,
        policy: admin(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    let info = placeholder::<GetAdminAuth>().expect("the method overview route is valid");
    let list = placeholder::<GetAdminAuthInvitation>().expect("the invitation list route is valid");
    let create =
        placeholder::<PostAdminAuthInvitation>().expect("the invitation creation route is valid");
    let delete =
        placeholder::<DeleteAdminAuthInvitation>().expect("the invitation removal route is valid");
    vec![info, list, create, delete]
}
