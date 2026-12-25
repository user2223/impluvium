// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Administrators and the accounts of others: one administrator always stays,
//! and whoever is disabled opens nothing for anybody any more.

use server_db::domain::ports::accounts::{
    AccountChange, AccountStore, NewAccount, NewSession, SessionKey, SessionStart,
};
use server_db::domain::ports::invitations::{
    InvitationStore, InvitationTerms, Invited, PasswordLink,
};
use server_db::domain::ports::purge::{PurgeOutcome, PurgePreview, PurgeStore, PurgeTarget};
use server_db::domain::principal::Role;
use server_db::domain::record_id::UserId;

use super::*;

const HASH: &str = "$argon2id$example";

/// An account whose session has its name as the token.
#[derive(Clone, Copy)]
struct Person {
    id: UserId,
    session: SessionKey,
}

fn session(token: &str) -> NewSession<'_> {
    NewSession {
        token,
        lifetime_secs: 3600,
        replaces: None,
    }
}

fn account(username: &str) -> NewAccount {
    NewAccount {
        username: username.into(),
        email: "person@example.test".into(),
        display_name: "Person".into(),
    }
}

fn terms(role: Role) -> InvitationTerms {
    InvitationTerms {
        role,
        username: None,
        email: None,
    }
}

async fn key(test: &TestDb, token: &str) -> Option<SessionKey> {
    let session = test.db.session(token).await.expect("a lookup");
    session.map(|session| session.key)
}

async fn sign_in(test: &TestDb, name: &str) -> SessionStart {
    let lookup = test.db.password(name).await.expect("a lookup");
    let record = lookup.record.expect("a password");
    let started = test.db.start_session(&record, session(name)).await;
    started.expect("an answer")
}

async fn join(test: &TestDb, by: Person, name: &str, role: Role) -> Person {
    let made = test.db.invite(&terms(role), name, 60, by.session).await;
    assert!(matches!(made, Ok(Invited::Added(_))), "{made:?}");
    let created = test
        .db
        .create_invited_account(name, &account(name), HASH)
        .await;
    let id = created.expect("an answer").expect("an account");
    assert_eq!(sign_in(test, name).await, SessionStart::Started);
    let session = key(test, name).await.expect("a session");
    Person { id, session }
}

/// The administrators `ada` and `eve`, and `max`, who is none.
async fn with_people() -> (TestDb, [Person; 3]) {
    let test = TestDb::migrated().await;
    let created = test
        .db
        .create_first_administrator(&account("ada"), HASH, session("ada"))
        .await;
    let ada = Person {
        id: created.expect("a setup").expect("an account"),
        session: key(&test, "ada").await.expect("a session"),
    };
    let eve = join(&test, ada, "eve", Role::Admin).await;
    let max = join(&test, ada, "max", Role::User).await;
    (test, [ada, eve, max])
}

