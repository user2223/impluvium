// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What administrators do with the accounts of others: disable, enable and
//! delete them.

use server_domain::ports::StoreError;
use server_domain::ports::accounts::{AccountChange, Actor, ManageError, SessionKey};
use server_domain::ports::purge::{PurgeOutcome, PurgePreview, PurgeTarget, PurgeToken};
use server_domain::record_id::UserId;

use super::Inner;

/// The account and the session that act on the account of somebody else.
fn other(by: Actor, user: UserId) -> Result<(UserId, SessionKey), ManageError> {
    by.other_than(user).ok_or(ManageError::OwnAccount)
}

fn done(change: AccountChange) -> Result<(), ManageError> {
    match change {
        AccountChange::Done => Ok(()),
        AccountChange::NoAccount => Err(ManageError::NoAccount),
        AccountChange::SessionEnded => Err(ManageError::SessionEnded),
    }
}

impl Inner {
    fn manage_failure(
        &self,
        what: &str,
        user: UserId,
        by: Actor,
        error: StoreError,
    ) -> ManageError {
        let message = if error == StoreError::OutcomeUnknown {
            format!("it is unknown whether an account was {what}")
        } else {
            format!("an account could not be {what}: {error}")
        };
        self.console.admin_failure(&message, by, user);
        ManageError::Unavailable
    }

    pub(super) async fn disable(&self, user: UserId, by: Actor) -> Result<(), ManageError> {
        let (_, session) = other(by, user)?;
        let changed = self.store.disable_account(user, session).await;
        let failed = |error| self.manage_failure("disabled", user, by, error);
        done(changed.map_err(failed)?)?;
        self.console
            .admin_event("account disabled, all sessions ended", by, Some(user));
        Ok(())
    }

    pub(super) async fn enable(&self, user: UserId, by: Actor) -> Result<(), ManageError> {
        let (_, session) = other(by, user)?;
        let changed = self.store.enable_account(user, session).await;
        let failed = |error| self.manage_failure("enabled", user, by, error);
        done(changed.map_err(failed)?)?;
        self.console.admin_event("account enabled", by, Some(user));
        Ok(())
    }

    pub(super) async fn preview_deletion(
        &self,
        user: UserId,
        by: Actor,
    ) -> Result<PurgePreview, ManageError> {
        let (actor, _) = other(by, user)?;
        let target = PurgeTarget::User(user);
        let preview = self.purges.preview_purge(actor, target).await;
        preview.map_err(|error| self.manage_failure("prepared for deletion", user, by, error))
    }

    pub(super) async fn delete(
        &self,
        user: UserId,
        confirmation: PurgeToken,
        by: Actor,
    ) -> Result<(), ManageError> {
        let (actor, session) = other(by, user)?;
        let target = PurgeTarget::User(user);
        let outcome = self
            .purges
            .purge(actor, Some(session), target, &confirmation)
            .await;
        match outcome {
            Ok(PurgeOutcome::Purged) => {
                self.console
                    .admin_event("account deleted for good", by, Some(user));
                Ok(())
            }
            Ok(PurgeOutcome::InvalidToken) => Err(ManageError::InvalidToken),
            Ok(PurgeOutcome::Changed) => Err(ManageError::Changed),
            Ok(PurgeOutcome::SessionEnded) => Err(ManageError::SessionEnded),
            Err(error) => Err(self.manage_failure("deleted", user, by, error)),
        }
    }
}
