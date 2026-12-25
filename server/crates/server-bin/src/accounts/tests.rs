// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::VecDeque;

use server_domain::ports::accounts::{
    PasswordLookup, PasswordRecord, PasswordReset, StoredSession,
};
use server_domain::ports::invitations::{
    Actor, InvitationTerms, Invitations, InviteError, LinkError, LinkPurpose, NewPassword,
    OpenLink, PasswordLink, PasswordLinkError, Registration, RemovedLink,
};
use server_domain::principal::Role;

use super::*;
use crate::config::LogFormat;

const HOME: [u8; 4] = [192, 168, 1, 5];
const RIGHT: &str = "correct horse battery staple";
/// The hash of [`RIGHT`], made by the inherited server.
const HASH: &str = "$argon2id$v=19$m=65536,t=3,p=4$PNDJy06HfTbtgO+3JIsgRQ\
    $25uF2XJPk5besXL3MCimYyvXUNpMvANKWU9sXmwG5XQ";

fn user() -> UserId {
    UserId::parse("10000000-0000-0000-0000-000000000001").unwrap()
}

/// One account called `ada`, and answers that a test puts in front.
#[derive(Default)]
struct FakeStore {
    administrator: bool,
    lookups: Mutex<VecDeque<Result<PasswordLookup, StoreError>>>,
    starts: Mutex<VecDeque<Result<SessionStart, StoreError>>>,
    created: Mutex<VecDeque<Result<Option<UserId>, StoreError>>>,
    changes: Mutex<VecDeque<Result<bool, StoreError>>>,
    session: Option<Result<Option<StoredSession>, StoreError>>,
    /// Every token and lifetime that was to be stored.
    tokens: Mutex<Vec<(String, u32)>>,
    ended: Mutex<Vec<SessionKey>>,
    registered: Mutex<Vec<NewAccount>>,
}

impl FakeStore {
    fn keep(&self, session: NewSession<'_>) {
        locked(&self.tokens).push((session.token.to_owned(), session.lifetime_secs));
    }
}

