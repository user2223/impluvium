// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Signing in with a password, changing it, the first administrator, invitations,
//! what administrators do with other accounts, and the sessions that the other
//! requests present.
//!
//! A password is checked before its account is locked, because that takes long.
//! The transaction that starts the session therefore looks again: whoever
//! changed the password or disabled the account in the meantime wins.
//!
//! An attempt that has begun runs to its end, also when the browser gives up.
//! Otherwise its place in the limits would depend on the moment it did.

mod invitations;
mod limits;
mod manage;
mod passwords;
pub(crate) mod reset;

use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use server_domain::credential::{BoxFuture, Credential, CredentialError, CredentialPort};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{
    AccountEntry, AccountField, AccountProfile, AccountStore, Accounts, Actor, InstanceSettings,
    ManageError, NewAccount, NewSession, PasswordChange, PasswordChangeError, SessionKey,
    SessionStart, SetupAttempt, SetupError, SignInAttempt, SignInError, StartedSession,
    TypedPassword,
};
use server_domain::ports::invitations::InvitationStore;
use server_domain::ports::purge::{PurgePreview, PurgeStore, PurgeToken};
use server_domain::principal::{Principal, Session};
use server_domain::record_id::{InvitationId, UserId};

use crate::keys::{self, KeyFileError};
use crate::logging::Level;
use crate::start::Console;
use limits::{Limit, Network, is_private};
use passwords::{Passwords, Verdict};

const DAY_SECS: u32 = 24 * 60 * 60;
/// How long a session lasts, and how long when the person asks to stay signed in.
const SESSION_SECS: u32 = 31 * DAY_SECS;
const LONG_SESSION_SECS: u32 = 365 * DAY_SECS;

/// Attempts to sign in for each address and for each account.
const PER_ADDRESS: (u32, Duration) = (10, Duration::from_secs(90));
const PER_ACCOUNT: (u32, Duration) = (50, Duration::from_secs(18));
/// Attempts to change the password of an account. They are counted on their own,
/// so that strangers who try to sign in cannot use them up.
const CHANGES: (u32, Duration) = (10, Duration::from_secs(90));

/// Attempts to use one link. Only a valid code counts, and only what keeps a
/// password thread busy.
const REGISTRATIONS: (u32, Duration) = (10, Duration::from_secs(90));

/// The web interface gives up after 15 seconds. It should have an answer by
/// then, also when the database does not answer.
const SESSION_DEADLINE: Duration = Duration::from_secs(5);

/// Longer names cannot belong to an account made here, and the limit for an
/// account does not remember them.
const MAX_NAME_BYTES: usize = 256;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Compares secrets of the same length in the same time.
fn is_equal(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0, |difference, (left, right)| difference | (left ^ right))
            == 0
}

fn is_email(text: &str) -> bool {
    text.len() <= 254
        && !text.contains(|character: char| character.is_whitespace() || character.is_control())
        && text
            .split_once('@')
            .is_some_and(|(name, host)| !name.is_empty() && !host.is_empty() && !host.contains('@'))
}

fn is_long_enough(password: &TypedPassword) -> bool {
    password.0.chars().count() >= 8
}

fn is_name(text: &str, least: usize) -> bool {
    text.trim() == text
        && text.len() <= MAX_NAME_BYTES
        && text.chars().count() >= least
        && !text.contains(char::is_control)
}

fn is_username(text: &str) -> bool {
    is_name(text, 5)
}

/// The fields that do not follow the rules for new accounts.
fn invalid_fields(account: &NewAccount, password: &TypedPassword) -> Vec<AccountField> {
    [
        (AccountField::Username, is_username(&account.username)),
        (AccountField::Email, is_email(&account.email)),
        (AccountField::DisplayName, is_name(&account.display_name, 1)),
        (AccountField::Password, is_long_enough(password)),
    ]
    .into_iter()
    .filter_map(|(field, valid)| (!valid).then_some(field))
    .collect()
}

