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
use super::purge::{PurgePreview, PurgeToken};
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

/// An account that got a password without its old one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordReset {
    pub username: String,
    /// The account is disabled and stays so.
    pub disabled: bool,
    pub second_factor: bool,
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

/// An account in the list of the administration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEntry {
    pub profile: AccountProfile,
    pub disabled: bool,
    pub has_password: bool,
}

/// Who does something in the administration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Actor {
    /// The account and its session. A token has neither.
    pub session: Option<(UserId, SessionKey)>,
    pub address: IpAddr,
}

impl Actor {
    pub fn account(&self) -> Option<UserId> {
        self.session.map(|(account, _)| account)
    }

    /// The account and its session, if this is somebody else than `account`.
    /// Of a token nobody can say whose it is.
    pub fn other_than(&self, account: UserId) -> Option<(UserId, SessionKey)> {
        self.session.filter(|(own, _)| *own != account)
    }
}

/// What became of the account of somebody else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountChange {
    Done,
    NoAccount,
    /// The session that asked is not the one of an administrator any more.
    SessionEnded,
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

    /// The password of an account that is known already.
    fn password_of(
        &self,
        user: UserId,
    ) -> BoxFuture<'_, Result<Option<PasswordRecord>, StoreError>>;

    /// Replaces a password, ends all sessions of the account and starts a new
    /// one. `false` without any change if the password that was checked or the
    /// session `current` does not count any more.
    fn change_password<'a>(
        &'a self,
        checked: &'a PasswordRecord,
        current: SessionKey,
        password_hash: &'a str,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<bool, StoreError>>;

    /// Sets a password without the old one and ends all sessions of the
    /// account. `None` when nobody has this name.
    fn reset_password<'a>(
        &'a self,
        username: &'a str,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<PasswordReset>, StoreError>>;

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

    /// All accounts, ordered by user name.
    fn accounts(&self) -> BoxFuture<'_, Result<Vec<AccountEntry>, StoreError>>;

    /// Locks somebody out: ends the sessions, the API tokens and the link for a
    /// new password. If it is an administrator, all open links go, because
    /// nobody knows who made them.
    ///
    /// Whether `by` still belongs to an administrator is decided while no other
    /// change runs. So of two administrators who disable each other, one stays.
    fn disable_account(
        &self,
        user: UserId,
        by: SessionKey,
    ) -> BoxFuture<'_, Result<AccountChange, StoreError>>;

    /// Lets somebody sign in again. What has ended does not come back.
    fn enable_account(
        &self,
        user: UserId,
        by: SessionKey,
    ) -> BoxFuture<'_, Result<AccountChange, StoreError>>;

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>>;
}

/// Removes sessions and invitations that open nothing any more.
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

/// A new password for the account that is signed in.
#[derive(Debug, Clone)]
pub struct PasswordChange {
    pub user: UserId,
    /// The session that asks for it.
    pub session: SessionKey,
    pub current: TypedPassword,
    pub new: TypedPassword,
    pub address: IpAddr,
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

/// Why a password was not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordChangeError {
    /// The current password is wrong.
    WrongPassword,
    /// The new password is too short.
    TooShort,
    TooManyAttempts {
        retry_after_secs: u32,
    },
    /// The session ended while the passwords were being checked.
    SessionEnded,
    /// The database did not confirm the change. It may have happened.
    OutcomeUnknown,
    /// Nothing changed, and the attempt does not count.
    Unavailable,
}

/// A field of a new account.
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

/// Why nothing happened to the account of somebody else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManageError {
    NoAccount,
    /// Somebody else has to do this.
    OwnAccount,
    /// The administrator who asked was signed out or disabled meanwhile.
    SessionEnded,
    /// The preview is too old, was used, or belongs to somebody else.
    InvalidToken,
    /// Something was added or removed since the preview.
    Changed,
    /// Perhaps only the answer got lost.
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

    /// Changes a password. All sessions of the account end, and the answer has
    /// a new one for the browser that asked.
    fn change_password(
        &self,
        change: PasswordChange,
    ) -> BoxFuture<'_, Result<StartedSession, PasswordChangeError>>;

    /// Ends a session. Ending it twice is fine.
    fn sign_out(&self, session: SessionKey) -> BoxFuture<'_, Result<(), StoreError>>;

    fn profile(&self, id: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>>;

    /// All accounts, ordered by user name.
    fn accounts(&self) -> BoxFuture<'_, Result<Vec<AccountEntry>, StoreError>>;

    /// Locks somebody out at once. Disabling twice is fine.
    fn disable(&self, user: UserId, by: Actor) -> BoxFuture<'_, Result<(), ManageError>>;

    /// Lets somebody sign in again.
    fn enable(&self, user: UserId, by: Actor) -> BoxFuture<'_, Result<(), ManageError>>;

    /// Shows what goes with a disabled account.
    fn preview_deletion(
        &self,
        user: UserId,
        by: Actor,
    ) -> BoxFuture<'_, Result<PurgePreview, ManageError>>;

    /// Deletes a disabled account for good, exactly as the preview showed it.
    fn delete(
        &self,
        user: UserId,
        confirmation: PurgeToken,
        by: Actor,
    ) -> BoxFuture<'_, Result<(), ManageError>>;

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

    fn change_password(
        &self,
        _: PasswordChange,
    ) -> BoxFuture<'_, Result<StartedSession, PasswordChangeError>> {
        Box::pin(async { Err(PasswordChangeError::Unavailable) })
    }

    fn sign_out(&self, _: SessionKey) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn profile(&self, _: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<AccountEntry>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn disable(&self, _: UserId, _: Actor) -> BoxFuture<'_, Result<(), ManageError>> {
        Box::pin(async { Err(ManageError::Unavailable) })
    }

    fn enable(&self, _: UserId, _: Actor) -> BoxFuture<'_, Result<(), ManageError>> {
        Box::pin(async { Err(ManageError::Unavailable) })
    }

    fn preview_deletion(
        &self,
        _: UserId,
        _: Actor,
    ) -> BoxFuture<'_, Result<PurgePreview, ManageError>> {
        Box::pin(async { Err(ManageError::Unavailable) })
    }

    fn delete(&self, _: UserId, _: PurgeToken, _: Actor) -> BoxFuture<'_, Result<(), ManageError>> {
        Box::pin(async { Err(ManageError::Unavailable) })
    }

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}