impl AccountStore for FakeStore {
    fn has_administrator(&self) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Ok(self.administrator) })
    }

    fn create_first_administrator<'a>(
        &'a self,
        _: &'a NewAccount,
        password_hash: &'a str,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>> {
        assert!(password_hash.starts_with("$argon2id$"));
        self.keep(session);
        let answer = locked(&self.created)
            .pop_front()
            .unwrap_or(Ok(Some(user())));
        Box::pin(async move { answer })
    }

    fn password<'a>(
        &'a self,
        username: &'a str,
    ) -> BoxFuture<'a, Result<PasswordLookup, StoreError>> {
        let answer = locked(&self.lookups).pop_front().unwrap_or_else(|| {
            let normalized_name = username.to_lowercase();
            let record = (normalized_name == "ada").then(|| PasswordRecord {
                user: user(),
                hash: HASH.into(),
                revision: 1,
            });
            Ok(PasswordLookup {
                normalized_name,
                record,
            })
        });
        Box::pin(async move { answer })
    }

    fn password_of(
        &self,
        user: UserId,
    ) -> BoxFuture<'_, Result<Option<PasswordRecord>, StoreError>> {
        let answer = locked(&self.lookups).pop_front();
        Box::pin(async move {
            let known = PasswordRecord {
                user,
                hash: HASH.into(),
                revision: 1,
            };
            answer.map_or(Ok(Some(known)), |answer| answer.map(|found| found.record))
        })
    }

    fn change_password<'a>(
        &'a self,
        checked: &'a PasswordRecord,
        current: SessionKey,
        password_hash: &'a str,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<bool, StoreError>> {
        assert_eq!((checked.revision, current), (1, SessionKey::new([3; 32])));
        assert!(password_hash.starts_with("$argon2id$") && password_hash != HASH);
        self.keep(session);
        let answer = locked(&self.changes).pop_front().unwrap_or(Ok(true));
        Box::pin(async move { answer })
    }

    fn reset_password<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Option<PasswordReset>, StoreError>> {
        Box::pin(async { Ok(None) })
    }

    fn start_session<'a>(
        &'a self,
        _: &'a PasswordRecord,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<SessionStart, StoreError>> {
        self.keep(session);
        let answer = locked(&self.starts).pop_front();
        Box::pin(async move { answer.unwrap_or(Ok(SessionStart::Started)) })
    }

    fn session<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Option<StoredSession>, StoreError>> {
        Box::pin(async move {
            match self.session {
                Some(answer) => answer,
                None => std::future::pending().await,
            }
        })
    }

    fn end_session(&self, key: SessionKey) -> BoxFuture<'_, Result<(), StoreError>> {
        locked(&self.ended).push(key);
        Box::pin(async { Ok(()) })
    }

    fn profile(&self, _: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>> {
        Box::pin(async { Ok(None) })
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<AccountEntry>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}

fn open(purpose: LinkPurpose) -> OpenLink {
    OpenLink {
        id: InvitationId::parse("70000000-0000-0000-0000-000000000001").unwrap(),
        purpose,
        created: 0,
        expires: 1,
    }
}

impl InvitationStore for FakeStore {
    fn invite<'a>(
        &'a self,
        terms: &'a InvitationTerms,
        code: &'a str,
        lifetime_secs: u32,
    ) -> BoxFuture<'a, Result<Option<OpenLink>, StoreError>> {
        locked(&self.tokens).push((code.to_owned(), lifetime_secs));
        let taken = terms.username.as_deref() == Some("taken");
        let made = (!taken).then(|| open(LinkPurpose::NewAccount(terms.clone())));
        Box::pin(async move { Ok(made) })
    }

    fn add_password_link<'a>(
        &'a self,
        user: UserId,
        code: &'a str,
        lifetime_secs: u32,
    ) -> BoxFuture<'a, Result<PasswordLink, StoreError>> {
        locked(&self.tokens).push((code.to_owned(), lifetime_secs));
        let purpose = LinkPurpose::NewPassword {
            user,
            username: "anna.b".into(),
        };
        Box::pin(async move { Ok(PasswordLink::Added(open(purpose))) })
    }

    fn open_links(&self) -> BoxFuture<'_, Result<Vec<OpenLink>, StoreError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn remove_link(
        &self,
        _: InvitationId,
    ) -> BoxFuture<'_, Result<Option<RemovedLink>, StoreError>> {
        Box::pin(async { Ok(None) })
    }

    /// `valid` is an invitation for `max.mustermann`, `forgotten` a link for a
    /// new password.
    fn link<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<Option<OpenLink>, StoreError>> {
        let purpose = match code {
            "valid" => Some(LinkPurpose::NewAccount(InvitationTerms {
                role: Role::User,
                username: Some("max.mustermann".into()),
                email: None,
            })),
            "forgotten" => Some(LinkPurpose::NewPassword {
                user: user(),
                username: "anna.b".into(),
            }),
            _ => None,
        };
        Box::pin(async move { Ok(purpose.map(open)) })
    }

    fn set_password_with_link<'a>(
        &'a self,
        code: &'a str,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>> {
        assert!(code == "forgotten" && password_hash.starts_with("$argon2id$"));
        let answer = locked(&self.created).pop_front();
        Box::pin(async move { answer.unwrap_or(Ok(Some(user()))) })
    }

    fn create_invited_account<'a>(
        &'a self,
        code: &'a str,
        account: &'a NewAccount,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>> {
        assert!(code == "valid" && password_hash.starts_with("$argon2id$"));
        locked(&self.registered).push(account.clone());
        let answer = locked(&self.created).pop_front();
        Box::pin(async move { answer.unwrap_or(Ok(Some(user()))) })
    }
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(future)
}

async fn service(store: &Arc<FakeStore>) -> AccountService {
    AccountService::open(
        Arc::clone(store),
        "https://app.example.test".into(),
        Console::new(LogFormat::Text),
    )
    .await
    .unwrap()
}

