// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Links that administrators hand out: an invitation opens one account, on the
//! terms that it was made with, and a link for a new password sets one.

use server_db::domain::ports::accounts::{
    AccountEntry, AccountStore, NewAccount, NewSession, PasswordRecord, SessionCleanup, SessionKey,
    SessionStart,
};
use server_db::domain::ports::invitations::{
    InvitationStore, InvitationTerms, Invited, LinkPurpose, OpenLink, PasswordLink, RemovedLink,
};
use server_db::domain::principal::Role;
use server_db::domain::record_id::UserId;

use super::archive::switch;
use super::*;

const HASH: &str = "$argon2id$example";

fn terms(username: Option<&str>) -> InvitationTerms {
    InvitationTerms {
        role: Role::User,
        username: username.map(str::to_owned),
        email: None,
    }
}

fn account(username: &str) -> NewAccount {
    NewAccount {
        username: username.into(),
        email: "guest@example.test".into(),
        display_name: "Guest".into(),
    }
}

/// An instance with the administrator `Host`, who makes the links.
async fn with_host() -> TestDb {
    let test = TestDb::migrated().await;
    let session = NewSession {
        token: "host",
        lifetime_secs: 3600,
        replaces: None,
    };
    let host = test
        .db
        .create_first_administrator(&account("Host"), HASH, session)
        .await;
    assert!(host.expect("a setup").is_some());
    test
}

async fn host(test: &TestDb) -> SessionKey {
    let session = test.db.session("host").await.expect("a lookup");
    session.expect("the session of the host").key
}

async fn invite(test: &TestDb, terms: &InvitationTerms, code: &str) -> OpenLink {
    let made = test.db.invite(terms, code, 3600, host(test).await).await;
    match made.expect("an answer") {
        Invited::Added(link) => link,
        refused => panic!("no invitation: {refused:?}"),
    }
}

/// The accounts apart from the host.
async fn guests(test: &TestDb) -> Vec<AccountEntry> {
    let mut accounts = test.db.accounts().await.expect("the accounts");
    accounts.retain(|entry| entry.profile.username != "Host");
    accounts
}

