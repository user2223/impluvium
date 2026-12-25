// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Signing in and out, the setup, the current account and its password, and what administrators do
//! with other accounts, over HTTP.

use std::net::IpAddr;
use std::sync::Mutex;

use server_domain::ports::StoreError;
use server_domain::ports::accounts::{
    AccountEntry, AccountField, AccountProfile, Accounts, Actor, InstanceSettings, ManageError,
    PasswordChange, PasswordChangeError, SessionKey, SetupAttempt, SetupError, SignInAttempt,
    SignInError, StartedSession, StoredSession,
};
use server_domain::ports::purge::{DependentGame, PurgeImpact, PurgePreview, PurgeToken};
use server_domain::record_id::{GameId, UserId};

use super::*;

const USER: &str = "10000000-0000-0000-0000-000000000001";
const OTHER: &str = "10000000-0000-0000-0000-000000000002";
const TOKEN: &str = "0123456789abcdef";

fn user() -> UserId {
    UserId::parse(USER).unwrap()
}

/// Answers sign-ins and setups with what a test puts there and remembers what
/// arrived.
struct FakeAccounts {
    sign_in: Result<StartedSession, SignInError>,
    set_up: Result<StartedSession, SetupError>,
    change: Result<StartedSession, PasswordChangeError>,
    sign_out: Result<(), StoreError>,
    manage: Result<(), ManageError>,
    preview: Result<PurgePreview, ManageError>,
    seen: Mutex<Vec<String>>,
}

impl Default for FakeAccounts {
    fn default() -> Self {
        let session = StartedSession {
            user: user(),
            token: TOKEN.into(),
            lifetime_secs: 60,
        };
        Self {
            sign_in: Ok(session.clone()),
            set_up: Ok(session.clone()),
            change: Ok(session),
            sign_out: Ok(()),
            manage: Ok(()),
            preview: Err(ManageError::Unavailable),
            seen: Mutex::default(),
        }
    }
}

impl FakeAccounts {
    fn see(&self, text: String) {
        self.seen.lock().unwrap().push(text);
    }

    fn see_managed(&self, action: &str, account: UserId, by: Actor) {
        let session = (user(), SessionKey::new([7; 32]));
        assert_eq!(by.session, Some(session));
        assert_eq!(by.address, IpAddr::from([192, 0, 2, 1]));
        self.see(format!("{action} {account}"));
    }
}

impl Accounts for FakeAccounts {
    fn external_address(&self) -> &str {
        ORIGIN
    }

    fn setup_required(&self) -> bool {
        true
    }