fn attempt(name: &str, password: &str, address: impl Into<IpAddr>) -> SignInAttempt {
    SignInAttempt {
        username: name.into(),
        password: TypedPassword(password.into()),
        remember: false,
        address: address.into(),
        is_proxy: false,
        previous: None,
    }
}

fn setup(code: &str) -> SetupAttempt {
    SetupAttempt {
        code: TypedPassword(code.into()),
        account: NewAccount {
            username: "admin".into(),
            email: "admin@example.test".into(),
            display_name: "Admin".into(),
        },
        password: TypedPassword(RIGHT.into()),
        address: HOME.into(),
    }
}

fn change(current: &str, new: &str) -> PasswordChange {
    PasswordChange {
        user: user(),
        session: SessionKey::new([3; 32]),
        current: TypedPassword(current.into()),
        new: TypedPassword(new.into()),
        address: HOME.into(),
    }
}

fn is_limited(result: &Result<StartedSession, SignInError>) -> bool {
    matches!(result, Err(SignInError::TooManyAttempts { .. }))
}

#[test]
fn a_right_password_starts_a_session_with_a_new_token_each_time() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        let first = service.sign_in(attempt("Ada", RIGHT, HOME)).await.unwrap();
        let second = service
            .sign_in(SignInAttempt {
                remember: true,
                ..attempt("ada", RIGHT, HOME)
            })
            .await
            .unwrap();
        assert_ne!(first.token, second.token);
        assert_eq!(first.token.len(), 64);
        assert_eq!((first.user, first.lifetime_secs), (user(), 31 * 86_400));
        assert_eq!(second.lifetime_secs, 365 * 86_400);
        assert_eq!(
            *locked(&store.tokens),
            [first, second].map(|session| (session.token, session.lifetime_secs))
        );
    });
}

#[test]
fn every_wrong_guess_gets_the_same_answer() {
    let unusable = PasswordRecord {
        user: user(),
        hash: "$2a$10$abc".into(),
        revision: 1,
    };
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        let long = "x".repeat(MAX_NAME_BYTES + 1);
        for (name, password) in [("ada", "wrong pass"), ("nobody", RIGHT), (&long, RIGHT)] {
            let answer = service.sign_in(attempt(name, password, HOME)).await;
            assert_eq!(answer, Err(SignInError::WrongPassword));
        }
        for lookup in [
            Err(StoreError::InvalidValue),
            Ok(PasswordLookup {
                normalized_name: "ada".into(),
                record: Some(unusable),
            }),
        ] {
            locked(&store.lookups).push_back(lookup);
            let answer = service.sign_in(attempt("ada", RIGHT, HOME)).await;
            assert_eq!(answer, Err(SignInError::WrongPassword));
        }
        assert!(locked(&store.tokens).is_empty());
    });
}

#[test]
fn the_last_look_at_the_account_decides() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        for (start, expected) in [
            (Ok(SessionStart::Disabled), SignInError::Disabled),
            (Ok(SessionStart::SecondFactor), SignInError::SecondFactor),
            (
                Ok(SessionStart::PasswordChanged),
                SignInError::WrongPassword,
            ),
            (Err(StoreError::OutcomeUnknown), SignInError::Unavailable),
        ] {
            locked(&store.starts).push_back(start);
            let answer = service.sign_in(attempt("ada", RIGHT, HOME)).await;
            assert_eq!(answer, Err(expected));
        }
    });
}

