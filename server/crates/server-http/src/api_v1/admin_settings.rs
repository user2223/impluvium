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

use super::{JSON_BODY_LIMIT, UPLOAD_BODY_LIMIT, admin_system, limits};
use crate::registry::typed::{
    JsonBody, JsonReply, MultipartBody, NoCookies, NoHeaders, Nothing, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    PatchAdminSettings {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminSettingsPatch>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ServerSettings>,
        method: Method::Patch,
        path: "/api/v1/admin/settings",
        policy: admin_system("settings:update", false),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminSettingsDummyData {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminSettingsDummyData>,
        method: Method::Get,
        path: "/api/v1/admin/settings/dummy-data",
        policy: Policy::protected(
                Requirement::authenticated()
                    .require_session(SessionKind::Account)
                    .require_rights(&[Right::new("settings:read").expect("the right is valid")])
                    .expect("the list of rights is not empty"),
            ),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminSettingsLogo {
        state: (),
        params: Nothing,
        query: Nothing,
        body: MultipartBody<AdminSettingsLogoForm>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminSettingsLogo>,
        method: Method::Post,
        path: "/api/v1/admin/settings/logo",
        policy: admin_system("settings:update", false),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<PatchAdminSettings>().expect("the route is valid"),
        placeholder::<GetAdminSettingsDummyData>().expect("the route is valid"),
        placeholder::<PostAdminSettingsLogo>().expect("the route is valid"),
    ]
}
