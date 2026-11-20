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

use super::{admin_system, limits, not_implemented, public};
use crate::registry::{Contract, Method, ParamType, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/admin",
            public("the administration probe answers false to callers without an administration credential"),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminAccess>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/home",
            admin_system("game:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminHome>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/search/game",
            Policy::protected(
                Requirement::authenticated()
                    .require_session(SessionKind::Administration)
                    .require_any_rights(&[
                        Right::new("game:read").expect("the right is valid"),
                        Right::new("depot:read").expect("the right is valid"),
                    ])
                    .expect("the list of rights is not empty"),
            ),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .query_shape::<AdminGameSearchQuery>()
                .query_param("q", ParamType::String)
                .query_param("type", ParamType::String)
                .response_shape::<AdminGameSearchResults>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/services",
            admin_system("maintenance:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminServices>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