#[test]
fn guessing_is_limited_for_each_address_and_others_are_not_affected() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        // Attempts that nobody could judge, and right ones, do not count.
        for _ in 0..PER_ADDRESS.0 + 2 {
            locked(&store.lookups).push_back(Err(StoreError::Unavailable));
            let answer = service.sign_in(attempt("ada", "guess", HOME)).await;
            assert_eq!(answer, Err(SignInError::Unavailable));
        }
        assert!(service.sign_in(attempt("ada", RIGHT, HOME)).await.is_ok());
        // Checking a password is slow, so all attempts but one are taken directly.
        let network = Network::of(HOME.into());
        for _ in 1..PER_ADDRESS.0 {
            let taken = locked(&service.0.addresses).take(network, Instant::now());
            assert_eq!(taken, Ok(()));
        }
        let guess = service.sign_in(attempt("ada", "guess", HOME)).await;
        assert_eq!(guess, Err(SignInError::WrongPassword));
        let refused = service.sign_in(attempt("ada", RIGHT, HOME)).await;
        assert!(is_limited(&refused), "{refused:?}");
        let other = service
            .sign_in(attempt("ada", RIGHT, [192, 168, 1, 6]))
            .await;
        assert!(other.is_ok());
    });
}

#[test]
fn many_addresses_cannot_keep_guessing_one_account_or_lock_out_its_owner_at_home() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        // The attempts themselves are slow, so all but the last are taken directly.
        let name = service.0.name_keys.hash_one("ada");
        for _ in 1..PER_ACCOUNT.0 {
            locked(&service.0.names).take(name, Instant::now()).unwrap();
        }
        let guess = service
            .sign_in(attempt("ADA", "guess", [203, 0, 113, 1]))
            .await;
        assert_eq!(guess, Err(SignInError::WrongPassword));
        assert!(is_limited(
            &service
                .sign_in(attempt("ada", RIGHT, [203, 0, 113, 2]))
                .await
        ));
        // That refusal did not use up an attempt of the address.
        let other = service
            .sign_in(attempt("bob", RIGHT, [203, 0, 113, 2]))
            .await;
        assert_eq!(other, Err(SignInError::WrongPassword));
        assert!(service.sign_in(attempt("ada", RIGHT, HOME)).await.is_ok());
    });
}

#[test]
fn a_password_change_needs_the_current_password_and_starts_a_new_session() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        for (current, new, expected) in [
            (
                "wrong pass",
                "new password",
                PasswordChangeError::WrongPassword,
            ),
            (RIGHT, "1234567", PasswordChangeError::TooShort),
        ] {
            let answer = service.change_password(change(current, new)).await;
            assert_eq!(answer, Err(expected));
        }
        // An account without a password, which only an import can bring.
        locked(&store.lookups).push_back(Ok(PasswordLookup {
            normalized_name: "ada".into(),
            record: None,
        }));
        let answer = service.change_password(change("", "new password")).await;
        assert_eq!(answer, Err(PasswordChangeError::WrongPassword));
        assert!(locked(&store.tokens).is_empty());

        let session = service
            .change_password(change(RIGHT, "new password"))
            .await
            .unwrap();
        assert_eq!((session.user, session.lifetime_secs), (user(), 31 * 86_400));
        assert_eq!(locked(&store.tokens)[0].0, session.token);
    });
}

#[test]
fn a_failed_password_change_says_whether_it_may_have_happened() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        for (answer, expected) in [
            (Ok(false), PasswordChangeError::SessionEnded),
            (
                Err(StoreError::OutcomeUnknown),
                PasswordChangeError::OutcomeUnknown,
            ),
            (Err(StoreError::Failed), PasswordChangeError::Unavailable),
        ] {
            locked(&store.changes).push_back(answer);
            let answer = service.change_password(change(RIGHT, "new password"));
            assert_eq!(answer.await, Err(expected));
        }
    });
}