    fn set_up(&self, attempt: SetupAttempt) -> BoxFuture<'_, Result<StartedSession, SetupError>> {
        self.see(format!(
            "{} {} {} {}",
            attempt.code.0, attempt.account.username, attempt.password.0, attempt.address
        ));
        Box::pin(async { self.set_up.clone() })
    }

    fn sign_in(
        &self,
        attempt: SignInAttempt,
    ) -> BoxFuture<'_, Result<StartedSession, SignInError>> {
        assert_eq!(attempt.address, IpAddr::from([192, 0, 2, 1]));
        assert!(!attempt.is_proxy);
        self.see(format!(
            "{} {} {} {}",
            attempt.username,
            attempt.password.0,
            attempt.remember,
            attempt.previous.is_some()
        ));
        Box::pin(async { self.sign_in.clone() })
    }

    fn change_password(
        &self,
        change: PasswordChange,
    ) -> BoxFuture<'_, Result<StartedSession, PasswordChangeError>> {
        assert_eq!(
            (change.user, change.session),
            (user(), SessionKey::new([7; 32]))
        );
        assert_eq!(change.address, IpAddr::from([192, 0, 2, 1]));
        self.see(format!("{} {}", change.current.0, change.new.0));
        Box::pin(async { self.change.clone() })
    }

    fn sign_out(&self, session: SessionKey) -> BoxFuture<'_, Result<(), StoreError>> {
        assert_eq!(session, SessionKey::new([7; 32]));
        self.see("out".into());
        Box::pin(async { self.sign_out })
    }

    fn profile(&self, id: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>> {
        assert_eq!(id, user());
        Box::pin(async move {
            Ok(Some(AccountProfile {
                id,
                username: "example".into(),
                email: "example@example.test".into(),
                display_name: "Example".into(),
                role: Role::Admin,
                avatar: None,
            }))
        })
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<AccountEntry>, StoreError>> {
        Box::pin(async {
            let profile = self.profile(user()).await?.expect("the account");
            let other = AccountProfile {
                role: Role::User,
                ..profile.clone()
            };
            Ok(vec![
                AccountEntry {
                    profile,
                    disabled: false,
                    has_password: true,
                },
                AccountEntry {
                    profile: other,
                    disabled: true,
                    has_password: false,
                },
            ])
        })
    }

    fn disable(&self, user: UserId, by: Actor) -> BoxFuture<'_, Result<(), ManageError>> {
        self.see_managed("disable", user, by);
        Box::pin(async { self.manage })
    }

    fn enable(&self, user: UserId, by: Actor) -> BoxFuture<'_, Result<(), ManageError>> {
        self.see_managed("enable", user, by);
        Box::pin(async { self.manage })
    }

    fn preview_deletion(
        &self,
        user: UserId,
        by: Actor,
    ) -> BoxFuture<'_, Result<PurgePreview, ManageError>> {
        self.see_managed("preview", user, by);
        Box::pin(async { self.preview.clone() })
    }

    fn delete(
        &self,
        user: UserId,
        confirmation: PurgeToken,
        by: Actor,
    ) -> BoxFuture<'_, Result<(), ManageError>> {
        self.see_managed(&format!("delete {}", confirmation.secret()), user, by);
        Box::pin(async { self.manage })
    }

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        Box::pin(async {
            Ok(InstanceSettings {
                name: "Example".into(),
                logo: None,
                show_game_panel_text_decoration: true,
            })
        })
    }
}

/// One real session under `mine`, the same after a while under `older`, and `down` for a database
/// that is away.
struct Sessions;

impl CredentialPort for Sessions {
    fn resolve<'a>(
        &'a self,
        credential: &'a Credential,
    ) -> BoxFuture<'a, Result<Principal, CredentialError>> {
        let mine = |login_age_secs| {
            Principal::Session(Session::browser(StoredSession {
                key: SessionKey::new([7; 32]),
                user: user(),
                role: Role::Admin,
                login_age_secs,
            }))
        };
        let answer = match credential.secret() {
            "mine" => Ok(mine(5)),
            "older" => Ok(mine(601)),
            "pending" => Ok(session(Role::Admin, SessionStage::MfaPending)),
            "down" => Err(CredentialError::Unavailable),
            _ => Err(CredentialError::Unknown),
        };
        Box::pin(async move { answer })
    }
}

fn app(accounts: &Arc<FakeAccounts>) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(Sessions),
    );
    let registry = built_with(&Services {
        accounts: Arc::clone(accounts) as Arc<dyn Accounts>,
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default()).into_router()
}

fn post(app: &Router, path: &str, credential: Option<&str>, body: &str) -> Reply {
    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header("origin", ORIGIN);
    if let Some(value) = credential {
        builder = builder.header("cookie", cookie(value).1);
    }
    let body = if body.is_empty() {
        Body::empty()
    } else {
        builder = builder.header("content-type", "application/json");
        Body::from(body.to_owned())
    };
    receive(app, builder.body(body).unwrap())
}

fn json(reply: &Reply) -> serde_json::Value {
    serde_json::from_slice(&reply.body).unwrap()
}

fn set_cookie(reply: &Reply) -> Option<&str> {
    let mut values = reply.headers.get_all("set-cookie").iter();
    let value = values.next().map(|value| value.to_str().unwrap());
    assert!(values.next().is_none());
    value
}