async fn usernames(test: &TestDb) -> Vec<String> {
    let names = guests(test).await.into_iter();
    names.map(|entry| entry.profile.username).collect()
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_invitation_decides_what_it_fixes_and_is_used_up() {
    let test = with_host().await;
    let fixed = InvitationTerms {
        role: Role::Admin,
        username: Some("max.mustermann".into()),
        email: Some("max@example.test".into()),
    };
    let made = invite(&test, &fixed, "code").await;
    assert_eq!(made.purpose, LinkPurpose::NewAccount(fixed));
    assert_eq!(made.expires - made.created, 3_600_000_000);
    assert_eq!(test.db.link("code").await, Ok(Some(made)));
    assert_eq!(test.db.link("Code").await, Ok(None));

    let user = test
        .db
        .create_invited_account("code", &account("somebody"), HASH)
        .await
        .expect("an answer")
        .expect("an open invitation");
    let accounts = guests(&test).await;
    let [entry] = accounts.as_slice() else {
        panic!("one account: {accounts:?}");
    };
    assert_eq!(entry.profile.id, user);
    assert_eq!(entry.profile.username, "max.mustermann");
    assert_eq!(entry.profile.email, "max@example.test");
    assert_eq!(entry.profile.display_name, "Guest");
    assert_eq!(entry.profile.role, Role::Admin);
    assert!(entry.has_password && !entry.disabled);
    let stored = test.db.password("MAX.mustermann").await.expect("a lookup");
    assert_eq!(stored.record.expect("a password").hash, HASH);
    // Creating an account is no sign-in.
    assert_eq!(test.number("SELECT count(*) FROM sessions").await, 1);

    assert_eq!(test.db.link("code").await, Ok(None));
    let again = test
        .db
        .create_invited_account("code", &account("another"), HASH)
        .await;
    assert_eq!(again, Ok(None));
    assert_eq!(usernames(&test).await, ["max.mustermann"]);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn of_two_people_with_the_same_code_one_gets_an_account() {
    let test = with_host().await;
    invite(&test, &terms(None), "code").await;
    let (first, second) = (account("first"), account("second"));
    let created = tokio::join!(
        test.db.create_invited_account("code", &first, HASH),
        test.db.create_invited_account("code", &second, HASH),
    );
    let created = [created.0.expect("an answer"), created.1.expect("an answer")];
    assert_eq!(created.iter().flatten().count(), 1);
    let accounts = guests(&test).await;
    let roles: Vec<_> = accounts.iter().map(|entry| entry.profile.role).collect();
    assert_eq!(roles, [Role::User]);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_name_that_is_taken_leaves_the_invitation_open() {
    let test = with_host().await;
    invite(&test, &terms(None), "first").await;
    let second = invite(&test, &terms(None), "second").await;
    // Decided while it was still free.
    invite(&test, &terms(Some("ANNA")), "late").await;
    let created = test
        .db
        .create_invited_account("first", &account("Anna"), HASH)
        .await;
    assert!(created.expect("an answer").is_some());

    for (code, name) in [("second", "anna"), ("late", "other")] {
        let taken = test
            .db
            .create_invited_account(code, &account(name), HASH)
            .await;
        assert_eq!(taken, Err(StoreError::Duplicate), "{code}");
    }
    assert_eq!(test.db.link("second").await, Ok(Some(second)));
    assert!(test.db.link("late").await.expect("a lookup").is_some());
    assert_eq!(usernames(&test).await, ["Anna"]);

    let by = host(&test).await;
    let refused = test.db.invite(&terms(Some("aNNa")), "never", 60, by).await;
    assert_eq!(refused, Ok(Invited::UsernameTaken));
    assert_eq!(test.db.link("never").await, Ok(None));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_removed_or_expired_invitation_opens_nothing() {
    let test = with_host().await;
    let removed = invite(&test, &terms(None), "removed").await;
    let expired = invite(&test, &terms(None), "expired").await;
    let open = invite(&test, &terms(None), "open").await;
    let gone = RemovedLink { account: None };
    assert_eq!(test.db.remove_link(removed.id).await, Ok(Some(gone)));
    assert_eq!(test.db.remove_link(removed.id).await, Ok(None));
    test.run(&format!(
        "UPDATE invitations SET created_at = now() - interval '2 hours',
            expires_at = now() - interval '1 second' WHERE id = '{}'",
        expired.id
    ))
    .await;

    for code in ["removed", "expired"] {
        assert_eq!(test.db.link(code).await, Ok(None), "{code}");
        let refused = test
            .db
            .create_invited_account(code, &account("guest"), HASH)
            .await;
        assert_eq!(refused, Ok(None), "{code}");
    }
    assert_eq!(test.db.open_links().await, Ok(vec![open]));
    assert!(usernames(&test).await.is_empty());

    let count = "SELECT count(*) FROM invitations";
    assert_eq!(test.number(count).await, 2);
    assert_eq!(test.db.remove_ended_sessions().await, Ok(0));
    assert_eq!(test.number(count).await, 1);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_database_holds_only_the_hash_of_a_code() {
    let test = with_host().await;
    let code = "0123456789abcdef";
    invite(&test, &terms(None), code).await;
    let stored = test.text_column("SELECT invitations::text FROM invitations");
    let stored = stored.await.remove(0);
    // As text and as the bytes of the text.
    assert!(!stored.contains(code) && !stored.contains("30313233343536373839"));
    let hash = "9f9f5111f7b27a781f1f1ddde5ebc2dd2b796bfc7365c9c28b548e564176929f";
    assert!(stored.contains(hash), "{stored}");
}

/// An account `Anna` that is signed in with `first`.
async fn with_anna() -> (TestDb, UserId) {
    let test = with_host().await;
    invite(&test, &terms(None), "invitation").await;
    let created = test
        .db
        .create_invited_account("invitation", &account("Anna"), HASH)
        .await;
    let user = created.expect("an answer").expect("an account");
    let started = sign_in(&test, &record(&test).await, "first").await;
    assert_eq!(started, SessionStart::Started);
    (test, user)
}

async fn record(test: &TestDb) -> PasswordRecord {
    let lookup = test.db.password("anna").await.expect("a lookup");
    lookup.record.expect("a password")
}

async fn sign_in(test: &TestDb, record: &PasswordRecord, token: &str) -> SessionStart {
    let session = NewSession {
        token,
        lifetime_secs: 3600,
        replaces: None,
    };
    let started = test.db.start_session(record, session).await;
    started.expect("an answer")
}

async fn password_link(test: &TestDb, user: UserId, code: &str) -> PasswordLink {
    let by = host(test).await;
    let added = test.db.add_password_link(user, code, 3600, by).await;
    added.expect("an answer")
}

async fn is_open(test: &TestDb, code: &str) -> bool {
    test.db.link(code).await.expect("a lookup").is_some()
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_link_sets_one_password_and_ends_all_sessions() {
    let (test, user) = with_anna().await;
    password_link(&test, user, "old").await;
    let added = password_link(&test, user, "new").await;
    let PasswordLink::Added(link) = added else {
        panic!("no link: {added:?}");
    };
    let purpose = LinkPurpose::NewPassword {
        user,
        username: "Anna".into(),
    };
    assert_eq!(link.purpose, purpose);
    assert_eq!(test.db.open_links().await, Ok(vec![link]));
    // Until it is used, nothing changes.
    assert!(test.db.session("first").await.expect("a lookup").is_some());
    let old = record(&test).await;

    for code in ["old", "invitation", "wrong"] {
        let refused = test.db.set_password_with_link(code, "$argon2id$x").await;
        assert_eq!(refused, Ok(None), "{code}");
    }
    let as_invitation = test
        .db
        .create_invited_account("new", &account("Other"), HASH)
        .await;
    assert_eq!(as_invitation, Ok(None));

    let set = tokio::join!(
        test.db.set_password_with_link("new", "$argon2id$a"),
        test.db.set_password_with_link("new", "$argon2id$b"),
    );
    let set = [set.0.expect("an answer"), set.1.expect("an answer")];
    assert_eq!(set.iter().flatten().collect::<Vec<_>>(), [&user]);
    let expected = if set[0].is_some() { "a" } else { "b" };
    assert_eq!(record(&test).await.hash, format!("$argon2id${expected}"));
    assert_eq!(test.db.session("first").await, Ok(None));
    // A sign-in that began before.
    let late = sign_in(&test, &old, "late").await;
    assert_eq!(late, SessionStart::PasswordChanged);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_new_password_or_a_disabled_account_ends_the_link() {
    let (test, user) = with_anna().await;
    password_link(&test, user, "reset").await;
    assert!(is_open(&test, "reset").await);
    let reset = test.db.reset_password("anna", "$argon2id$reset").await;
    assert!(reset.expect("an answer").is_some());
    assert!(!is_open(&test, "reset").await);
    let refused = test.db.set_password_with_link("reset", "$argon2id$x").await;
    assert_eq!(refused, Ok(None));

    password_link(&test, user, "disabled").await;
    assert!(is_open(&test, "disabled").await);
    let disabled = switch(&test, &user.to_string(), false).await;
    assert_eq!(disabled, Change::Changed);
    assert_eq!(test.number("SELECT count(*) FROM invitations").await, 0);
    let refused = password_link(&test, user, "again").await;
    assert_eq!(refused, PasswordLink::Disabled);
    let nobody = UserId::parse(UNKNOWN).expect("a user id");
    let refused = password_link(&test, nobody, "again").await;
    assert_eq!(refused, PasswordLink::NoAccount);

    // Also if the link should ever outlive the switch.
    let enabled = switch(&test, &user.to_string(), true).await;
    assert_eq!(enabled, Change::Changed);
    let PasswordLink::Added(link) = password_link(&test, user, "removed").await else {
        panic!("no link after the switch");
    };
    let gone = RemovedLink {
        account: Some(user),
    };
    assert_eq!(test.db.remove_link(link.id).await, Ok(Some(gone)));
    password_link(&test, user, "late").await;
    assert!(is_open(&test, "late").await);
    test.run("UPDATE users SET disabled_at = now() WHERE NOT admin")
        .await;
    assert!(!is_open(&test, "late").await);
    assert_eq!(test.db.open_links().await, Ok(vec![]));
    let refused = test.db.set_password_with_link("late", "$argon2id$x").await;
    assert_eq!(refused, Ok(None));
}
