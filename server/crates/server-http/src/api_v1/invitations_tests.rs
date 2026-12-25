// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invitations and links for a new password over HTTP.

use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use server_api_types::time::Timestamp;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{AccountField, Actor, TypedPassword};
use server_domain::ports::invitations::{
    InvitationTerms, Invitations, InviteError, LinkError, LinkPurpose, NewLink, NewPassword,
    OpenLink, PasswordLinkError, Registration,
};
use server_domain::record_id::{InvitationId, UserId};

use super::*;

const INVITATIONS: &str = "/api/v1/admin/auth/invitation";
const LINK: &str = "/api/v1/auth/link";
const REGISTER: &str = "/api/v1/auth/link/account";
const SET_PASSWORD: &str = "/api/v1/auth/link/password";
const INVITATION: &str = "70000000-0000-0000-0000-000000000001";

fn terms() -> InvitationTerms {
    InvitationTerms {
        role: Role::Admin,
        username: Some("max.mustermann".into()),
        email: None,
    }
}

fn new_password() -> LinkPurpose {
    LinkPurpose::NewPassword {
        user: UserId::parse(ID).unwrap(),
        username: "anna.b".into(),
    }
}

fn open(purpose: LinkPurpose) -> OpenLink {
    OpenLink {
        id: InvitationId::parse(INVITATION).unwrap(),
        purpose,
        created: 1_767_323_045_678_901,
        expires: 1_767_323_046_000_000,
    }
}

/// Answers with what a test puts there and remembers what arrived.
#[derive(Default)]
struct FakeInvitations {
    refusal: Option<InviteError>,
    password_link: Option<PasswordLinkError>,
    used: Option<LinkError>,
    asked: Mutex<Vec<(InvitationTerms, u32, Actor)>>,
    seen: Mutex<Vec<String>>,
}

impl Invitations for FakeInvitations {
    fn invite(
        &self,
        terms: InvitationTerms,
        lifetime_secs: u32,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewLink, InviteError>> {
        let answer = self.refusal.clone().map_or_else(
            || {
                Ok(NewLink {
                    link: open(LinkPurpose::NewAccount(terms.clone())),
                    address: "https://app.example.test/auth/register#code=c0de".into(),
                })
            },
            Err,
        );
        self.asked.lock().unwrap().push((terms, lifetime_secs, by));
        Box::pin(async move { answer })
    }

    fn make_password_link(
        &self,
        user: UserId,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewLink, PasswordLinkError>> {
        assert_eq!(user.to_string(), ID);
        assert_eq!(by.address, IpAddr::from([192, 0, 2, 1]));
        let made = NewLink {
            link: open(new_password()),
            address: "https://app.example.test/auth/reset#code=c0de".into(),
        };
        let answer = self.password_link.map_or(Ok(made), Err);
        Box::pin(async move { answer })
    }

    fn open_links(&self) -> BoxFuture<'_, Result<Vec<OpenLink>, StoreError>> {
        let links = [LinkPurpose::NewAccount(terms()), new_password()];
        Box::pin(async { Ok(links.map(open).to_vec()) })
    }

    fn remove_link(&self, id: InvitationId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        assert_eq!(by.address, IpAddr::from([192, 0, 2, 1]));
        Box::pin(async move { Ok(id.to_string() == INVITATION) })
    }

    fn purpose(
        &self,
        code: TypedPassword,
    ) -> BoxFuture<'_, Result<Option<LinkPurpose>, StoreError>> {
        let purpose = match code.0.as_str() {
            "c0de" => Some(LinkPurpose::NewAccount(terms())),
            "forgotten" => Some(new_password()),
            _ => None,
        };
        Box::pin(async move { Ok(purpose) })
    }

    fn register(&self, registration: Registration) -> BoxFuture<'_, Result<(), LinkError>> {
        let Registration {
            code,
            account,
            password,
            address,
        } = registration;
        self.seen.lock().unwrap().push(format!(
            "{} {} {} {} {} {address}",
            code.0, account.username, account.email, account.display_name, password.0
        ));
        let answer = self.used.clone().map_or(Ok(()), Err);
        Box::pin(async move { answer })
    }

    fn set_password(&self, new: NewPassword) -> BoxFuture<'_, Result<(), LinkError>> {
        let seen = format!("{} {} {}", new.code.0, new.password.0, new.address);
        self.seen.lock().unwrap().push(seen);
        let answer = self.used.clone().map_or(Ok(()), Err);
        Box::pin(async move { answer })
    }
}

fn app(invitations: &Arc<FakeInvitations>) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(table()),
    );
    let registry = built_with(&Services {
        invitations: Arc::clone(invitations) as Arc<dyn Invitations>,
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default()).into_router()
}

