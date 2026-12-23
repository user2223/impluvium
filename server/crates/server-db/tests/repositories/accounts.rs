// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Accounts, passwords and sessions: who gets a session, and when it ends.

use server_db::domain::ports::accounts::{
    AccountStore, NewAccount, NewSession, PasswordRecord, PasswordReset, SessionCleanup,
    SessionKey, SessionStart,
};
use server_db::domain::principal::Role;
use server_db::domain::record_id::UserId;

use super::*;

const HASH: &str = "$argon2id$example";

fn new_session(token: &str) -> NewSession<'_> {
    NewSession {
        token,
        lifetime_secs: 3600,
        replaces: None,
    }
}

fn account(username: &str) -> NewAccount {
    NewAccount {
        username: username.into(),
        email: "ada@example.test".into(),
        display_name: "Ada".into(),
    }
}

/// An instance whose first administrator is `Ada`, signed in with `first`.
async fn with_administrator() -> (TestDb, UserId) {
    let test = TestDb::migrated().await;
    let created = test
        .db
        .create_first_administrator(&account("Ada"), HASH, new_session("first"))
        .await;
    let user = created.expect("a setup").expect("the first administrator");
    (test, user)
}

async fn password(test: &TestDb, name: &str) -> Option<PasswordRecord> {
    let lookup = test.db.password(name).await.expect("a lookup");
    assert_eq!(lookup.normalized_name, "ada");
    lookup.record
}

async fn start(test: &TestDb, record: &PasswordRecord, token: &str) -> SessionStart {
    let started = test.db.start_session(record, new_session(token)).await;
    started.expect("an answer")
}

