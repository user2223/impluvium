// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Links that administrators hand out: making them, creating an account with an
//! invitation, and setting a new password.

use std::sync::Arc;
use std::time::{Duration, Instant};

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{AccountField, Actor, TypedPassword};
use server_domain::ports::invitations::{
    InvitationTerms, Invitations, InviteError, Invited, LinkError, LinkPurpose, NewLink,
    NewPassword, OpenLink, PasswordLink, PasswordLinkError, Registration,
};
use server_domain::principal::Role;
use server_domain::record_id::{InvitationId, UserId};

use super::{
    AccountService, DAY_SECS, Inner, invalid_fields, is_email, is_long_enough, is_username, locked,
    to_the_end, whole_secs,
};
use crate::keys;
use crate::logging::Level;

const LONGEST_SECS: u32 = 365 * DAY_SECS;
const PASSWORD_LINK_SECS: u32 = DAY_SECS;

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
    ) -> Result<NewLink, InviteError> {
        let (_, session) = by.session.ok_or(InviteError::SessionEnded)?;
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
            .invite(&terms, &code, lifetime_secs, session)
            .await
            .map_err(failed)?;
        let invitation = match invitation {
            Invited::Added(invitation) => invitation,
            Invited::UsernameTaken => return Err(InviteError::UsernameTaken),
            Invited::SessionEnded => return Err(InviteError::SessionEnded),
        };
        let message = match terms.role {
            Role::Admin => "invitation for an administrator made",
            Role::User => "invitation made",
        };
        self.console.admin_event(message, by, None);
        Ok(NewLink {
            link: invitation,
            address: self.link_address("register", &code),
        })
    }

    /// A browser does not send what comes after the `#`.
    fn link_address(&self, page: &str, code: &str) -> String {
        format!("{}/auth/{page}#code={code}", self.external)
    }

    async fn make_password_link(
        &self,
        user: UserId,
        by: Actor,
    ) -> Result<NewLink, PasswordLinkError> {
        let (_, session) = by.other_than(user).ok_or(PasswordLinkError::OwnAccount)?;
        let failed = |error| {
            self.link_failure("a link for a new password could not be made", error);
            PasswordLinkError::Unavailable
        };
        let code = keys::random_token().map_err(|_| failed(StoreError::Failed))?;
        let link = self
            .invitations
            .add_password_link(user, &code, PASSWORD_LINK_SECS, session)
            .await
            .map_err(failed)?;
        let link = match link {
            PasswordLink::Added(link) => link,
            PasswordLink::NoAccount => return Err(PasswordLinkError::NoAccount),
            PasswordLink::Disabled => return Err(PasswordLinkError::Disabled),
            PasswordLink::SessionEnded => return Err(PasswordLinkError::SessionEnded),
        };
        self.console
            .admin_event("link for a new password made", by, Some(user));
        Ok(NewLink {
            link,
            address: self.link_address("reset", &code),
        })
    }

    /// The open link with this code.
    async fn open_link(&self, code: &TypedPassword) -> Result<OpenLink, LinkError> {
        match self.invitations.link(&code.0).await {
            Ok(link) => link.ok_or(LinkError::InvalidCode),
            Err(error) => {
                self.link_failure("a link could not be checked", error);
                Err(LinkError::Unavailable)
            }
        }
    }

    /// Hashes the password for whoever has this link, but not too often.
    /// Otherwise one guest could keep the password threads from all others.
    async fn hash_for(
        &self,
        link: InvitationId,
        password: TypedPassword,
    ) -> Result<String, LinkError> {
        let too_many = |wait| LinkError::TooManyAttempts {
            retry_after_secs: whole_secs(wait),
        };
        locked(&self.registrations)
            .take(link, Instant::now())
            .map_err(too_many)?;
        self.passwords.hash(password).await.map_err(|_| {
            locked(&self.registrations).give_back(link, Instant::now());
            too_many(Duration::from_secs(2))
        })
    }

    async fn use_password_link(&self, new: NewPassword) -> Result<(), LinkError> {
        let link = self.open_link(&new.code).await?;
        if !matches!(link.purpose, LinkPurpose::NewPassword { .. }) {
            return Err(LinkError::InvalidCode);
        }
        if !is_long_enough(&new.password) {
            return Err(LinkError::Invalid(vec![AccountField::Password]));
        }
        let hash = self.hash_for(link.id, new.password).await?;
        let set = self
            .invitations
            .set_password_with_link(&new.code.0, &hash)
            .await;
        match set {
            Ok(Some(user)) => {
                self.console.account_event(
                    Level::Info,
                    "password set with a link, all sessions ended",
                    Some(new.address),
                    Some(user),
                );
                Ok(())
            }
            Ok(None) => Err(LinkError::InvalidCode),
            Err(error) => {
                self.link_failure("a password could not be set", error);
                Err(LinkError::Unavailable)
            }
        }
    }

    async fn use_invitation(&self, registration: Registration) -> Result<(), LinkError> {
        let Registration {
            code,
            mut account,
            password,
            address,
        } = registration;
        let link = self.open_link(&code).await?;
        let LinkPurpose::NewAccount(terms) = link.purpose else {
            return Err(LinkError::InvalidCode);
        };
        // What the invitation decides counts, whatever the browser sent.
        if let Some(username) = terms.username {
            account.username = username;
        }
        if let Some(email) = terms.email {
            account.email = email;
        }
        let invalid = invalid_fields(&account, &password);
        if !invalid.is_empty() {
            return Err(LinkError::Invalid(invalid));
        }
        let hash = self.hash_for(link.id, password).await?;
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
            Ok(None) => Err(LinkError::InvalidCode),
            Err(StoreError::Duplicate) => Err(LinkError::UsernameTaken),
            Err(error) => {
                self.link_failure("an account could not be created", error);
                Err(LinkError::Unavailable)
            }
        }
    }
}

impl Invitations for AccountService {
    fn invite(
        &self,
        terms: InvitationTerms,
        lifetime_secs: u32,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewLink, InviteError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.make_invitation(terms, lifetime_secs, by).await };
        Box::pin(to_the_end(work, InviteError::Unavailable))
    }

    fn make_password_link(
        &self,
        user: UserId,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewLink, PasswordLinkError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.make_password_link(user, by).await };
        Box::pin(to_the_end(work, PasswordLinkError::Unavailable))
    }

    fn open_links(&self) -> BoxFuture<'_, Result<Vec<OpenLink>, StoreError>> {
        self.0.invitations.open_links()
    }

    fn remove_link(&self, id: InvitationId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        let inner = Arc::clone(&self.0);
        let work = async move {
            let removed = inner.invitations.remove_link(id).await?;
            if let Some(link) = removed {
                inner.console.admin_event("link removed", by, link.account);
            }
            Ok(removed.is_some())
        };
        Box::pin(to_the_end(work, StoreError::OutcomeUnknown))
    }

    fn purpose(
        &self,
        code: TypedPassword,
    ) -> BoxFuture<'_, Result<Option<LinkPurpose>, StoreError>> {
        Box::pin(async move {
            let link = self.0.invitations.link(&code.0).await?;
            Ok(link.map(|link| link.purpose))
        })
    }

    fn register(&self, registration: Registration) -> BoxFuture<'_, Result<(), LinkError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.use_invitation(registration).await };
        Box::pin(to_the_end(work, LinkError::Unavailable))
    }

    fn set_password(&self, new: NewPassword) -> BoxFuture<'_, Result<(), LinkError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.use_password_link(new).await };
        Box::pin(to_the_end(work, LinkError::Unavailable))
    }
}