#[test]
fn password_changes_have_their_own_limit() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        // Strangers have used up all attempts to sign in.
        let name = service.0.name_keys.hash_one("ada");
        for _ in 0..PER_ACCOUNT.0 {
            locked(&service.0.names).take(name, Instant::now()).unwrap();
        }
        // Attempts that nobody could judge do not count.
        for _ in 0..CHANGES.0 + 2 {
            locked(&store.lookups).push_back(Err(StoreError::Unavailable));
            let answer = service.change_password(change("guess", "new password"));
            assert_eq!(answer.await, Err(PasswordChangeError::Unavailable));
        }
        let answer = service.change_password(change(RIGHT, "new password"));
        assert!(answer.await.is_ok());
        // Checking is slow, so all attempts but one are taken directly.
        for _ in 1..CHANGES.0 {
            let taken = locked(&service.0.changes).take(user(), Instant::now());
            assert_eq!(taken, Ok(()));
        }
        let guess = service.change_password(change("guess", "new password"));
        assert_eq!(guess.await, Err(PasswordChangeError::WrongPassword));
        let refused = service.change_password(change(RIGHT, "new password")).await;
        assert!(
            matches!(refused, Err(PasswordChangeError::TooManyAttempts { .. })),
            "{refused:?}"
        );
    });
}

#[test]
fn the_setup_needs_the_code_and_works_once() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        let link = service.setup_link().unwrap();
        let code = link
            .strip_prefix("https://app.example.test/setup#code=")
            .unwrap();
        assert!(service.setup_required());
        for wrong in ["", "0", &code[1..], &"0".repeat(64)] {
            let answer = service.set_up(setup(wrong)).await;
            assert_eq!(answer, Err(SetupError::WrongCode));
        }
        assert!(locked(&store.tokens).is_empty());
        let mut incomplete = setup(code);
        incomplete.account.username = "ada".into();
        incomplete.account.email = "ada".into();
        incomplete.account.display_name = " ".into();
        incomplete.password = TypedPassword("1234567".into());
        assert_eq!(
            service.set_up(incomplete).await,
            Err(SetupError::Invalid(vec![
                AccountField::Username,
                AccountField::Email,
                AccountField::DisplayName,
                AccountField::Password
            ]))
        );
        for (answer, expected) in [
            (Err(StoreError::Duplicate), SetupError::UsernameTaken),
            (Err(StoreError::OutcomeUnknown), SetupError::Unavailable),
        ] {
            locked(&store.created).push_back(answer);
            assert_eq!(service.set_up(setup(code)).await, Err(expected));
            assert!(service.setup_required());
        }
        let session = service.set_up(setup(code)).await.unwrap();
        assert_eq!(session.user, user());
        assert!(!service.setup_required() && service.setup_link().is_none());
        assert_eq!(service.set_up(setup(code)).await, Err(SetupError::Finished));
    });
}

#[test]
fn the_setup_is_over_when_there_is_an_administrator() {
    run(async {
        let store = Arc::new(FakeStore {
            administrator: true,
            ..FakeStore::default()
        });
        assert!(!service(&store).await.setup_required());

        // Only the answer of the first attempt got lost.
        let store = Arc::new(FakeStore::default());
        let service = service(&store).await;
        locked(&store.created).push_back(Ok(None));
        let link = service.setup_link().unwrap();
        let (_, code) = link.split_once('=').unwrap();
        assert_eq!(service.set_up(setup(code)).await, Err(SetupError::Finished));
        assert!(!service.setup_required());
    });
}

#[test]
fn a_cookie_opens_its_session_and_a_database_failure_is_not_a_missing_session() {
    let session = StoredSession {
        key: SessionKey::new([1; 32]),
        user: user(),
        role: Role::Admin,
        login_age_secs: 7,
    };
    run(async {
        for (answer, expected) in [
            (
                Ok(Some(session)),
                Ok(Principal::Session(Session::browser(session))),
            ),
            (Ok(None), Err(CredentialError::Unknown)),
            (Err(StoreError::Failed), Err(CredentialError::Unavailable)),
        ] {
            let store = Arc::new(FakeStore {
                session: Some(answer),
                ..FakeStore::default()
            });
            let service = service(&store).await;
            let cookie = Credential::SessionCookie("token".into());
            assert_eq!(service.resolve(&cookie).await, expected);
            let bearer = Credential::Bearer("token".into());
            assert_eq!(
                service.resolve(&bearer).await,
                Err(CredentialError::Unknown)
            );
        }
    });
}

