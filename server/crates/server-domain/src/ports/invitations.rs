// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invitations: links with which somebody creates an account of their own.
//!
//! The code in a link is a secret like a password. It is shown once, in the
//! answer to whoever made the link, and only its hash is stored. The id of an
//! invitation is no secret: it only names the one to remove.

use core::fmt;
use std::net::IpAddr;

use super::accounts::{AccountField, NewAccount, TypedPassword};
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::principal::Role;
use crate::record_id::{InvitationId, UserId};

/// What the administrator decides about the new account. The rest is up to the
/// person who uses the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvitationTerms {
    pub role: Role,
    pub username: Option<String>,
    pub email: Option<String>,
}

/// An invitation that nobody has used and that has not run out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenInvitation {
    pub id: InvitationId,
    pub terms: InvitationTerms,
    pub created: UnixMicros,
    pub expires: UnixMicros,
}

pub trait InvitationStore: Send + Sync {
    /// Adds an invitation. `None` when its user name is taken.
    fn invite<'a>(
        &'a self,
        terms: &'a InvitationTerms,
        code: &'a str,
        lifetime_secs: u32,
    ) -> BoxFuture<'a, Result<Option<OpenInvitation>, StoreError>>;

    /// All open invitations, latest first.
    fn open_invitations(&self) -> BoxFuture<'_, Result<Vec<OpenInvitation>, StoreError>>;

    /// `false` when there is no such invitation.
    fn remove_invitation(&self, id: InvitationId) -> BoxFuture<'_, Result<bool, StoreError>>;

    /// The open invitation with this code.
    fn invitation<'a>(
        &'a self,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<OpenInvitation>, StoreError>>;

    /// Creates the account and removes the invitation, both or neither. What
    /// the invitation decides comes from its record. `None` when the invitation
    /// is not open any more, [`StoreError::Duplicate`] when the name is taken.
    fn create_invited_account<'a>(
        &'a self,
        code: &'a str,
        account: &'a NewAccount,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>>;
}

/// Who does something in the administration. A token has no account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Actor {
    pub account: Option<UserId>,
    pub address: IpAddr,
}

/// An invitation together with its link.
#[derive(Clone, PartialEq, Eq)]
pub struct NewInvitation {
    pub invitation: OpenInvitation,
    pub link: String,
}

impl fmt::Debug for NewInvitation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NewInvitation")
            .field("invitation", &self.invitation)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteError {
    /// Nobody could create an account with these fields.
    Invalid(Vec<AccountField>),
    UsernameTaken,
    Unavailable,
}

/// The account that somebody wants to create with an invitation.
#[derive(Debug, Clone)]
pub struct Registration {
    pub code: TypedPassword,
    pub account: NewAccount,
    pub password: TypedPassword,
    pub address: IpAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationError {
    /// The code is wrong, has run out or was used. The answer does not say
    /// which.
    InvalidCode,
    /// These fields do not follow the rules.
    Invalid(Vec<AccountField>),
    /// The invitation stays open.
    UsernameTaken,
    TooManyAttempts {
        retry_after_secs: u32,
    },
    /// Perhaps only the answer got lost. Then the code is not valid any more.
    Unavailable,
}

pub trait Invitations: Send + Sync {
    /// Makes an invitation. It lasts a year at most.
    fn invite(
        &self,
        terms: InvitationTerms,
        lifetime_secs: u32,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewInvitation, InviteError>>;

    /// All open invitations, latest first.
    fn open_invitations(&self) -> BoxFuture<'_, Result<Vec<OpenInvitation>, StoreError>>;

    /// `false` when there is no such invitation.
    fn remove_invitation(
        &self,
        id: InvitationId,
        by: Actor,
    ) -> BoxFuture<'_, Result<bool, StoreError>>;

    /// What an open invitation decides.
    fn terms(
        &self,
        code: TypedPassword,
    ) -> BoxFuture<'_, Result<Option<InvitationTerms>, StoreError>>;

    /// Creates an account with an invitation.
    fn register(&self, registration: Registration) -> BoxFuture<'_, Result<(), RegistrationError>>;
}

/// A server without invitations, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoInvitations;

impl Invitations for NoInvitations {
    fn invite(
        &self,
        _: InvitationTerms,
        _: u32,
        _: Actor,
    ) -> BoxFuture<'_, Result<NewInvitation, InviteError>> {
        Box::pin(async { Err(InviteError::Unavailable) })
    }

    fn open_invitations(&self) -> BoxFuture<'_, Result<Vec<OpenInvitation>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn remove_invitation(
        &self,
        _: InvitationId,
        _: Actor,
    ) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn terms(
        &self,
        _: TypedPassword,
    ) -> BoxFuture<'_, Result<Option<InvitationTerms>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn register(&self, _: Registration) -> BoxFuture<'_, Result<(), RegistrationError>> {
        Box::pin(async { Err(RegistrationError::Unavailable) })
    }
}
