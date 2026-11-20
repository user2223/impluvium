// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Account notification records. Action strings remain stored strings, not parsed links.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::time::Timestamp;

/// An opaque notification id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NotificationParams {
    /// Nonempty notification id.
    pub id: String,
}

impl NotificationParams {
    /// Refuses a missing id before storage access.
    pub fn is_valid(&self) -> bool {
        !self.id.is_empty()
    }
}

/// All scalar notification columns; content can contain private diagnostic information.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    /// Notification id.
    pub id: String,
    /// Deduplication nonce, always present and possibly null.
    #[serde(deserialize_with = "super::required_nullable")]
    pub nonce: Option<String>,
    /// Owning account id, including the system account for permitted by-id operations.
    pub user_id: String,
    /// Stored prefixed ACL strings.
    pub acls: Vec<String>,
    /// Creation time as a canonical UTC timestamp.
    pub created: Timestamp,
    /// Title.
    pub title: String,
    /// Description.
    pub description: String,
    /// Stored action strings.
    pub actions: Vec<String>,
    /// Whether read.
    pub read: bool,
}

redacted_debug!(Notification, shown: [id, user_id, acls, created, read], hidden: [nonce, title, description, actions]);

/// Bare notification array, ordered newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NotificationList(pub Vec<Notification>);
