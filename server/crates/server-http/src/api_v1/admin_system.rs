// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The admin probe is public because unauthorized callers receive 200 false. Its later
//! handler returns true only for a finished admin browser session or any valid system token,
//! including setup and tokens without scoped rights. It returns false for personal tokens,
//! devices, store sessions, pending sessions and anonymous callers. Do not enforce a scoped
//! right or change its negative answer to an error; the setup page uses this probe.
//!
//! Home requires game:read and exposes complete working sources, including credential-like
//! options: as inherited, those options reach game:read holders. Redact them and use no-store.
//! Refresh missing user statistics before answering.
//! Local search accepts EITHER game:read OR depot:read, not both; use parameterized similarity
//! search, threshold >0.2, descending similarity, optional GameType, and map scalar columns
//! to id/name/icon/description/year. Services require maintenance:read and return only the
//! registered name/healthy pairs, never service configuration, credentials or process data.
//! No scoped route here accepts setup. No administration route applies age restrictions.

use server_api_types::contracts::admin_system::{
    AdminAccess, AdminGameSearchQuery, AdminGameSearchResults, AdminHome, AdminServices,
};
use server_domain::policy::{Policy, Requirement, Right, SessionKind};

use super::{admin_system, limits, public};
use crate::registry::typed::{JsonReply, NoCookies, NoHeaders, Nothing, QueryInput, placeholder};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetAdmin {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminAccess>,
        method: Method::Get,
        path: "/api/v1/admin",
        policy: public("the administration probe answers false to callers without an administration credential"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminHome {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminHome>,
        method: Method::Get,
        path: "/api/v1/admin/home",
        policy: admin_system("game:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminSearchGame {
        state: (),
        params: Nothing,
        query: QueryInput<AdminGameSearchQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminGameSearchResults>,
        method: Method::Get,
        path: "/api/v1/admin/search/game",
        policy: Policy::protected(
                Requirement::authenticated()
                    .require_session(SessionKind::Administration)
                    .require_any_rights(&[
                        Right::new("game:read").expect("the right is valid"),
                        Right::new("depot:read").expect("the right is valid"),
                    ])
                    .expect("the list of rights is not empty"),
            ),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("q", ParamType::String), scalar("type", ParamType::String)],
    }
}

crate::endpoint! {
    GetAdminServices {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminServices>,
        method: Method::Get,
        path: "/api/v1/admin/services",
        policy: admin_system("maintenance:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetAdmin>().expect("the route is valid"),
        placeholder::<GetAdminHome>().expect("the route is valid"),
        placeholder::<GetAdminSearchGame>().expect("the route is valid"),
        placeholder::<GetAdminServices>().expect("the route is valid"),
    ]
}