pub(crate) struct AccountService(Arc<Inner>);

struct Inner {
    store: Arc<dyn AccountStore>,
    invitations: Arc<dyn InvitationStore>,
    purges: Arc<dyn PurgeStore>,
    passwords: Passwords,
    addresses: Mutex<Limit<Network>>,
    names: Mutex<Limit<u64>>,
    changes: Mutex<Limit<UserId>>,
    registrations: Mutex<Limit<InvitationId>>,
    /// Turns a name into its key in `names`.
    name_keys: RandomState,
    /// Present until there is an administrator.
    setup_code: Mutex<Option<String>>,
    /// The log has said that a proxy hides the addresses.
    proxy_reported: AtomicBool,
    external: String,
    console: Console,
}

/// Why the service could not start.
#[derive(Debug)]
pub(crate) enum OpenError {
    Store(StoreError),
    Threads(io::Error),
    Random(KeyFileError),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(error) => write!(formatter, "the accounts cannot be read: {error}"),
            Self::Threads(error) => {
                write!(formatter, "no thread for passwords: {}", error.kind())
            }
            Self::Random(error) => write!(formatter, "no random numbers: {error}"),
        }
    }
}

/// The attempts that a sign-in has used so far.
struct Used {
    network: Network,
    name: Option<u64>,
}

/// Runs work to its end, whether or not the caller goes on waiting.
async fn to_the_end<T, E>(
    work: impl Future<Output = Result<T, E>> + Send + 'static,
    failed: E,
) -> Result<T, E>
where
    T: Send + 'static,
    E: Send + 'static,
{
    tokio::spawn(work).await.unwrap_or(Err(failed))
}

impl AccountService {
    /// Prepares the setup if there is no administrator yet.
    pub(crate) async fn open<S>(
        store: Arc<S>,
        external: String,
        console: Console,
    ) -> Result<Self, OpenError>
    where
        S: AccountStore + InvitationStore + PurgeStore + 'static,
    {
        let setup_code = if store.has_administrator().await.map_err(OpenError::Store)? {
            None
        } else {
            Some(keys::random_token().map_err(OpenError::Random)?)
        };
        Ok(Self(Arc::new(Inner {
            invitations: Arc::clone(&store) as Arc<dyn InvitationStore>,
            purges: Arc::clone(&store) as Arc<dyn PurgeStore>,
            store,
            passwords: Passwords::start().map_err(OpenError::Threads)?,
            addresses: Mutex::new(Limit::new(PER_ADDRESS.0, PER_ADDRESS.1)),
            names: Mutex::new(Limit::new(PER_ACCOUNT.0, PER_ACCOUNT.1)),
            changes: Mutex::new(Limit::new(CHANGES.0, CHANGES.1)),
            registrations: Mutex::new(Limit::new(REGISTRATIONS.0, REGISTRATIONS.1)),
            name_keys: RandomState::new(),
            setup_code: Mutex::new(setup_code),
            proxy_reported: AtomicBool::new(false),
            external,
            console,
        })))
    }

    /// The address of the setup page with its code. A browser does not send
    /// what comes after the `#`.
    pub(crate) fn setup_link(&self) -> Option<String> {
        locked(&self.0.setup_code)
            .as_ref()
            .map(|code| format!("{}/setup#code={code}", self.0.external))
    }
}

/// The wait for a client, rounded up.
fn whole_secs(wait: Duration) -> u32 {
    u32::try_from(wait.as_secs().saturating_add(1)).unwrap_or(u32::MAX)
}

impl Inner {
    fn give_back(&self, used: &Used) {
        let now = Instant::now();
        locked(&self.addresses).give_back(used.network, now);
        if let Some(name) = used.name {
            locked(&self.names).give_back(name, now);
        }
    }

    fn too_many(&self, address: IpAddr, wait: Duration) -> SignInError {
        self.console.account_event(
            Level::Warn,
            "sign-in refused: too many attempts",
            Some(address),
            None,
        );
        SignInError::TooManyAttempts {
            retry_after_secs: whole_secs(wait),
        }
    }