async fn is_open(test: &TestDb, token: &str) -> bool {
    test.db.session(token).await.expect("a lookup").is_some()
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn there_is_one_first_administrator() {
    let test = TestDb::migrated().await;
    assert_eq!(test.db.has_administrator().await, Ok(false));
    let (first, second) = (account("First"), account("Second"));
    let created = tokio::join!(
        test.db
            .create_first_administrator(&first, HASH, new_session("first")),
        test.db
            .create_first_administrator(&second, HASH, new_session("second")),
    );
    let created = [created.0.expect("a setup"), created.1.expect("a setup")];
    assert_eq!(created.iter().flatten().count(), 1);
    assert_eq!(test.number("SELECT count(*) FROM users").await, 1);
    assert_eq!(
        test.number("SELECT count(*) FROM password_credentials")
            .await,
        1
    );
    assert_eq!(test.number("SELECT count(*) FROM sessions").await, 1);

    // A disabled administrator counts as well.
    test.run("UPDATE users SET disabled_at = now()").await;
    assert_eq!(test.db.has_administrator().await, Ok(true));
    let third = test
        .db
        .create_first_administrator(&account("Third"), HASH, new_session("third"))
        .await;
    assert_eq!(third, Ok(None));

    // The name of an ordinary account is taken.
    test.run("UPDATE users SET admin = false").await;
    let name = test
        .text_column("SELECT username FROM users")
        .await
        .remove(0);
    let taken = test
        .db
        .create_first_administrator(&account(&name.to_uppercase()), HASH, new_session("x"))
        .await;
    assert_eq!(taken, Err(StoreError::Duplicate));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_session_belongs_to_its_token_and_only_the_hash_is_stored() {
    let (test, user) = with_administrator().await;
    let session = test.db.session("first").await.expect("a lookup");
    let session = session.expect("the session of the setup");
    assert_eq!((session.user, session.role), (user, Role::Admin));
    assert!(session.login_age_secs < 60);
    assert!(!is_open(&test, "First").await);
    let stored = test.text_column("SELECT encode(token_hash, 'hex') FROM sessions");
    assert_eq!(
        stored.await,
        ["a7937b64b8caa58f03721bb6bacf5c78cb235febe0e70b1b84cd99541461a08e"]
    );

    // A new session replaces the one that the browser had.
    let record = password(&test, "ADA").await.expect("a password");
    assert_eq!((record.user, record.hash.as_str()), (user, HASH));
    let replacing = NewSession {
        replaces: Some(session.key),
        ..new_session("second")
    };
    let started = test.db.start_session(&record, replacing).await;
    assert_eq!(started, Ok(SessionStart::Started));
    assert!(!is_open(&test, "first").await && is_open(&test, "second").await);

    // The role is the one that the account has now.
    test.run("UPDATE users SET admin = false").await;
    let session = test.db.session("second").await.expect("a lookup");
    assert_eq!(session.expect("the session").role, Role::User);
    test.run("UPDATE sessions SET recent_auth_at = NULL").await;
    let session = test.db.session("second").await.expect("a lookup");
    assert_eq!(session.expect("the session").login_age_secs, u32::MAX);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_session_ends_when_it_should() {
    let (test, user) = with_administrator().await;
    let record = password(&test, "ada").await.expect("a password");

    let key = test.db.session("first").await.expect("a lookup");
    let key = key.expect("the session").key;
    for _ in 0..2 {
        assert_eq!(test.db.end_session(key).await, Ok(()));
        assert!(!is_open(&test, "first").await);
    }

    assert_eq!(
        start(&test, &record, "expired").await,
        SessionStart::Started
    );
    test.run(
        "UPDATE sessions SET created_at = now() - interval '2 hours',
            recent_auth_at = now() - interval '2 hours',
            idle_expires_at = now() - interval '1 hour', expires_at = now() - interval '1 hour'
        WHERE revoked_at IS NULL",
    )
    .await;
    assert!(!is_open(&test, "expired").await);

    // Whoever disables an account ends its sessions, also for later.
    assert_eq!(start(&test, &record, "third").await, SessionStart::Started);
    for enabled in [false, true] {
        let mut transaction = test.db.begin_write().await.expect("a transaction");
        let change = if enabled {
            transaction.enable_user(user).await
        } else {
            transaction.disable_user(user).await
        };
        assert_eq!(change, Ok(Change::Changed));
        transaction.commit().await.expect("commit");
        assert!(!is_open(&test, "third").await);
        // Even if the row were still there, it has the old revocation version.
        test.run("UPDATE sessions SET revoked_at = NULL WHERE expires_at > now()")
            .await;
        assert!(!is_open(&test, "third").await);
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn no_session_starts_when_the_account_changed_during_the_check() {
    let (test, user) = with_administrator().await;
    let record = password(&test, "ada").await.expect("a password");

    // The other side holds the account while the session is about to start.
    let mut transaction = test.db.begin_write().await.expect("a transaction");
    let disabled = transaction.disable_user(user).await;
    assert_eq!(disabled, Ok(Change::Changed));
    let (started, committed) = tokio::join!(start(&test, &record, "late"), transaction.commit());
    assert_eq!(committed, Ok(()));
    assert_eq!(started, SessionStart::Disabled);

    test.run("UPDATE users SET disabled_at = NULL").await;
    test.run(
        "INSERT INTO totp_credentials
            (user_id, encryption_version, encryption_algorithm, nonce, ciphertext)
        SELECT id, 1, 'aes-256-gcm', '\\x000000000000000000000000',
            '\\x0000000000000000000000000000000000000000' FROM users",
    )
    .await;
    assert_eq!(
        start(&test, &record, "late").await,
        SessionStart::SecondFactor
    );

    test.run("DELETE FROM totp_credentials").await;
    test.run("UPDATE password_credentials SET revision = revision + 1")
        .await;
    assert_eq!(
        start(&test, &record, "late").await,
        SessionStart::PasswordChanged
    );
    assert!(!is_open(&test, "late").await);
    let current = password(&test, "ada").await.expect("a password");
    assert_eq!(start(&test, &current, "late").await, SessionStart::Started);

    let profile = test.db.profile(user).await.expect("a lookup");
    let profile = profile.expect("the account");
    assert_eq!((profile.username.as_str(), profile.avatar), ("Ada", None));
    let server = test.db.instance_settings().await.expect("the settings");
    assert_eq!((server.name.as_str(), server.logo), ("impluvium", None));
    assert!(server.show_game_panel_text_decoration);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_cleanup_removes_only_sessions_that_have_ended() {
    let (test, _) = with_administrator().await;
    let record = password(&test, "ada").await.expect("a password");
    for token in ["open", "expired", "revoked"] {
        assert_eq!(start(&test, &record, token).await, SessionStart::Started);
    }
    let hash = |token: &str| format!("token_hash = sha256('{token}')");
    test.run(&format!(
        "UPDATE sessions SET created_at = now() - interval '2 hours', recent_auth_at = NULL,
            idle_expires_at = now() - interval '1 hour' WHERE {}",
        hash("expired")
    ))
    .await;
    test.run(&format!(
        "UPDATE sessions SET revoked_at = now() + interval '1 minute' WHERE {}",
        hash("revoked")
    ))
    .await;
    assert_eq!(test.db.remove_ended_sessions().await, Ok(2));
    assert!(is_open(&test, "open").await && is_open(&test, "first").await);
    assert_eq!(test.number("SELECT count(*) FROM sessions").await, 2);
    assert_eq!(test.db.remove_ended_sessions().await, Ok(0));
}

async fn session_key(test: &TestDb, token: &str) -> SessionKey {
    let session = test.db.session(token).await.expect("a lookup");
    session.expect("the session").key
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_new_password_ends_all_sessions_and_starts_one() {
    let (test, user) = with_administrator().await;
    let old = password(&test, "ada").await.expect("a password");
    assert_eq!(test.db.password_of(user).await, Ok(Some(old.clone())));
    assert_eq!(start(&test, &old, "other").await, SessionStart::Started);
    let first = session_key(&test, "first").await;

    let changed = test
        .db
        .change_password(&old, first, "$argon2id$new", new_session("next"))
        .await;
    assert_eq!(changed, Ok(true));
    assert!(!is_open(&test, "first").await && !is_open(&test, "other").await);
    assert!(is_open(&test, "next").await);
    let new = password(&test, "ada").await.expect("a password");
    assert_eq!((new.hash.as_str(), new.revision), ("$argon2id$new", 2));

    // The old password was checked before the change, and the session is over.
    assert_eq!(
        start(&test, &old, "late").await,
        SessionStart::PasswordChanged
    );
    let next = session_key(&test, "next").await;
    for (checked, session) in [(&old, next), (&new, first)] {
        let late = test
            .db
            .change_password(checked, session, "$argon2id$late", new_session("late"))
            .await;
        assert_eq!(late, Ok(false));
    }
    assert_eq!(password(&test, "ada").await, Some(new));
    assert!(is_open(&test, "next").await && !is_open(&test, "late").await);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn of_two_password_changes_at_the_same_time_one_wins() {
    let (test, _) = with_administrator().await;
    let old = password(&test, "ada").await.expect("a password");
    let first = session_key(&test, "first").await;
    let changed = tokio::join!(
        test.db
            .change_password(&old, first, "$argon2id$a", new_session("a")),
        test.db
            .change_password(&old, first, "$argon2id$b", new_session("b")),
    );
    let changed = (changed.0.expect("an answer"), changed.1.expect("an answer"));
    assert_ne!(changed.0, changed.1);
    let stored = password(&test, "ada").await.expect("a password").hash;
    let winner = if changed.0 { "a" } else { "b" };
    assert_eq!(stored, format!("$argon2id${winner}"));
    assert_eq!(is_open(&test, "a").await, changed.0);
    assert_eq!(is_open(&test, "b").await, changed.1);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_reset_wins_against_a_change_and_leaves_a_disabled_account_disabled() {
    let (test, user) = with_administrator().await;
    let unknown = test.db.reset_password("bob", "$argon2id$x").await;
    assert_eq!(unknown, Ok(None));
    assert!(is_open(&test, "first").await);

    let old = password(&test, "ada").await.expect("a password");
    let first = session_key(&test, "first").await;
    let (changed, reset) = tokio::join!(
        test.db
            .change_password(&old, first, "$argon2id$change", new_session("next")),
        test.db.reset_password("ADA", "$argon2id$reset"),
    );
    let mut expected = PasswordReset {
        username: "Ada".into(),
        disabled: false,
        second_factor: false,
    };
    assert_eq!(reset, Ok(Some(expected.clone())));
    changed.expect("an answer");
    let stored = password(&test, "ada").await.expect("a password");
    assert_eq!(stored.hash, "$argon2id$reset");
    assert!(!is_open(&test, "first").await && !is_open(&test, "next").await);

    // Also for an account that has no password.
    test.run("DELETE FROM password_credentials").await;
    test.run("UPDATE users SET disabled_at = now()").await;
    expected.disabled = true;
    let reset = test.db.reset_password("ada", "$argon2id$again").await;
    assert_eq!(reset, Ok(Some(expected)));
    let stored = test.db.password_of(user).await.expect("a lookup");
    let stored = stored.expect("a password");
    assert_eq!(stored.hash, "$argon2id$again");
    assert_eq!(start(&test, &stored, "late").await, SessionStart::Disabled);
}
