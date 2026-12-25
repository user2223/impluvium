// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invitations: each opens one account, on the terms that it was made with.

use server_db::domain::ports::accounts::{AccountStore, NewAccount, SessionCleanup};
use server_db::domain::ports::invitations::{InvitationStore, InvitationTerms, OpenInvitation};
use server_db::domain::principal::Role;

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

async fn invite(test: &TestDb, terms: &InvitationTerms, code: &str) -> OpenInvitation {
    let made = test.db.invite(terms, code, 3600).await;
    made.expect("an answer").expect("the name is free")
}

async fn usernames(test: &TestDb) -> Vec<String> {
    let accounts = test.db.accounts().await.expect("the accounts");
    let names = accounts.into_iter().map(|entry| entry.profile.username);
    names.collect()
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_invitation_decides_what_it_fixes_and_is_used_up() {
    let test = TestDb::migrated().await;
    let fixed = InvitationTerms {
        role: Role::Admin,
        username: Some("max.mustermann".into()),
        email: Some("max@example.test".into()),
    };
    let made = invite(&test, &fixed, "code").await;
    assert_eq!(made.terms, fixed);
    assert_eq!(made.expires - made.created, 3_600_000_000);
    assert_eq!(test.db.invitation("code").await, Ok(Some(made)));
    assert_eq!(test.db.invitation("Code").await, Ok(None));

    let user = test
        .db
        .create_invited_account("code", &account("somebody"), HASH)
        .await
        .expect("an answer")
        .expect("an open invitation");
    let accounts = test.db.accounts().await.expect("the accounts");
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
    assert_eq!(test.number("SELECT count(*) FROM sessions").await, 0);

    assert_eq!(test.db.invitation("code").await, Ok(None));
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
    let test = TestDb::migrated().await;
    invite(&test, &terms(None), "code").await;
    let (first, second) = (account("first"), account("second"));
    let created = tokio::join!(
        test.db.create_invited_account("code", &first, HASH),
        test.db.create_invited_account("code", &second, HASH),
    );
    let created = [created.0.expect("an answer"), created.1.expect("an answer")];
    assert_eq!(created.iter().flatten().count(), 1);
    let accounts = test.db.accounts().await.expect("the accounts");
    let roles: Vec<_> = accounts.iter().map(|entry| entry.profile.role).collect();
    assert_eq!(roles, [Role::User]);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_name_that_is_taken_leaves_the_invitation_open() {
    let test = TestDb::migrated().await;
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
    assert_eq!(test.db.invitation("second").await, Ok(Some(second)));
    assert!(
        test.db
            .invitation("late")
            .await
            .expect("a lookup")
            .is_some()
    );
    assert_eq!(usernames(&test).await, ["Anna"]);

    let refused = test.db.invite(&terms(Some("aNNa")), "never", 60).await;
    assert_eq!(refused, Ok(None));
    assert_eq!(test.db.invitation("never").await, Ok(None));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_removed_or_expired_invitation_opens_nothing() {
    let test = TestDb::migrated().await;
    let removed = invite(&test, &terms(None), "removed").await;
    let expired = invite(&test, &terms(None), "expired").await;
    let open = invite(&test, &terms(None), "open").await;
    assert_eq!(test.db.remove_invitation(removed.id).await, Ok(true));
    assert_eq!(test.db.remove_invitation(removed.id).await, Ok(false));
    test.run(&format!(
        "UPDATE invitations SET created_at = now() - interval '2 hours',
            expires_at = now() - interval '1 second' WHERE id = '{}'",
        expired.id
    ))
    .await;

    for code in ["removed", "expired"] {
        assert_eq!(test.db.invitation(code).await, Ok(None), "{code}");
        let refused = test
            .db
            .create_invited_account(code, &account("guest"), HASH)
            .await;
        assert_eq!(refused, Ok(None), "{code}");
    }
    assert_eq!(test.db.open_invitations().await, Ok(vec![open]));
    assert!(usernames(&test).await.is_empty());

    let count = "SELECT count(*) FROM invitations";
    assert_eq!(test.number(count).await, 2);
    assert_eq!(test.db.remove_ended_sessions().await, Ok(0));
    assert_eq!(test.number(count).await, 1);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_database_holds_only_the_hash_of_a_code() {
    let test = TestDb::migrated().await;
    let code = "0123456789abcdef";
    invite(&test, &terms(None), code).await;
    let stored = test.text_column("SELECT invitations::text FROM invitations");
    let stored = stored.await.remove(0);
    // As text and as the bytes of the text.
    assert!(!stored.contains(code) && !stored.contains("30313233343536373839"));
    let hash = "9f9f5111f7b27a781f1f1ddde5ebc2dd2b796bfc7365c9c28b548e564176929f";
    assert!(stored.contains(hash), "{stored}");
}
