// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Confirmation of permanent deletion.

use core::fmt;
use core::time::Duration;
use std::time::SystemTime;

/// Validity period measured from issuance of the preview.
pub const PURGE_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);

/// The secret returned by a preview and presented on confirmation. The issuer
/// generates it from cryptographically secure randomness and persists only its hash.
pub struct PurgeToken(String);

impl PurgeToken {
    pub fn new(secret: String) -> Self {
        Self(secret)
    }

    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PurgeToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PurgeToken(<redacted>)")
    }
}

/// Target type and stable key. The variant also selects the scope of deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PurgeTarget {
    LibrarySource(String),
    Game(String),
    GameVersion(String),
    User(String),
}

/// Data bound to the hashed token. The consequences cover affected users,
/// save slots and revisions, playtime, screenshots, collections, and device
/// relationships whenever they apply to the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeTokenBinding {
    pub instance_id: String,
    pub actor_id: String,
    pub target: PurgeTarget,
    /// SHA-256 of the canonically ordered keys, relationships and revisions.
    /// Preview counts alone cannot determine this hash.
    pub consequences_sha256: [u8; 32],
    /// A confirmation is valid only before this instant.
    pub expires_at: SystemTime,
}

/// Each conflict aborts the transaction, including token consumption, and
/// requires a fresh preview. Automatic retry with the previous token is forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeConflict {
    ConsequencesChanged,
    LockFailed,
    SerializationFailure,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_the_confirmation_secret() {
        let token = PurgeToken::new("synthetic-secret".into());
        assert_eq!(format!("{token:?}"), "PurgeToken(<redacted>)");
        assert_eq!(token.secret(), "synthetic-secret");
    }
}