const SIGN_IN: &str = "/api/v1/auth/signin/simple";
const SIGN_OUT: &str = "/api/v1/auth/signout";
const SETUP: &str = "/api/v1/setup";
const PASSWORD: &str = "/api/v1/user/password";

#[test]
fn a_sign_in_hands_over_the_cookie_and_the_session_it_replaces() {
    let accounts = Arc::new(FakeAccounts::default());
    let app = app(&accounts);
    let body = r#"{"username":"example","password":"secret pass","rememberMe":true}"#;
    let reply = post(&app, SIGN_IN, None, body);
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        json(&reply),
        serde_json::json!({ "result": "signin", "userId": USER })
    );
    let cookie = set_cookie(&reply).unwrap();
    assert!(
        cookie.starts_with(&format!("{SESSION}={TOKEN}; Max-Age=60; ")),
        "{cookie}"
    );
    assert_eq!(cache_control(&reply), Some("no-store"));
    let body = r#"{"username":"example","password":"secret pass"}"#;
    post(&app, SIGN_IN, Some("mine"), body);
    assert_eq!(
        *accounts.seen.lock().unwrap(),
        [
            "example secret pass true false",
            "example secret pass false true"
        ]
    );
}

#[test]
fn a_failed_sign_in_says_why_and_sets_no_cookie() {
    for (error, status, code) in [
        (
            SignInError::WrongPassword,
            401,
            "invalid_username_or_password",
        ),
        (SignInError::Disabled, 403, "account_disabled"),
        (SignInError::SecondFactor, 403, "second_factor_unavailable"),
        (
            SignInError::TooManyAttempts {
                retry_after_secs: 90,
            },
            429,
            "too_many_attempts",
        ),
        (SignInError::Unavailable, 503, "not_ready"),
    ] {
        let accounts = Arc::new(FakeAccounts {
            sign_in: Err(error),
            ..FakeAccounts::default()
        });
        let reply = post(
            &app(&accounts),
            SIGN_IN,
            None,
            r#"{"username":"example","password":"secret pass"}"#,
        );
        assert_eq!(
            (reply.status.as_u16(), reply.code().as_str()),
            (status, code)
        );
        assert_eq!(set_cookie(&reply), None);
        let wait = reply.headers.get("retry-after");
        assert_eq!(
            wait.map(|value| value.to_str().unwrap()),
            (status == 429).then_some("90")
        );
    }
}

#[test]
fn a_password_change_needs_a_browser_session_and_brings_a_new_cookie() {
    let accounts = Arc::new(FakeAccounts::default());
    let app_with_store = app(&accounts);
    let body = r#"{"currentPassword":"old pass","newPassword":"new pass"}"#;
    let reply = post(&app_with_store, PASSWORD, Some("mine"), body);
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(set_cookie(&reply).unwrap().contains(TOKEN));
    for (credential, status) in [(None, 401), (Some("gone"), 401), (Some("pending"), 403)] {
        let reply = post(&app_with_store, PASSWORD, credential, body);
        assert_eq!(reply.status.as_u16(), status, "{credential:?}");
    }
    assert_eq!(*accounts.seen.lock().unwrap(), ["old pass new pass"]);

    let wait = PasswordChangeError::TooManyAttempts {
        retry_after_secs: 90,
    };
    for (error, status, code, field) in [
        (
            PasswordChangeError::WrongPassword,
            400,
            "invalid_request_body",
            Some(("currentPassword", "wrong")),
        ),
        (
            PasswordChangeError::TooShort,
            400,
            "invalid_request_body",
            Some(("newPassword", "too_short")),
        ),
        (wait, 429, "too_many_attempts", None),
        (
            PasswordChangeError::SessionEnded,
            401,
            "unauthenticated",
            None,
        ),
        (
            PasswordChangeError::OutcomeUnknown,
            500,
            "internal_error",
            None,
        ),
        (PasswordChangeError::Unavailable, 503, "not_ready", None),
    ] {
        let accounts = Arc::new(FakeAccounts {
            change: Err(error),
            ..FakeAccounts::default()
        });
        let reply = post(&app(&accounts), PASSWORD, Some("mine"), body);
        assert_eq!(
            (reply.status.as_u16(), reply.code().as_str()),
            (status, code)
        );
        assert_eq!(set_cookie(&reply), None);
        let named = &json(&reply)["fields"][0];
        let expected = field.map_or(
            serde_json::Value::Null,
            |(field, code)| serde_json::json!({ "field": field, "code": code }),
        );
        assert_eq!(*named, expected);
    }
}

