// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Group administration inherits user:read for reads and user:delete for every mutation,
//! including creation and updates. No setup alternative. Later handlers validate nonempty
//! path ids, name length 2..=50, uniqueness, and existence (404). PATCH requires name;
//! omitted description resets it to empty. Lists sort by name and load only relation counts;
//! detail loads selected members and banned ratings. Membership replacement sets the complete
//! set, then reads scalars/members again: if the group disappears, answer 204, otherwise 200
//! JSON. Do not invent a ratings relation or a null JSON branch. Rating replacement validates
//! organization-specific vocabulary and runs delete/create in one transaction, returning the
//! bare stored array. Delete answers { success: true }, not 204. Keep member data no-store.
//! Complete membership lists accept up to 1 MiB of JSON. Contracts deliberately refuse explicit
//! nulls; Nitro strips top-level nulls and the UI never sends them.

use server_api_types::contracts::admin_groups::{
    AdminBannedRatings, AdminGroup, AdminGroupDetail, AdminGroupMembers, AdminGroupMembersPatch,
    AdminGroupRatingsPatch, AdminGroupWrite, AdminGroups,
};
use server_api_types::contracts::admin_users::UserDeleted;

use super::{JSON_BODY_LIMIT, LARGE_JSON_BODY_LIMIT, admin_system, limits, not_implemented};
use crate::registry::{BodyKind, Contract, Csrf, Method, ParamType, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/admin/groups",
            admin_system("user:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminGroups>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/groups",
            admin_system("user:delete", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminGroupWrite>()
                .response_shape::<AdminGroup>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/groups/{id}",
            admin_system("user:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .path_param("id", ParamType::String)
                .response_shape::<AdminGroupDetail>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Patch,
            "/api/v1/admin/groups/{id}",
            admin_system("user:delete", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .path_param("id", ParamType::String)
                .request_body(BodyKind::Json)
                .request_shape::<AdminGroupWrite>()
                .response_shape::<AdminGroup>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Delete,
            "/api/v1/admin/groups/{id}",
            admin_system("user:delete", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .path_param("id", ParamType::String)
                .response_shape::<UserDeleted>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Patch,
            "/api/v1/admin/groups/{id}/members",
            admin_system("user:delete", false),
            Contract::new(
                ResponseKind::JsonOrEmpty,
                &[200, 204],
                limits(LARGE_JSON_BODY_LIMIT),
            )
            .path_param("id", ParamType::String)
            .request_body(BodyKind::Json)
            .request_shape::<AdminGroupMembersPatch>()
            .response_shape::<AdminGroupMembers>()
            .csrf(Csrf::Required)
            .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Patch,
            "/api/v1/admin/groups/{id}/ratings",
            admin_system("user:delete", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .path_param("id", ParamType::String)
                .request_body(BodyKind::Json)
                .request_shape::<AdminGroupRatingsPatch>()
                .response_shape::<AdminBannedRatings>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