#[test]
fn a_sign_out_ends_the_session_in_the_store() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let key = SessionKey::new([3; 32]);
        assert_eq!(service(&store).await.sign_out(key).await, Ok(()));
        assert_eq!(*locked(&store.ended), [key]);
    });
}

#[test]
fn an_attempt_goes_on_when_the_browser_gives_up() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        let mut given_up = service.sign_in(attempt("ada", RIGHT, HOME));
        std::future::poll_fn(|context| {
            assert!(given_up.as_mut().poll(context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(given_up);
        while locked(&store.tokens).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // It was right, so it has given its attempt back.
        tokio::task::yield_now().await;
        let network = Network::of(HOME.into());
        for _ in 0..PER_ADDRESS.0 {
            let taken = locked(&service.0.addresses).take(network, Instant::now());
            assert_eq!(taken, Ok(()));
        }
    });
}

#[test]
fn a_proxy_that_hides_its_visitors_is_reported() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        let reported = || service.0.proxy_reported.load(Ordering::Relaxed);
        locked(&store.lookups).push_back(Err(StoreError::Unavailable));
        let _ = service.sign_in(attempt("ada", RIGHT, HOME)).await;
        assert!(!reported());
        locked(&store.lookups).push_back(Err(StoreError::Unavailable));
        let through_proxy = SignInAttempt {
            is_proxy: true,
            ..attempt("ada", RIGHT, HOME)
        };
        let _ = service.sign_in(through_proxy).await;
        assert!(reported());
    });
}

fn guest(code: &str, username: &str, password: &str) -> Registration {
    Registration {
        code: TypedPassword(code.into()),
        account: NewAccount {
            username: username.into(),
            email: "max@example.test".into(),
            display_name: "Max".into(),
        },
        password: TypedPassword(password.into()),
        address: HOME.into(),
    }
}

#[test]
fn an_invitation_follows_the_rules_for_accounts_and_lasts_a_year_at_most() {
    let store = Arc::new(FakeStore::default());
    let by = Actor {
        account: Some(user()),
        address: HOME.into(),
    };
    run(async {
        let service = service(&store).await;
        for (username, email, expected) in [
            (Some("anna"), None, vec![AccountField::Username]),
            (
                Some(" anna.b"),
                Some("anna"),
                vec![AccountField::Username, AccountField::Email],
            ),
        ] {
            let terms = InvitationTerms {
                role: Role::User,
                username: username.map(str::to_owned),
                email: email.map(str::to_owned),
            };
            let refused = service.invite(terms, 60, by).await;
            assert_eq!(refused, Err(InviteError::Invalid(expected)));
        }
        assert!(locked(&store.tokens).is_empty());

        for (username, lifetime, expected) in [
            (None, 60, 60),
            (Some("max.mustermann"), u32::MAX, 365 * 86_400),
            (Some("Jürgen"), 60, 60),
        ] {
            let terms = InvitationTerms {
                role: Role::User,
                username: username.map(str::to_owned),
                email: None,
            };
            let made = service.invite(terms, lifetime, by).await.unwrap();
            let (code, stored) = locked(&store.tokens).pop().unwrap();
            assert_eq!(stored, expected);
            assert_eq!(code.len(), 64);
            let link = format!("https://app.example.test/auth/register#code={code}");
            assert_eq!(made.address, link);
            assert!(!format!("{made:?}").contains(&code));
        }
        let taken = InvitationTerms {
            role: Role::User,
            username: Some("taken".into()),
            email: None,
        };
        let refused = service.invite(taken, 60, by).await;
        assert_eq!(refused, Err(InviteError::UsernameTaken));
    });
}