fn ask(
    app: &Router,
    method: &str,
    path: &str,
    credential: Option<(&str, String)>,
    body: &Value,
) -> (u16, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header("origin", ORIGIN)
        .header("content-type", "application/json");
    if let Some((name, value)) = credential {
        request = request.header(name, value);
    }
    let reply = receive(app, request.body(Body::from(body.to_string())).unwrap());
    assert_eq!(cache_control(&reply), Some("no-store"));
    let body = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
    (reply.status.as_u16(), body)
}

/// A time from now on, as the web interface sends it.
fn in_seconds(seconds: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let millis = i64::try_from(now.as_millis()).unwrap() + seconds * 1000;
    Timestamp::from_unix_millis(millis).unwrap().to_string()
}

#[test]
fn an_administrator_makes_an_invitation_and_sees_its_link_once() {
    let invitations = Arc::new(FakeInvitations::default());
    let app = app(&invitations);
    let listed = json!({
        "id": INVITATION, "kind": "invitation", "isAdmin": true, "username": "max.mustermann", "email": null,
        "created": "2026-01-02T03:04:05.678Z", "expires": "2026-01-02T03:04:06.000Z",
    });
    let body = json!({
        "username": "max.mustermann", "isAdmin": true, "expires": in_seconds(3600),
    });
    let made = ask(&app, "POST", INVITATIONS, Some(cookie("admin")), &body);
    let link = "https://app.example.test/auth/register#code=c0de";
    assert_eq!(made, (200, json!({ "invitation": listed, "link": link })));
    let (asked, lifetime, by) = invitations.asked.lock().unwrap().remove(0);
    assert_eq!(asked, terms());
    assert!((3590..=3600).contains(&lifetime), "{lifetime}");
    assert_eq!(by.address, IpAddr::from([192, 0, 2, 1]));

    let list = ask(&app, "GET", INVITATIONS, Some(cookie("admin")), &json!({}));
    let password = json!({
        "id": INVITATION, "kind": "password", "isAdmin": false, "username": "anna.b", "email": null,
        "created": "2026-01-02T03:04:05.678Z", "expires": "2026-01-02T03:04:06.000Z",
    });
    assert_eq!(list, (200, json!([listed, password])));

    // Without a choice the new account is an ordinary one.
    let body = json!({ "expires": in_seconds(60) });
    let made = ask(&app, "POST", INVITATIONS, Some(cookie("admin")), &body);
    assert_eq!(made.0, 200);
    let asked = invitations.asked.lock().unwrap().remove(0).0;
    assert_eq!(
        (asked.role, asked.username, asked.email),
        (Role::User, None, None)
    );
}

#[test]
fn only_an_administrator_who_signed_in_a_moment_ago_makes_invitations() {
    let invitations = Arc::new(FakeInvitations::default());
    let app = app(&invitations);
    let body = json!({ "expires": in_seconds(60) });
    for credential in [cookie("old-admin"), bearer("tok-admin"), cookie("user")] {
        let refused = ask(&app, "POST", INVITATIONS, Some(credential), &body);
        assert_eq!((refused.0, &refused.1["code"]), (403, &json!("forbidden")));
    }
    assert_eq!(ask(&app, "POST", INVITATIONS, None, &body).0, 401);
    assert!(invitations.asked.lock().unwrap().is_empty());

    for (caller, recent) in [("admin", true), ("old-admin", false), ("old", false)] {
        let path = "/api/v1/user/superlevel";
        let answer = ask(&app, "GET", path, Some(cookie(caller)), &json!({}));
        assert_eq!(answer, (200, json!(recent)), "{caller}");
    }
}

#[test]
fn an_invitation_that_nobody_could_use_is_refused() {
    let past = json!({ "expires": in_seconds(-1) });
    for (refusal, body, status, code, fields) in [
        (
            None,
            &past,
            400,
            "invalid_request_body",
            json!([{ "field": "expires", "code": "past" }]),
        ),
        (
            Some(InviteError::Invalid(vec![
                AccountField::Username,
                AccountField::Email,
            ])),
            &json!({ "expires": in_seconds(60) }),
            400,
            "invalid_request_body",
            json!([
                { "field": "username", "code": "too_short" }, { "field": "email", "code": "invalid" },
            ]),
        ),
        (
            Some(InviteError::UsernameTaken),
            &json!({ "expires": in_seconds(60) }),
            409,
            "username_taken",
            Value::Null,
        ),
        (
            Some(InviteError::Unavailable),
            &json!({ "expires": in_seconds(60) }),
            503,
            "not_ready",
            Value::Null,
        ),
    ] {
        let app = app(&Arc::new(FakeInvitations {
            refusal,
            ..FakeInvitations::default()
        }));
        let (got, answer) = ask(&app, "POST", INVITATIONS, Some(cookie("admin")), body);
        assert_eq!(
            (got, &answer["code"], &answer["fields"]),
            (status, &json!(code), &fields)
        );
    }
}