    /// Everybody behind such a proxy shares the attempts of one address, so a
    /// single visitor can use them up for all.
    fn report_proxy(&self, address: IpAddr) {
        self.console.account_event(
            Level::Warn,
            "all visitors behind this proxy share one limit for signing in: list the proxy in \
             IMPLUVIUM_TRUSTED_PROXIES and let it pass on the address of the visitor",
            Some(address),
            None,
        );
    }

    /// An attempt that nobody could judge does not count.
    fn unavailable(&self, used: &Used, error: &StoreError) -> SignInError {
        self.give_back(used);
        self.console.log(
            Level::Warn,
            &format!("a sign-in could not be checked: {error}"),
        );
        SignInError::Unavailable
    }

    async fn judge(&self, attempt: SignInAttempt) -> Result<StartedSession, SignInError> {
        let address = attempt.address;
        let mut used = Used {
            network: Network::of(address),
            name: None,
        };
        // Each attempt counts before it is checked. Otherwise many at the same
        // time would all pass.
        let taken = locked(&self.addresses).take(used.network, Instant::now());
        if attempt.is_proxy
            && (!self.proxy_reported.swap(true, Ordering::Relaxed) || taken.is_err())
        {
            self.report_proxy(address);
        }
        taken.map_err(|wait| self.too_many(address, wait))?;

        let record = if attempt.username.len() > MAX_NAME_BYTES {
            None
        } else {
            match self.store.password(&attempt.username).await {
                Ok(lookup) => {
                    // Somebody with many addresses can use up the attempts of an
                    // account. That must not lock out its owner at home.
                    if !is_private(address) {
                        let name = self.name_keys.hash_one(&lookup.normalized_name);
                        let taken = locked(&self.names).take(name, Instant::now());
                        if let Err(wait) = taken {
                            self.give_back(&used);
                            return Err(self.too_many(address, wait));
                        }
                        used.name = Some(name);
                    }
                    lookup.record
                }
                // A name that the database cannot hold belongs to nobody.
                Err(StoreError::InvalidValue) => None,
                Err(error) => return Err(self.unavailable(&used, &error)),
            }
        };

        let user = record.as_ref().map(|record| record.user);
        let hash = record.as_ref().map(|record| record.hash.clone());
        let failed = |reason: &str| {
            let message = format!("sign-in failed: {reason}");
            self.console
                .account_event(Level::Warn, &message, Some(address), user);
        };
        match self.passwords.check(attempt.password, hash).await {
            Ok(Verdict::Right) => {}
            Ok(Verdict::Wrong) => {
                failed("wrong name or password");
                return Err(SignInError::WrongPassword);
            }
            Ok(Verdict::Unusable) => {
                failed("the stored password cannot be used");
                return Err(SignInError::WrongPassword);
            }
            Err(passwords::Busy) => {
                self.give_back(&used);
                return Err(self.too_many(address, Duration::from_secs(2)));
            }
        }
        let Some(record) = record else {
            return Err(SignInError::WrongPassword);
        };

        let lifetime_secs = if attempt.remember {
            LONG_SESSION_SECS
        } else {
            SESSION_SECS
        };
        let Ok(token) = keys::random_token() else {
            return Err(self.unavailable(&used, &StoreError::Failed));
        };
        let session = NewSession {
            token: &token,
            lifetime_secs,
            replaces: attempt.previous,
        };
        let start = match self.store.start_session(&record, session).await {
            Ok(start) => start,
            Err(error) => return Err(self.unavailable(&used, &error)),
        };
        if start != SessionStart::PasswordChanged {
            self.give_back(&used);
        }
        match start {
            SessionStart::Started => {
                self.console
                    .account_event(Level::Info, "signed in", Some(address), user);
                Ok(StartedSession {
                    user: record.user,
                    token,
                    lifetime_secs,
                })
            }
            SessionStart::PasswordChanged => {
                failed("the password was changed at the same time");
                Err(SignInError::WrongPassword)
            }
            SessionStart::Disabled => {
                failed("the account is disabled");
                Err(SignInError::Disabled)
            }
            SessionStart::SecondFactor => {
                failed("the account has a second factor, which is not supported yet");
                Err(SignInError::SecondFactor)
            }
        }
    }