#[test]
fn an_account_gets_what_its_invitation_decides() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        for (registration, expected) in [
            (guest("other", "someone", RIGHT), LinkError::InvalidCode),
            (guest("forgotten", "someone", RIGHT), LinkError::InvalidCode),
            (
                guest("valid", "someone", "1234567"),
                LinkError::Invalid(vec![AccountField::Password]),
            ),
        ] {
            assert_eq!(service.register(registration).await, Err(expected));
        }
        assert!(locked(&store.registered).is_empty());

        // The name from the browser does not count, not even a wrong one.
        assert_eq!(service.register(guest("valid", "x", RIGHT)).await, Ok(()));
        let account = locked(&store.registered).pop().unwrap();
        assert_eq!(account.username, "max.mustermann");
        assert_eq!(account.email, "max@example.test");

        for (answer, expected) in [
            (Ok(None), LinkError::InvalidCode),
            (Err(StoreError::Duplicate), LinkError::UsernameTaken),
            (Err(StoreError::OutcomeUnknown), LinkError::Unavailable),
        ] {
            locked(&store.created).push_back(answer);
            let refused = service.register(guest("valid", "", RIGHT)).await;
            assert_eq!(refused, Err(expected));
        }
    });
}

#[test]
fn one_invitation_cannot_keep_the_password_threads_busy() {
    let store = Arc::new(FakeStore::default());
    run(async {
        let service = service(&store).await;
        // What is refused without a hash does not count.
        for _ in 0..REGISTRATIONS.0 + 2 {
            for (code, password) in [("valid", "short"), ("other", RIGHT)] {
                assert!(service.register(guest(code, "", password)).await.is_err());
            }
        }
        // Hashing is slow, so all attempts but one are taken directly.
        let invitation = store.link("valid").await.unwrap().unwrap().id;
        for _ in 1..REGISTRATIONS.0 {
            let taken = locked(&service.0.registrations).take(invitation, Instant::now());
            assert_eq!(taken, Ok(()));
        }
        assert_eq!(service.register(guest("valid", "", RIGHT)).await, Ok(()));
        let refused = service.register(guest("valid", "", RIGHT)).await;
        assert!(
            matches!(refused, Err(LinkError::TooManyAttempts { .. })),
            "{refused:?}"
        );
    });
}

#[test]
fn an_administrator_makes_a_link_for_the_password_of_somebody_else() {
    let store = Arc::new(FakeStore::default());
    let other = UserId::parse("10000000-0000-0000-0000-000000000002").unwrap();
    let by = |account| Actor {
        account,
        address: HOME.into(),
    };
    run(async {
        let service = service(&store).await;
        for account in [Some(user()), None] {
            let refused = service.make_password_link(user(), by(account)).await;
            assert_eq!(refused, Err(PasswordLinkError::OwnAccount));
        }
        assert!(locked(&store.tokens).is_empty());
        let made = service.make_password_link(user(), by(Some(other))).await;
        let made = made.unwrap();
        let (code, lifetime) = locked(&store.tokens).pop().unwrap();
        assert_eq!((code.len(), lifetime), (64, 86_400));
        let link = format!("https://app.example.test/auth/reset#code={code}");
        assert_eq!(made.address, link);
    });
}

#[test]
fn a_link_sets_a_password_that_follows_the_rules() {
    let store = Arc::new(FakeStore::default());
    let new = |code: &str, password: &str| NewPassword {
        code: TypedPassword(code.into()),
        password: TypedPassword(password.into()),
        address: HOME.into(),
    };
    run(async {
        let service = service(&store).await;
        let short = LinkError::Invalid(vec![AccountField::Password]);
        for (code, password, expected) in [
            ("other", RIGHT, LinkError::InvalidCode),
            ("valid", RIGHT, LinkError::InvalidCode),
            ("forgotten", "1234567", short),
        ] {
            let refused = service.set_password(new(code, password)).await;
            assert_eq!(refused, Err(expected), "{code}");
        }
        assert_eq!(service.set_password(new("forgotten", RIGHT)).await, Ok(()));
        // Somebody else was faster.
        locked(&store.created).push_back(Ok(None));
        let refused = service.set_password(new("forgotten", RIGHT)).await;
        assert_eq!(refused, Err(LinkError::InvalidCode));
    });
}
