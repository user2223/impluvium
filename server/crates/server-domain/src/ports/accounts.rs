// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Accounts, their passwords and their sessions.
//!
//! [`AccountStore`] is what the database keeps. [`Accounts`] is what the web
//! interface can do: it adds the rules around the records, such as the limits
//! on guessing a password.

use core::fmt;
use std::net::IpAddr;

use super::StoreError;
use crate::credential::BoxFuture;
use crate::principal::Role;
use crate::record_id::{ObjectId, UserId};

/// Names a session without opening it: the SHA-256 of its cookie value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SessionKey([u8; 32]);

impl SessionKey {
    pub const fn new(hash: [u8; 32]) -> Self {
        Self(hash)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for SessionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionKey(<hidden>)")
    }
}

/// A session that is valid right now, with the current role of its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredSession {
    pub key: SessionKey,
    pub user: UserId,
    pub role: Role,
    /// The time since the person signed in.
    pub login_age_secs: u32,
}

/// The stored password of an account.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordRecord {
    pub user: UserId,
    /// A PHC string.
    pub hash: String,
    /// Changes with every new password.
    pub revision: u64,
}

impl fmt::Debug for PasswordRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PasswordRecord")
            .field("user", &self.user)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// The answer to a user name, also to one that nobody has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordLookup {
    /// The form in which user names are compared.
    pub normalized_name: String,
    pub record: Option<PasswordRecord>,
}

/// A session to be stored. Only the hash of the token is kept.
#[derive(Clone, Copy)]
pub struct NewSession<'a> {
    pub token: &'a str,
    pub lifetime_secs: u32,
    /// The session this browser had before. It ends when the new one begins.
    pub replaces: Option<SessionKey>,
}

/// What became of a session for a password that was correct a moment ago.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStart {
    Started,
    /// The account got another password in the meantime.
    PasswordChanged,
    Disabled,
    /// The account has a second factor, so the password is not enough.
    SecondFactor,
}

/// Name and address of an account that is about to be created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    pub username: String,
    pub email: String,
    pub display_name: String,
}

/// What an account shows about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountProfile {
    pub id: UserId,
    pub username: String,
    pub email: String,
    pub display_name: String,
    pub role: Role,
    pub avatar: Option<ObjectId>,
}

/// The settings that are not only for administrators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceSettings {
    pub name: String,
    pub logo: Option<ObjectId>,
    pub show_game_panel_text_decoration: bool,
}

pub trait AccountStore: Send + Sync {
    /// Whether there is an administrator, a disabled one included.
    fn has_administrator(&self) -> BoxFuture<'_, Result<bool, StoreError>>;

    /// Creates the first administrator and its session, unless there is an
    /// administrator already.
    fn create_first_administrator<'a>(
        &'a self,
        account: &'a NewAccount,
        password_hash: &'a str,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>>;

    fn password<'a>(
        &'a self,
        username: &'a str,
    ) -> BoxFuture<'a, Result<PasswordLookup, StoreError>>;

    /// Starts a session if the password that was checked still counts. The
    /// decision and the session are one transaction that locks the account.
    fn start_session<'a>(
        &'a self,
        password: &'a PasswordRecord,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<SessionStart, StoreError>>;

    /// The session of a token, unless it has ended, its account is disabled or
    /// its access was revoked.
    fn session<'a>(
        &'a self,
        token: &'a str,
    ) -> BoxFuture<'a, Result<Option<StoredSession>, StoreError>>;

    fn end_session(&self, key: SessionKey) -> BoxFuture<'_, Result<(), StoreError>>;

    fn profile(&self, id: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>>;

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>>;
}

/// Removes sessions that open nothing any more.
pub trait SessionCleanup: Send + Sync {
    /// Gives the number of sessions that are gone.
    fn remove_ended_sessions(&self) -> BoxFuture<'_, Result<u64, StoreError>>;
}

/// A password as somebody typed it.
#[derive(Clone, PartialEq, Eq)]
pub struct TypedPassword(pub String);

impl fmt::Debug for TypedPassword {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TypedPassword(<hidden>)")
    }
}

/// An attempt to sign in with a name and a password.
#[derive(Debug, Clone)]
pub struct SignInAttempt {
    pub username: String,
    pub password: TypedPassword,
    /// Keep the session for a long time.
    pub remember: bool,
    pub address: IpAddr,
    /// The address belongs to a proxy, which does not say who is behind it.
    pub is_proxy: bool,
    /// The session that the browser has so far.
    pub previous: Option<SessionKey>,
}

/// The first administrator, as entered on the setup page.
#[derive(Debug, Clone)]
pub struct SetupAttempt {
    /// The code from the log of the server.
    pub code: TypedPassword,
    pub account: NewAccount,
    pub password: TypedPassword,
    pub address: IpAddr,
}

/// A session that has just begun. The token goes into the cookie and nowhere
/// else.
#[derive(Clone, PartialEq, Eq)]
pub struct StartedSession {
    pub user: UserId,
    pub token: String,
    pub lifetime_secs: u32,
}

impl fmt::Debug for StartedSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StartedSession")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInError {
    /// The name or the password is wrong. The answer does not say which.
    WrongPassword,
    /// The password is right, but the account is disabled.
    Disabled,
    /// The password is right, but the account has a second factor.
    SecondFactor,
    TooManyAttempts {
        retry_after_secs: u32,
    },
    /// The attempt could not be judged. It does not count.
    Unavailable,
}

/// A field of the setup page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountField {
    Username,
    Email,
    DisplayName,
    Password,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupError {
    /// There is an administrator already.
    Finished,
    WrongCode,
    /// These fields do not follow the rules.
    Invalid(Vec<AccountField>),
    UsernameTaken,
    Unavailable,
}

pub trait Accounts: Send + Sync {
    /// The address under which browsers must open the server.
    fn external_address(&self) -> &str;

    /// Whether the first administrator is still missing.
    fn setup_required(&self) -> bool;

    fn set_up(&self, attempt: SetupAttempt) -> BoxFuture<'_, Result<StartedSession, SetupError>>;

    fn sign_in(&self, attempt: SignInAttempt)
    -> BoxFuture<'_, Result<StartedSession, SignInError>>;

    /// Ends a session. Ending it twice is fine.
    fn sign_out(&self, session: SessionKey) -> BoxFuture<'_, Result<(), StoreError>>;

    fn profile(&self, id: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>>;

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>>;
}

/// A server without accounts, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAccounts;

impl Accounts for NoAccounts {
    fn external_address(&self) -> &str {
        ""
    }

    fn setup_required(&self) -> bool {
        false
    }

    fn set_up(&self, _: SetupAttempt) -> BoxFuture<'_, Result<StartedSession, SetupError>> {
        Box::pin(async { Err(SetupError::Unavailable) })
    }

    fn sign_in(&self, _: SignInAttempt) -> BoxFuture<'_, Result<StartedSession, SignInError>> {
        Box::pin(async { Err(SignInError::Unavailable) })
    }

    fn sign_out(&self, _: SessionKey) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn profile(&self, _: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}