#[test]
fn an_invitation_is_removed_by_its_id_also_with_a_token() {
    let app = app(&Arc::new(FakeInvitations::default()));
    for (credential, id, status) in [
        (cookie("old-admin"), INVITATION, 200),
        (bearer("tok-admin"), INVITATION, 200),
        (cookie("admin"), "70000000-0000-0000-0000-000000000002", 404),
        (cookie("admin"), "something else", 404),
        (cookie("user"), INVITATION, 403),
    ] {
        let answer = ask(
            &app,
            "DELETE",
            INVITATIONS,
            Some(credential),
            &json!({ "id": id }),
        );
        assert_eq!(answer.0, status, "{id}");
    }
}

#[test]
fn a_code_shows_what_is_decided_and_creates_an_account() {
    let invitations = Arc::new(FakeInvitations::default());
    let router = app(&invitations);
    let shown = ask(&router, "POST", LINK, None, &json!({ "code": "c0de" }));
    let decided = json!({ "kind": "invitation", "username": "max.mustermann", "email": null });
    assert_eq!(shown, (200, decided));
    let (status, wrong) = ask(&router, "POST", LINK, None, &json!({ "code": "other" }));
    assert_eq!((status, &wrong["code"]), (400, &json!("invalid_invite")));

    let body = json!({
        "code": "c0de", "username": "someone", "email": "max@example.test",
        "displayName": "Max", "password": "a long password",
    });
    assert_eq!(
        ask(&router, "POST", REGISTER, None, &body),
        (204, Value::Null)
    );
    assert_eq!(
        *invitations.seen.lock().unwrap(),
        ["c0de someone max@example.test Max a long password 192.0.2.1"]
    );

    let password = json!({ "code": "forgotten", "password": "a new password" });
    let limited = LinkError::TooManyAttempts {
        retry_after_secs: 90,
    };
    for (error, status, code) in [
        (LinkError::InvalidCode, 400, "invalid_invite"),
        (
            LinkError::Invalid(vec![AccountField::Password]),
            400,
            "invalid_request_body",
        ),
        (LinkError::UsernameTaken, 409, "username_taken"),
        (limited, 429, "too_many_attempts"),
        (LinkError::Unavailable, 503, "not_ready"),
    ] {
        let app = app(&Arc::new(FakeInvitations {
            used: Some(error),
            ..FakeInvitations::default()
        }));
        for (path, body) in [(REGISTER, &body), (SET_PASSWORD, &password)] {
            let (got, answer) = ask(&app, "POST", path, None, body);
            assert_eq!((got, &answer["code"]), (status, &json!(code)), "{path}");
        }
    }
}

#[test]
fn a_link_for_a_new_password_is_made_for_somebody_else_and_shown_once() {
    let router = app(&Arc::new(FakeInvitations::default()));
    let path = format!("/api/v1/admin/users/{ID}/password-link");
    let made = ask(&router, "POST", &path, Some(cookie("admin")), &json!({}));
    let expected = json!({
        "link": "https://app.example.test/auth/reset#code=c0de", "expires": "2026-01-02T03:04:06.000Z",
    });
    assert_eq!(made, (200, expected));
    for credential in [cookie("old-admin"), bearer("tok-admin"), cookie("user")] {
        assert_eq!(
            ask(&router, "POST", &path, Some(credential), &json!({})).0,
            403
        );
    }

    for (refusal, status, code) in [
        (PasswordLinkError::NoAccount, 404, "not_found"),
        (PasswordLinkError::Disabled, 403, "account_disabled"),
        (PasswordLinkError::OwnAccount, 409, "own_account"),
        (PasswordLinkError::SessionEnded, 401, "unauthenticated"),
        (PasswordLinkError::Unavailable, 503, "not_ready"),
    ] {
        let app = app(&Arc::new(FakeInvitations {
            password_link: Some(refusal),
            ..FakeInvitations::default()
        }));
        let (got, answer) = ask(&app, "POST", &path, Some(cookie("admin")), &json!({}));
        assert_eq!((got, &answer["code"]), (status, &json!(code)));
    }
}

#[test]
fn a_link_for_a_new_password_names_the_account_and_sets_the_password() {
    let invitations = Arc::new(FakeInvitations::default());
    let app = app(&invitations);
    let shown = ask(&app, "POST", LINK, None, &json!({ "code": "forgotten" }));
    let info = json!({ "kind": "password", "username": "anna.b", "email": null });
    assert_eq!(shown, (200, info));
    let body = json!({ "code": "forgotten", "password": "a new password" });
    let set = ask(&app, "POST", SET_PASSWORD, None, &body);
    assert_eq!(set, (204, Value::Null));
    let seen = invitations.seen.lock().unwrap();
    assert_eq!(*seen, ["forgotten a new password 192.0.2.1"]);
}
