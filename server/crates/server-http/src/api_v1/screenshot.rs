// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Screenshot metadata always belongs to the requesting account. The policy rejects service
//! tokens (they have no account); later handlers limit every list to the caller and return 404 for
//! a missing or foreign screenshot on reads/deletes, regardless of the private flag or admin
//! role. Delete also removes its backing object as a system operation; direct object-delete
//! permission is not required and is not granted by screenshot ownership.
//!
//! Validate ScreenshotParams for metadata ids and CatalogParams for game ids. The registry
//! buffers raw bytes, not multipart, bounded to 32 MiB after policy and cookie CSRF checks.
//! The later upload handler then verifies the game exists (400 otherwise) before storage.
//! No age restriction or library membership is checked by the inherited upload handler. Create a private screenshot for the caller, recording the
//! upload time, with an object carrying only this account's read permission. Never grant a
//! direct object write/delete permission. Both upload and delete answer 204 with no body.
//! Lists are bare arrays, without pagination. All answers are caller-specific and no-store.

use server_api_types::contracts::screenshot::{Screenshot, ScreenshotList};

use super::{UPLOAD_BODY_LIMIT, account_right, limits};
use crate::registry::typed::{
    BinaryBody, Id, JsonReply, NoContent, NoCookies, NoHeaders, Nothing, PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetScreenshots {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ScreenshotList>,
        method: Method::Get,
        path: "/api/v1/screenshots",
        policy: account_right("screenshots:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetScreenshotsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<Screenshot>,
        method: Method::Get,
        path: "/api/v1/screenshots/{id}",
        policy: account_right("screenshots:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteScreenshotsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/screenshots/{id}",
        policy: account_right("screenshots:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetScreenshotsGameId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ScreenshotList>,
        method: Method::Get,
        path: "/api/v1/screenshots/game/{id}",
        policy: account_right("screenshots:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostScreenshotsGameId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: BinaryBody,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/screenshots/game/{id}",
        policy: account_right("screenshots:new"),
        limits: limits(UPLOAD_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetScreenshots>().expect("the route is valid"),
        placeholder::<GetScreenshotsId>().expect("the route is valid"),
        placeholder::<DeleteScreenshotsId>().expect("the route is valid"),
        placeholder::<GetScreenshotsGameId>().expect("the route is valid"),
        placeholder::<PostScreenshotsGameId>().expect("the route is valid"),
    ]
}