    async fn change(&self, change: PasswordChange) -> Result<StartedSession, PasswordChangeError> {
        let PasswordChange { user, address, .. } = change;
        if !is_long_enough(&change.new) {
            return Err(PasswordChangeError::TooShort);
        }
        let log = |level, message: &str| {
            self.console
                .account_event(level, message, Some(address), Some(user));
        };
        let too_many = |wait| {
            log(Level::Warn, "password change refused: too many attempts");
            PasswordChangeError::TooManyAttempts {
                retry_after_secs: whole_secs(wait),
            }
        };
        let give_back = || locked(&self.changes).give_back(user, Instant::now());
        let unchanged = |error: StoreError| {
            let message = format!("a password could not be changed: {error}");
            log(Level::Warn, &message);
            PasswordChangeError::Unavailable
        };
        // An attempt that nobody could judge does not count.
        let unavailable = |error| {
            give_back();
            unchanged(error)
        };
        let busy = |_| {
            give_back();
            too_many(Duration::from_secs(2))
        };
        let taken = locked(&self.changes).take(user, Instant::now());
        taken.map_err(too_many)?;

        let stored = self.store.password_of(user).await.map_err(unavailable)?;
        let hash = stored.as_ref().map(|record| record.hash.clone());
        let verdict = self.passwords.check(change.current, hash).await;
        let (Verdict::Right, Some(stored)) = (verdict.map_err(busy)?, stored) else {
            log(Level::Warn, "password change refused: wrong password");
            return Err(PasswordChangeError::WrongPassword);
        };
        let hash = self.passwords.hash(change.new).await.map_err(busy)?;
        let token = keys::random_token().map_err(|_| unavailable(StoreError::Failed))?;
        let session = NewSession {
            token: &token,
            lifetime_secs: SESSION_SECS,
            replaces: None,
        };
        let changed = self
            .store
            .change_password(&stored, change.session, &hash, session)
            .await;
        // The current password was right.
        give_back();
        match changed {
            Ok(true) => {
                log(Level::Info, "password changed, all other sessions ended");
                Ok(StartedSession {
                    user,
                    token,
                    lifetime_secs: SESSION_SECS,
                })
            }
            Ok(false) => {
                log(Level::Warn, "password change refused: the session ended");
                Err(PasswordChangeError::SessionEnded)
            }
            Err(StoreError::OutcomeUnknown) => {
                log(Level::Warn, "it is unknown whether a password was changed");
                Err(PasswordChangeError::OutcomeUnknown)
            }
            Err(error) => Err(unchanged(error)),
        }
    }

    async fn create_first(&self, attempt: SetupAttempt) -> Result<StartedSession, SetupError> {
        let Some(code) = locked(&self.setup_code).clone() else {
            return Err(SetupError::Finished);
        };
        if !is_equal(&code, &attempt.code.0) {
            self.console.account_event(
                Level::Warn,
                "setup refused: wrong code",
                Some(attempt.address),
                None,
            );
            return Err(SetupError::WrongCode);
        }
        let invalid = invalid_fields(&attempt.account, &attempt.password);
        if !invalid.is_empty() {
            return Err(SetupError::Invalid(invalid));
        }
        let hash = self
            .passwords
            .hash(attempt.password)
            .await
            .map_err(|_| SetupError::Unavailable)?;
        let token = keys::random_token().map_err(|_| SetupError::Unavailable)?;
        let session = NewSession {
            token: &token,
            lifetime_secs: SESSION_SECS,
            replaces: None,
        };
        let created = self
            .store
            .create_first_administrator(&attempt.account, &hash, session)
            .await;
        match created {
            Ok(user) => {
                *locked(&self.setup_code) = None;
                let user = user.ok_or(SetupError::Finished)?;
                self.console.account_event(
                    Level::Info,
                    "the first administrator was created",
                    Some(attempt.address),
                    Some(user),
                );
                Ok(StartedSession {
                    user,
                    token,
                    lifetime_secs: SESSION_SECS,
                })
            }
            Err(StoreError::Duplicate) => Err(SetupError::UsernameTaken),
            // When only the answer got lost, the next attempt finds the
            // administrator.
            Err(error) => {
                self.console
                    .log(Level::Warn, &format!("the setup did not finish: {error}"));
                Err(SetupError::Unavailable)
            }
        }
    }
}