async fn links(test: &TestDb) -> i64 {
    test.number("SELECT count(*) FROM invitations").await
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn of_two_administrators_who_disable_each_other_one_stays() {
    let (test, [ada, eve, max]) = with_people().await;
    let changed = tokio::join!(
        test.db.disable_account(eve.id, ada.session),
        test.db.disable_account(ada.id, eve.session),
    );
    let changed = [changed.0.expect("an answer"), changed.1.expect("an answer")];
    let done = changed.map(|change| change == AccountChange::Done);
    assert_ne!(done[0], done[1], "{changed:?}");
    assert!(changed.contains(&AccountChange::SessionEnded));
    let active = "SELECT count(*) FROM users WHERE admin AND disabled_at IS NULL";
    assert_eq!(test.number(active).await, 1);

    // Somebody who is no administrator changes nothing.
    let stays = if done[0] { ada } else { eve };
    let refused = test.db.disable_account(stays.id, max.session).await;
    assert_eq!(refused, Ok(AccountChange::SessionEnded));
    assert_eq!(test.number(active).await, 1);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_disabled_account_is_shut_until_it_signs_in_again() {
    let (test, [ada, _, max]) = with_people().await;
    let invited = test
        .db
        .invite(&terms(Role::User), "open", 60, ada.session)
        .await;
    assert!(matches!(invited, Ok(Invited::Added(_))));
    let link = test
        .db
        .add_password_link(max.id, "reset", 60, ada.session)
        .await;
    assert!(matches!(link, Ok(PasswordLink::Added(_))));
    for _ in 0..2 {
        let disabled = test.db.disable_account(max.id, ada.session).await;
        assert_eq!(disabled, Ok(AccountChange::Done));
        assert_eq!(key(&test, "max").await, None);
        assert_eq!(sign_in(&test, "max").await, SessionStart::Disabled);
        // The invitation has nothing to do with this account.
        assert_eq!(links(&test).await, 1);
    }
    for _ in 0..2 {
        let enabled = test.db.enable_account(max.id, ada.session).await;
        assert_eq!(enabled, Ok(AccountChange::Done));
        assert_eq!(key(&test, "max").await, None);
    }
    assert_eq!(test.db.link("reset").await, Ok(None));

    let nobody = UserId::parse(UNKNOWN).expect("a user id");
    let disabled = test.db.disable_account(nobody, ada.session).await;
    assert_eq!(disabled, Ok(AccountChange::NoAccount));
    let enabled = test.db.enable_account(nobody, ada.session).await;
    assert_eq!(enabled, Ok(AccountChange::NoAccount));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_disabled_administrator_leaves_no_way_back_in() {
    let (test, [ada, eve, max]) = with_people().await;
    let own = test
        .db
        .invite(&terms(Role::Admin), "own", 60, eve.session)
        .await;
    assert!(matches!(own, Ok(Invited::Added(_))));
    let link = test
        .db
        .add_password_link(max.id, "of max", 60, eve.session)
        .await;
    assert!(matches!(link, Ok(PasswordLink::Added(_))));

    // These requests were on their way while `eve` was being disabled.
    let mut transaction = test.db.begin_exclusive_write().await.expect("access");
    let disabled = transaction.disable_user(eve.id).await;
    assert_eq!(disabled, Ok(Change::Changed));
    let late_terms = terms(Role::Admin);
    let (invited, link, enabled, committed) = tokio::join!(
        test.db.invite(&late_terms, "late", 60, eve.session),
        test.db
            .add_password_link(max.id, "late link", 60, eve.session),
        test.db.enable_account(eve.id, eve.session),
        transaction.commit(),
    );
    assert_eq!(committed, Ok(()));
    assert_eq!(invited, Ok(Invited::SessionEnded));
    assert_eq!(link, Ok(PasswordLink::SessionEnded));
    assert_eq!(enabled, Ok(AccountChange::SessionEnded));
    assert_eq!(links(&test).await, 0);

    // Disabling her again takes no link that somebody made since.
    let invited = test
        .db
        .invite(&terms(Role::User), "new", 60, ada.session)
        .await;
    assert!(matches!(invited, Ok(Invited::Added(_))));
    let disabled = test.db.disable_account(eve.id, ada.session).await;
    assert_eq!(disabled, Ok(AccountChange::Done));
    assert_eq!(links(&test).await, 1);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn whoever_was_disabled_deletes_nothing_any_more() {
    let (test, [ada, eve, max]) = with_people().await;
    let disabled = test.db.disable_account(max.id, ada.session).await;
    assert_eq!(disabled, Ok(AccountChange::Done));
    let target = PurgeTarget::User(max.id);
    let mut tokens = Vec::new();
    for person in [ada, eve] {
        let preview = test.db.preview_purge(person.id, target).await;
        let Ok(PurgePreview::Ready { token, .. }) = preview else {
            panic!("no preview: {preview:?}");
        };
        tokens.push(token);
    }
    let disabled = test.db.disable_account(eve.id, ada.session).await;
    assert_eq!(disabled, Ok(AccountChange::Done));
    let refused = test
        .db
        .purge(eve.id, Some(eve.session), target, &tokens[1])
        .await;
    assert_eq!(refused, Ok(PurgeOutcome::SessionEnded));
    assert_eq!(test.number("SELECT count(*) FROM users").await, 3);

    let purged = test
        .db
        .purge(ada.id, Some(ada.session), target, &tokens[0])
        .await;
    assert_eq!(purged, Ok(PurgeOutcome::Purged));
    assert_eq!(test.number("SELECT count(*) FROM users").await, 2);
}
