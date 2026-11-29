// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Upgrade policies for the browser's live channels. A task subscription must
//! revalidate credentials per message and authorize access to the requested task.
//! Notification catch-up is oldest first for the caller's own ACL-matching records.

use server_api_types::contracts::notifications::Notification;
use server_api_types::contracts::sockets::{
    SocketUnauthenticated, SystemData, TaskClientText, TaskMessage, TaskServerText,
};
use server_domain::policy::{Policy, Requirement};

use super::account_right;
use crate::registry::{RegistryError, SocketFrames, SocketRoute};

fn build() -> Result<[SocketRoute; 3], RegistryError> {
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
        SocketRoute::placeholder(
            "/api/v1/task",
            Policy::protected(Requirement::authenticated()),
            SocketFrames::text::<TaskServerText>()?.with_json::<TaskMessage>()?,
            SocketFrames::text::<TaskClientText>()?,
        )?,
    ])
}

pub(crate) fn routes() -> [SocketRoute; 3] {
    build().expect("the upgrade contracts are valid")
}