impl Accounts for AccountService {
    fn external_address(&self) -> &str {
        &self.0.external
    }

    fn setup_required(&self) -> bool {
        locked(&self.0.setup_code).is_some()
    }

    fn set_up(&self, attempt: SetupAttempt) -> BoxFuture<'_, Result<StartedSession, SetupError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.create_first(attempt).await };
        Box::pin(to_the_end(work, SetupError::Unavailable))
    }

    fn sign_in(
        &self,
        attempt: SignInAttempt,
    ) -> BoxFuture<'_, Result<StartedSession, SignInError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.judge(attempt).await };
        Box::pin(to_the_end(work, SignInError::Unavailable))
    }

    fn change_password(
        &self,
        change: PasswordChange,
    ) -> BoxFuture<'_, Result<StartedSession, PasswordChangeError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.change(change).await };
        Box::pin(to_the_end(work, PasswordChangeError::OutcomeUnknown))
    }

    fn sign_out(&self, session: SessionKey) -> BoxFuture<'_, Result<(), StoreError>> {
        self.0.store.end_session(session)
    }

    fn profile(&self, id: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>> {
        self.0.store.profile(id)
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<AccountEntry>, StoreError>> {
        self.0.store.accounts()
    }

    fn disable(&self, user: UserId, by: Actor) -> BoxFuture<'_, Result<(), ManageError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.disable(user, by).await };
        Box::pin(to_the_end(work, ManageError::Unavailable))
    }

    fn enable(&self, user: UserId, by: Actor) -> BoxFuture<'_, Result<(), ManageError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.enable(user, by).await };
        Box::pin(to_the_end(work, ManageError::Unavailable))
    }

    fn preview_deletion(
        &self,
        user: UserId,
        by: Actor,
    ) -> BoxFuture<'_, Result<PurgePreview, ManageError>> {
        Box::pin(self.0.preview_deletion(user, by))
    }

    fn delete(
        &self,
        user: UserId,
        confirmation: PurgeToken,
        by: Actor,
    ) -> BoxFuture<'_, Result<(), ManageError>> {
        let inner = Arc::clone(&self.0);
        let work = async move { inner.delete(user, confirmation, by).await };
        Box::pin(to_the_end(work, ManageError::Unavailable))
    }

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        self.0.store.instance_settings()
    }
}

impl CredentialPort for AccountService {
    fn resolve<'a>(
        &'a self,
        credential: &'a Credential,
    ) -> BoxFuture<'a, Result<Principal, CredentialError>> {
        Box::pin(async move {
            let Credential::SessionCookie(token) = credential else {
                return Err(CredentialError::Unknown);
            };
            let session = tokio::time::timeout(SESSION_DEADLINE, self.0.store.session(token)).await;
            match session {
                Ok(Ok(Some(session))) => Ok(Principal::Session(Session::browser(session))),
                Ok(Ok(None)) => Err(CredentialError::Unknown),
                Ok(Err(_)) | Err(_) => Err(CredentialError::Unavailable),
            }
        })
    }
}

#[cfg(test)]
mod tests;
