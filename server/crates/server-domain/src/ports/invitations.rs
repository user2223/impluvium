// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Links that an administrator hands out: an invitation, with which somebody
//! creates an account of their own, or a link for a new password.
//!
//! The code in a link is a secret like a password. It is shown once, in the
//! answer to whoever made the link, and only its hash is stored. The id of a
//! link is no secret: it only names the one to remove.

use core::fmt;
use std::net::IpAddr;

use super::accounts::{AccountField, Actor, NewAccount, SessionKey, TypedPassword};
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

/// What somebody can do with a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkPurpose {
    NewAccount(InvitationTerms),
    /// Choose a new password for this account.
    NewPassword {
        user: UserId,
        username: String,
    },
}

/// A link that nobody has used and that has not run out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenLink {
    pub id: InvitationId,
    pub purpose: LinkPurpose,
    pub created: UnixMicros,
    pub expires: UnixMicros,
}

pub trait InvitationStore: Send + Sync {
    /// Adds an invitation, if `by` is still the session of an administrator.
    fn invite<'a>(
        &'a self,
        terms: &'a InvitationTerms,
        code: &'a str,
        lifetime_secs: u32,
        by: SessionKey,
    ) -> BoxFuture<'a, Result<Invited, StoreError>>;

    /// Adds a link for a new password, if `by` is still the session of an
    /// administrator. It replaces the one that the account has.
    fn add_password_link<'a>(
        &'a self,
        user: UserId,
        code: &'a str,
        lifetime_secs: u32,
        by: SessionKey,
    ) -> BoxFuture<'a, Result<PasswordLink, StoreError>>;

    /// All open links, latest first.
    fn open_links(&self) -> BoxFuture<'_, Result<Vec<OpenLink>, StoreError>>;

    /// `None` when there is no such link.
    fn remove_link(
        &self,
        id: InvitationId,
    ) -> BoxFuture<'_, Result<Option<RemovedLink>, StoreError>>;

    /// The open link with this code. One for a disabled account does not count.
    fn link<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<Option<OpenLink>, StoreError>>;

    /// Creates the account and removes the invitation, both or neither. What
    /// the invitation decides comes from its record. `None` when the invitation
    /// is not open any more, [`StoreError::Duplicate`] when the name is taken.
    fn create_invited_account<'a>(
        &'a self,
        code: &'a str,
        account: &'a NewAccount,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>>;

    /// Sets the password and removes the link, both or neither. All sessions of
    /// the account end. `None` when the link does not count any more.
    fn set_password_with_link<'a>(
        &'a self,
        code: &'a str,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedLink {
    /// The account that would have got a new password.
    pub account: Option<UserId>,
}

/// What became of an invitation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invited {
    Added(OpenLink),
    UsernameTaken,
    /// The session that asked is not the one of an administrator any more.
    SessionEnded,
}

/// What became of a link for a new password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordLink {
    Added(OpenLink),
    NoAccount,
    /// Nobody could sign in with the new password.
    Disabled,
    /// The session that asked is not the one of an administrator any more.
    SessionEnded,
}

/// A link together with its address, which has the code.
#[derive(Clone, PartialEq, Eq)]
pub struct NewLink {
    pub link: OpenLink,
    pub address: String,
}

impl fmt::Debug for NewLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NewLink")
            .field("link", &self.link)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteError {
    /// Nobody could create an account with these fields.
    Invalid(Vec<AccountField>),
    UsernameTaken,
    /// The administrator who asked was signed out or disabled meanwhile.
    SessionEnded,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordLinkError {
    NoAccount,
    Disabled,
    /// Everybody changes their own password with the current one.
    OwnAccount,
    /// The administrator who asked was signed out or disabled meanwhile.
    SessionEnded,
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

/// The password that somebody wants to set with a link.
#[derive(Debug, Clone)]
pub struct NewPassword {
    pub code: TypedPassword,
    pub password: TypedPassword,
    pub address: IpAddr,
}

/// Why a link was not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The code is wrong, has run out or was used. The answer does not say
    /// which.
    InvalidCode,
    /// These fields do not follow the rules.
    Invalid(Vec<AccountField>),
    /// Only for a new account. The invitation stays open.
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
    ) -> BoxFuture<'_, Result<NewLink, InviteError>>;

    /// Makes a link with which somebody else can choose a new password. It
    /// lasts a day and replaces the one before. Until it is used, nothing
    /// changes for the account.
    fn make_password_link(
        &self,
        user: UserId,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewLink, PasswordLinkError>>;

    /// All open links, latest first.
    fn open_links(&self) -> BoxFuture<'_, Result<Vec<OpenLink>, StoreError>>;

    /// `false` when there is no such link.
    fn remove_link(&self, id: InvitationId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>>;

    /// What the open link with this code is for.
    fn purpose(
        &self,
        code: TypedPassword,
    ) -> BoxFuture<'_, Result<Option<LinkPurpose>, StoreError>>;

    /// Creates an account with an invitation.
    fn register(&self, registration: Registration) -> BoxFuture<'_, Result<(), LinkError>>;

    /// Sets a password with a link. All sessions of the account end.
    fn set_password(&self, new: NewPassword) -> BoxFuture<'_, Result<(), LinkError>>;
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
    ) -> BoxFuture<'_, Result<NewLink, InviteError>> {
        Box::pin(async { Err(InviteError::Unavailable) })
    }

    fn make_password_link(
        &self,
        _: UserId,
        _: Actor,
    ) -> BoxFuture<'_, Result<NewLink, PasswordLinkError>> {
        Box::pin(async { Err(PasswordLinkError::Unavailable) })
    }

    fn open_links(&self) -> BoxFuture<'_, Result<Vec<OpenLink>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn remove_link(&self, _: InvitationId, _: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn purpose(&self, _: TypedPassword) -> BoxFuture<'_, Result<Option<LinkPurpose>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn register(&self, _: Registration) -> BoxFuture<'_, Result<(), LinkError>> {
        Box::pin(async { Err(LinkError::Unavailable) })
    }

    fn set_password(&self, _: NewPassword) -> BoxFuture<'_, Result<(), LinkError>> {
        Box::pin(async { Err(LinkError::Unavailable) })
    }
}
