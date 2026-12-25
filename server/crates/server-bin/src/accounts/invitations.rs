// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invitations: making a link and creating an account with it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{AccountField, TypedPassword};
use server_domain::ports::invitations::{
    Actor, InvitationTerms, Invitations, InviteError, NewInvitation, OpenInvitation, Registration,
    RegistrationError,
};
use server_domain::principal::Role;
use server_domain::record_id::InvitationId;

use super::{
    AccountService, DAY_SECS, Inner, invalid_fields, is_email, is_username, locked, to_the_end,
    whole_secs,
};
use crate::keys;
use crate::logging::Level;

const LONGEST_SECS: u32 = 365 * DAY_SECS;

/// The rules for new accounts, for what is decided already. Otherwise there
/// would be links that nobody can use.
fn invalid_terms(terms: &InvitationTerms) -> Vec<AccountField> {
    [
        (
            AccountField::Username,
            &terms.username,
            is_username as fn(&str) -> bool,
        ),
        (AccountField::Email, &terms.email, is_email),
    ]
    .into_iter()
    .filter(|(_, text, is_valid)| text.as_deref().is_some_and(|text| !is_valid(text)))
    .map(|(field, ..)| field)
    .collect()
}

impl Inner {
    fn link_failure(&self, what: &str, error: impl std::fmt::Display) {
        self.console.log(Level::Warn, &format!("{what}: {error}"));
    }

    async fn make_invitation(
        &self,
        terms: InvitationTerms,
        lifetime_secs: u32,
        by: Actor,
    ) -> Result<NewInvitation, InviteError> {
        let invalid = invalid_terms(&terms);
        if !invalid.is_empty() {
            return Err(InviteError::Invalid(invalid));
        }
        let failed = |error| {
            self.link_failure("an invitation could not be made", error);
            InviteError::Unavailable
        };
        let code = keys::random_token().map_err(|_| failed(StoreError::Failed))?;
        let lifetime_secs = lifetime_secs.min(LONGEST_SECS);
        let invitation = self
            .invitations
            .invite(&terms, &code, lifetime_secs)
            .await
            .map_err(failed)?
            .ok_or(InviteError::UsernameTaken)?;
        let message = match terms.role {
            Role::Admin => "invitation for an administrator made",
            Role::User => "invitation made",
        };
        self.console
            .account_event(Level::Info, message, Some(by.address), by.account);
        Ok(NewInvitation {
            invitation,
            // A browser does not send what comes after the `#`.
            link: format!("{}/auth/register#code={code}", self.external),
        })
    }

    async fn use_invitation(&self, registration: Registration) -> Result<(), RegistrationError> {
        let Registration {
            code,
            mut account,
            password,
            address,
        } = registration;
        let failed = |error| {
            self.link_failure("an account could not be created", error);
            RegistrationError::Unavailable
        };
        let invitation = match self.invitations.invitation(&code.0).await {
            Ok(Some(invitation)) => invitation,
            Ok(None) => return Err(RegistrationError::InvalidCode),
            Err(error) => return Err(failed(error)),
        };
        // What the invitation decides counts, whatever the browser sent.
        if let Some(username) = invitation.terms.username {
            account.username = username;
        }
        if let Some(email) = invitation.terms.email {
            account.email = email;
        }
        let invalid = invalid_fields(&account, &password);
        if !invalid.is_empty() {
            return Err(RegistrationError::Invalid(invalid));
        }

        let too_many = |wait| RegistrationError::TooManyAttempts {
            retry_after_secs: whole_secs(wait),
        };
        // Otherwise one guest could keep the password threads from all others.
        locked(&self.registrations)
            .take(invitation.id, Instant::now())
            .map_err(too_many)?;
        let hash = self.passwords.hash(password).await.map_err(|_| {
            locked(&self.registrations).give_back(invitation.id, Instant::now());
            too_many(Duration::from_secs(2))
        })?;
        let created = self
            .invitations
            .create_invited_account(&code.0, &account, &hash)
            .await;
        match created {
            Ok(Some(user)) => {
                self.console.account_event(
                    Level::Info,
                    "account created with an invitation",
                    Some(address),
                    Some(user),
                );
                Ok(())
            }
            Ok(None) => Err(RegistrationError::InvalidCode),
            Err(StoreError::Duplicate) => Err(RegistrationError::UsernameTaken),
            Err(error) => Err(failed(error)),
        }
    }
}

impl Invitations for AccountService {
    fn invite(
        &self,
        terms: InvitationTerms,
        lifetime_secs: u32,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewInvitation, InviteError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.make_invitation(terms, lifetime_secs, by).await };
        Box::pin(to_the_end(work, InviteError::Unavailable))
    }

    fn open_invitations(&self) -> BoxFuture<'_, Result<Vec<OpenInvitation>, StoreError>> {
        self.0.invitations.open_invitations()
    }

    fn remove_invitation(
        &self,
        id: InvitationId,
        by: Actor,
    ) -> BoxFuture<'_, Result<bool, StoreError>> {
        let inner = Arc::clone(&self.0);
        let work = async move {
            let removed = inner.invitations.remove_invitation(id).await?;
            if removed {
                inner.console.account_event(
                    Level::Info,
                    "invitation removed",
                    Some(by.address),
                    by.account,
                );
            }
            Ok(removed)
        };
        Box::pin(to_the_end(work, StoreError::OutcomeUnknown))
    }

    fn terms(
        &self,
        code: TypedPassword,
    ) -> BoxFuture<'_, Result<Option<InvitationTerms>, StoreError>> {
        Box::pin(async move {
            let invitation = self.0.invitations.invitation(&code.0).await?;
            Ok(invitation.map(|invitation| invitation.terms))
        })
    }

    fn register(&self, registration: Registration) -> BoxFuture<'_, Result<(), RegistrationError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.use_invitation(registration).await };
        Box::pin(to_the_end(work, RegistrationError::Unavailable))
    }
}