#[test]
fn a_sign_out_removes_the_cookie_only_when_the_session_has_ended() {
    let accounts = Arc::new(FakeAccounts::default());
    let app_with_store = app(&accounts);
    for (credential, seen) in [(Some("mine"), 1), (Some("gone"), 1), (None, 1)] {
        let reply = post(&app_with_store, SIGN_OUT, credential, "");
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{credential:?}");
        let cookie = set_cookie(&reply).unwrap();
        assert!(cookie.starts_with(&format!("{SESSION}=; Max-Age=0; ")));
        assert_eq!(accounts.seen.lock().unwrap().len(), seen);
    }

    let accounts = Arc::new(FakeAccounts {
        sign_out: Err(StoreError::Unavailable),
        ..FakeAccounts::default()
    });
    let reply = post(&app(&accounts), SIGN_OUT, Some("mine"), "");
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(set_cookie(&reply), None);
}

#[test]
fn an_unreadable_session_does_not_look_like_nobody() {
    let app = app(&Arc::new(FakeAccounts::default()));
    for (method, path) in [
        ("GET", "/api/v1/user"),
        ("GET", "/api/v1/settings"),
        ("POST", SIGN_OUT),
    ] {
        let reply = call(&app, method, path, Some(cookie("down")));
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(set_cookie(&reply), None);
    }
}

#[test]
fn the_current_user_is_the_account_of_the_session_or_nobody() {
    let app = app(&Arc::new(FakeAccounts::default()));
    let reply = call(&app, "GET", "/api/v1/user", Some(cookie("mine")));
    assert_eq!(
        json(&reply),
        serde_json::json!({
            "admin": true, "displayName": "Example", "email": "example@example.test",
            "enabled": true, "id": USER, "profilePictureObjectId": null, "username": "example",
        })
    );
    for credential in [None, Some(cookie("pending")), Some(cookie("gone"))] {
        let reply = call(&app, "GET", "/api/v1/user", credential);
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(json(&reply), serde_json::Value::Null);
    }
}

#[test]
fn the_setup_creates_the_first_administrator_and_signs_in() {
    let accounts = Arc::new(FakeAccounts::default());
    let body = r#"{"code":"c0de","username":"example","email":"example@example.test",
        "displayName":"Example","password":"secret pass"}"#;
    let reply = post(&app(&accounts), SETUP, None, body);
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(set_cookie(&reply).unwrap().contains(TOKEN));
    assert_eq!(
        *accounts.seen.lock().unwrap(),
        ["c0de example secret pass 192.0.2.1"]
    );

    let invalid = SetupError::Invalid(vec![AccountField::Username, AccountField::Password]);
    for (error, status, code) in [
        (SetupError::Finished, 409, "setup_finished"),
        (SetupError::WrongCode, 403, "invalid_setup_code"),
        (SetupError::UsernameTaken, 409, "username_taken"),
        (invalid, 400, "invalid_request_body"),
        (SetupError::Unavailable, 503, "not_ready"),
    ] {
        let accounts = Arc::new(FakeAccounts {
            set_up: Err(error),
            ..FakeAccounts::default()
        });
        let reply = post(&app(&accounts), SETUP, None, body);
        assert_eq!(
            (reply.status.as_u16(), reply.code().as_str()),
            (status, code)
        );
        assert_eq!(set_cookie(&reply), None);
        if status == 400 {
            assert_eq!(
                json(&reply)["fields"],
                serde_json::json!([
                    { "field": "username", "code": "too_short" },
                    { "field": "password", "code": "too_short" },
                ])
            );
        }
    }
}

