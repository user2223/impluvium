// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invitations and the list of accounts over HTTP.

use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use server_api_types::time::Timestamp;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{AccountField, TypedPassword};
use server_domain::ports::invitations::{
    Actor, InvitationTerms, Invitations, InviteError, NewInvitation, OpenInvitation, Registration,
    RegistrationError,
};
use server_domain::record_id::InvitationId;

use super::*;

const INVITATIONS: &str = "/api/v1/admin/auth/invitation";
const LINK: &str = "/api/v1/auth/link";
const REGISTER: &str = "/api/v1/auth/link/account";
const INVITATION: &str = "70000000-0000-0000-0000-000000000001";

fn terms() -> InvitationTerms {
    InvitationTerms {
        role: Role::Admin,
        username: Some("max.mustermann".into()),
        email: None,
    }
}

fn invitation(terms: InvitationTerms) -> OpenInvitation {
    OpenInvitation {
        id: InvitationId::parse(INVITATION).unwrap(),
        terms,
        created: 1_767_323_045_678_901,
        expires: 1_767_323_046_000_000,
    }
}

/// Answers with what a test puts there and remembers what arrived.
#[derive(Default)]
struct FakeInvitations {
    refusal: Option<InviteError>,
    registration: Option<RegistrationError>,
    asked: Mutex<Vec<(InvitationTerms, u32, Actor)>>,
    seen: Mutex<Vec<String>>,
}

impl Invitations for FakeInvitations {
    fn invite(
        &self,
        terms: InvitationTerms,
        lifetime_secs: u32,
        by: Actor,
    ) -> BoxFuture<'_, Result<NewInvitation, InviteError>> {
        let answer = self.refusal.clone().map_or_else(
            || {
                Ok(NewInvitation {
                    invitation: invitation(terms.clone()),
                    link: "https://app.example.test/auth/register#code=c0de".into(),
                })
            },
            Err,
        );
        self.asked.lock().unwrap().push((terms, lifetime_secs, by));
        Box::pin(async move { answer })
    }

    fn open_invitations(&self) -> BoxFuture<'_, Result<Vec<OpenInvitation>, StoreError>> {
        Box::pin(async { Ok(vec![invitation(terms())]) })
    }

    fn remove_invitation(
        &self,
        id: InvitationId,
        by: Actor,
    ) -> BoxFuture<'_, Result<bool, StoreError>> {
        assert_eq!(by.address, IpAddr::from([192, 0, 2, 1]));
        Box::pin(async move { Ok(id.to_string() == INVITATION) })
    }

    fn terms(
        &self,
        code: TypedPassword,
    ) -> BoxFuture<'_, Result<Option<InvitationTerms>, StoreError>> {
        Box::pin(async move { Ok((code.0 == "c0de").then(terms)) })
    }

    fn register(&self, registration: Registration) -> BoxFuture<'_, Result<(), RegistrationError>> {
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
        let answer = self.registration.clone().map_or(Ok(()), Err);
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
        "id": INVITATION, "isAdmin": true, "username": "max.mustermann", "email": null,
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
    assert_eq!(list, (200, json!([listed])));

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
    let decided = json!({ "username": "max.mustermann", "email": null });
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

    let limited = RegistrationError::TooManyAttempts {
        retry_after_secs: 90,
    };
    for (error, status, code) in [
        (RegistrationError::InvalidCode, 400, "invalid_invite"),
        (
            RegistrationError::Invalid(vec![AccountField::Password]),
            400,
            "invalid_request_body",
        ),
        (RegistrationError::UsernameTaken, 409, "username_taken"),
        (limited, 429, "too_many_attempts"),
        (RegistrationError::Unavailable, 503, "not_ready"),
    ] {
        let app = app(&Arc::new(FakeInvitations {
            registration: Some(error),
            ..FakeInvitations::default()
        }));
        let (got, answer) = ask(&app, "POST", REGISTER, None, &body);
        assert_eq!((got, &answer["code"]), (status, &json!(code)));
    }
}
