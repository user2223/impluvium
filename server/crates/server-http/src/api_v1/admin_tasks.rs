// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Task administration requires task:read or task:start, with no setup alternative. Later
//! overview handlers collect running ids as inherited, filter historical tasks by intersecting
//! their stored ACLs with ALL caller ACLs (or allow records with empty ACLs), sort by ended
//! descending and take 32. Do not return logs, timestamps, progress or unselected columns.
//! Stored task ACLs are prefixed, for example system:import:version:read. Compare the caller's
//! scoped rights in that prefixed form (system: for system rights, user: for account rights),
//! never the unprefixed policy names directly against stored ACLs.
//! Return stored action strings and bounded nullable JSON errors, redacted and no-store.
//! Scheduled and other groups use the registered task group vocabulary. Starting validates
//! that group, runs it asynchronously and returns { id }, not { taskId }; invalid groups are
//! 400 and failure to start is 500. Rights to start a task do not imply any other scoped right.

use server_api_types::contracts::admin_tasks::{AdminTaskStart, AdminTaskStarted, AdminTasks};

use super::{JSON_BODY_LIMIT, admin_system, limits, not_implemented};
use crate::registry::{BodyKind, Contract, Csrf, Method, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/admin/task",
            admin_system("task:read", false),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<AdminTasks>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/admin/task",
            admin_system("task:start", false),
            Contract::new(ResponseKind::Json, &[200], limits(JSON_BODY_LIMIT))
                .request_body(BodyKind::Json)
                .request_shape::<AdminTaskStart>()
                .response_shape::<AdminTaskStarted>()
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