#[test]
fn the_sign_in_page_learns_about_the_server_and_the_setup() {
    let app = app(&Arc::new(FakeAccounts::default()));
    let auth = call(&app, "GET", "/api/v1/auth", None);
    assert_eq!(
        json(&auth),
        serde_json::json!({ "enabledAuthProviders": ["Simple"], "setupRequired": true })
    );
    let server = json(&call(&app, "GET", "/api/v1", None));
    assert_eq!(server["external"], ORIGIN);
    assert_eq!(server["serverName"], "Example");
    assert_eq!(server["mLogoObjectId"], serde_json::Value::Null);
}

#[test]
fn settings_show_what_every_account_may_know() {
    let app = app(&Arc::new(FakeAccounts::default()));
    let reply = call(&app, "GET", "/api/v1/settings", Some(cookie("mine")));
    assert_eq!(
        json(&reply),
        serde_json::json!({
            "generalSettings": { "serverName": "Example", "mLogoObjectId": null },
            "store": { "showGamePanelTextDecoration": true },
        })
    );
}

#[test]
fn the_administration_lists_all_accounts() {
    let app = app(&Arc::new(FakeAccounts::default()));
    let reply = send(&app, "GET", "/api/v1/admin/users", &[cookie("mine")]);
    assert_eq!(reply.status, StatusCode::OK);
    let account = |admin: bool| {
        serde_json::json!({
            "id": USER, "username": "example", "email": "example@example.test",
            "displayName": "Example", "profilePictureObjectId": null, "admin": admin,
            "enabled": admin, "authMecs": if admin { vec![serde_json::json!({ "mec": "Simple" })] } else { vec![] },
        })
    };
    assert_eq!(
        json(&reply),
        serde_json::json!([account(true), account(false)])
    );
}

/// The routes for the account of somebody else, and whether they need a recent sign-in.
const MANAGING: [(&str, &str, bool); 4] = [
    ("POST", "disable", false),
    ("POST", "enable", true),
    ("GET", "purge-impact", true),
    ("POST", "purge", true),
];

fn manage(app: &Router, method: &str, action: &str, id: &str, credential: Credentials) -> Reply {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("/api/v1/admin/users/{id}/{action}"))
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header("origin", ORIGIN);
    if let Some((name, value)) = credential {
        builder = builder.header(name, value);
    }
    let body = if action == "purge" {
        builder = builder.header("content-type", "application/json");
        Body::from(r#"{"impactToken":"t0ken"}"#)
    } else {
        Body::empty()
    };
    receive(app, builder.body(body).unwrap())
}

