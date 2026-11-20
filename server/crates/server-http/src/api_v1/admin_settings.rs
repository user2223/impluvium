// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings writes require settings:update as an administration credential, without setup.
//! Contracts deliberately refuse explicit null sections; Nitro strips top-level nulls and
//! the UI never sends them. The nested nullable logo remains a supported clearing value.
//! Later PATCH handlers update only present sections, each requiring all nested fields;
//! logo null clears it, an empty id normalizes to null, and replacing it deletes the old
//! object. Await all writes before returning the full public settings projection. These
//! settings contain no service credentials. Logo upload is multipart (32 MiB including
//! framing), with arbitrary file field names; retain only the first nonempty filename,
//! ignore text/later files, require at least one file, grant anonymous:read and pull the
//! object transaction before returning its id. It does not update the configured logo.
//!
//! Dummy-data uses the user settings:read ACL, NOT a system ACL: require an account-bearing
//! session, personal token or device, never a service token. Return the first scalar game
//! or { game: null }, without inventing relations or applying administration age filtering.
//! Despite its name this is used by the store settings preview in the admin UI, not merely
//! a development fixture generator, and it has no environment guard today. Whether it must
//! remain available in production is an open point; the contract does not remove that caller.

use server_api_types::contracts::admin_settings::{
    AdminSettingsDummyData, AdminSettingsLogo, AdminSettingsLogoForm, AdminSettingsPatch,
};
use server_api_types::contracts::server::ServerSettings;
use server_domain::policy::{Policy, Requirement, Right, SessionKind};

use super::{JSON_BODY_LIMIT, UPLOAD_BODY_LIMIT, admin_system, limits, not_implemented};
use crate::registry::{BodyKind, Contract, Csrf, Method, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Patch,
            "/api/v1/admin/settings",
            admin_system("settings:update", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminSettingsPatch>()
                .response_shape::<ServerSettings>()
                .csrf(Csrf::Required),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/admin/settings/dummy-data",
            Policy::protected(
                Requirement::authenticated()
                    .require_session(SessionKind::Account)
                    .require_rights(&[Right::new("settings:read").expect("the right is valid")])
                    .expect("the list of rights is not empty"),
            ),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminSettingsDummyData>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/settings/logo",
            admin_system("settings:update", false),
            Contract::new(ResponseKind::Json, &[200], limits(UPLOAD_BODY_LIMIT))
                .request_body(BodyKind::Multipart)
                .request_shape::<AdminSettingsLogoForm>()
                .response_shape::<AdminSettingsLogo>()
                .csrf(Csrf::Required),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
