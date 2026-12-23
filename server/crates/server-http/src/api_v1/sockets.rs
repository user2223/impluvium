// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Upgrade policies for the browser's live channels.
//! Notification catch-up is oldest first for the caller's own ACL-matching records.

use server_api_types::contracts::notifications::Notification;
use server_api_types::contracts::sockets::{SocketUnauthenticated, SystemData};

use super::account_right;
use crate::registry::{RegistryError, SocketFrames, SocketRoute};

fn build() -> Result<[SocketRoute; 2], RegistryError> {
    Ok([
        SocketRoute::placeholder(
            "/api/v1/admin/system-data/ws",
            account_right("system-data:listen"),
            SocketFrames::text::<SocketUnauthenticated>()?.with_json::<SystemData>()?,
            SocketFrames::default(),
        )?,
        SocketRoute::placeholder(
            "/api/v1/notifications/ws",
            account_right("notifications:listen"),
            SocketFrames::text::<SocketUnauthenticated>()?.with_json::<Notification>()?,
            SocketFrames::default(),
        )?,
    ])
}

pub(crate) fn routes() -> [SocketRoute; 2] {
    build().expect("the upgrade contracts are valid")
}