type Credentials = Option<(&'static str, String)>;

fn ready() -> PurgePreview {
    PurgePreview::Ready {
        impact: PurgeImpact {
            users: 1,
            save_slots: 2,
            save_revisions: u64::from(u32::MAX) + 1,
            playtime_seconds: u64::MAX,
            ..PurgeImpact::default()
        },
        token: PurgeToken::new("t0ken".into()),
        expires_at: 1_767_323_046_000_000,
    }
}

#[test]
fn an_administrator_manages_the_account_of_somebody_else() {
    let accounts = Arc::new(FakeAccounts {
        preview: Ok(ready()),
        ..FakeAccounts::default()
    });
    let app = app(&accounts);
    for (method, action, _) in MANAGING {
        let reply = manage(&app, method, action, OTHER, Some(cookie("mine")));
        if action == "purge-impact" {
            assert_eq!(reply.status, StatusCode::OK);
            assert_eq!(
                json(&reply),
                serde_json::json!({
                    "status": "ready",
                    "impact": {
                        "games": 0, "versions": 0, "users": 1, "saveSlots": 2,
                        "saveRevisions": u32::MAX, "playtimeSeconds": "18446744073709551615",
                        "screenshots": 0, "collections": 0, "devices": 0,
                    },
                    "impactToken": "t0ken",
                    "expiresAt": "2026-01-02T03:04:06.000Z",
                })
            );
        } else {
            assert_eq!(reply.status, StatusCode::NO_CONTENT, "{action}");
        }
        let unknown = manage(&app, method, action, "somebody", Some(cookie("mine")));
        assert_eq!(unknown.status, StatusCode::NOT_FOUND, "{action}");
    }
    assert_eq!(
        *accounts.seen.lock().unwrap(),
        ["disable", "enable", "preview", "delete t0ken"].map(|what| format!("{what} {OTHER}"))
    );
}

#[test]
fn an_older_sign_in_only_locks_somebody_out() {
    let accounts = Arc::new(FakeAccounts::default());
    let app = app(&accounts);
    for (method, action, needs_recent) in MANAGING {
        let older = manage(&app, method, action, OTHER, Some(cookie("older")));
        let expected = if needs_recent { 403 } else { 204 };
        assert_eq!(older.status.as_u16(), expected, "{action}");
        let nobody = manage(&app, method, action, OTHER, None);
        assert_eq!(nobody.status, StatusCode::UNAUTHORIZED, "{action}");
        let pending = manage(&app, method, action, OTHER, Some(cookie("pending")));
        assert_eq!(pending.status, StatusCode::FORBIDDEN, "{action}");
    }
    assert_eq!(accounts.seen.lock().unwrap().len(), 1);

    // Tokens and users, with the credentials of the other tests.
    let router = router();
    for credential in [
        bearer("tok-admin"),
        bearer("tok-user-delete"),
        cookie("user"),
    ] {
        for (method, action, _) in MANAGING {
            let reply = manage(&router, method, action, OTHER, Some(credential.clone()));
            assert_eq!(
                reply.status,
                StatusCode::FORBIDDEN,
                "{action} {credential:?}"
            );
        }
    }
}

#[test]
fn a_refusal_says_what_stands_in_the_way() {
    for (refusal, status, code) in [
        (ManageError::NoAccount, 404, "not_found"),
        (ManageError::OwnAccount, 409, "own_account"),
        (ManageError::SessionEnded, 401, "unauthenticated"),
        (ManageError::InvalidToken, 409, "purge_token_invalid"),
        (ManageError::Changed, 409, "purge_impact_changed"),
        (ManageError::Unavailable, 503, "not_ready"),
    ] {
        let app = app(&Arc::new(FakeAccounts {
            manage: Err(refusal),
            preview: Err(refusal),
            ..FakeAccounts::default()
        }));
        for (method, action, _) in MANAGING {
            let reply = manage(&app, method, action, OTHER, Some(cookie("mine")));
            let got = (reply.status.as_u16(), reply.code());
            assert_eq!(got, (status, code.to_owned()), "{action}");
        }
    }
    for (preview, status, code) in [
        (PurgePreview::NotFound, 404, "not_found"),
        (PurgePreview::NotArchived, 409, "not_archived"),
    ] {
        let app = app(&Arc::new(FakeAccounts {
            preview: Ok(preview),
            ..FakeAccounts::default()
        }));
        let reply = manage(&app, "GET", "purge-impact", OTHER, Some(cookie("mine")));
        let got = (reply.status.as_u16(), reply.code());
        assert_eq!(got, (status, code.to_owned()));
    }
    let used = PurgePreview::InUse(vec![DependentGame {
        id: GameId::parse(OTHER).unwrap(),
        name: "Example".into(),
    }]);
    let app = app(&Arc::new(FakeAccounts {
        preview: Ok(used),
        ..FakeAccounts::default()
    }));
    let reply = manage(&app, "GET", "purge-impact", OTHER, Some(cookie("mine")));
    let games = serde_json::json!([{ "id": OTHER, "name": "Example" }]);
    let expected = serde_json::json!({ "status": "in_use", "games": games });
    assert_eq!(json(&reply), expected);
}
