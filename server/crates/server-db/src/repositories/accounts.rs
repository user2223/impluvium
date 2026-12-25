// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Accounts, passwords and sessions. Session tokens are hashed here, so a
//! statement never carries one.

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{
    AccountChange, AccountEntry, AccountProfile, AccountStore, InstanceSettings, NewAccount,
    NewSession, PasswordLookup, PasswordRecord, PasswordReset, SessionCleanup, SessionKey,
    SessionStart, StoredSession,
};
use server_domain::ports::library::Change;
use server_domain::principal::Role;
use server_domain::record_id::{ObjectId, UserId};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgExecutor};

use super::{failure, stored, stored_u64, users};
use crate::pool::Database;

fn key(token: &str) -> SessionKey {
    SessionKey::new(Sha256::digest(token.as_bytes()).into())
}

pub(super) const fn role(admin: bool) -> Role {
    if admin { Role::Admin } else { Role::User }
}

fn object(id: Option<String>) -> Result<Option<ObjectId>, StoreError> {
    id.map(|id| stored(ObjectId::parse(&id))).transpose()
}

async fn end(connection: &mut PgConnection, key: SessionKey) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE sessions SET revoked_at = greatest(clock_timestamp(), created_at)
        WHERE token_hash = $1 AND revoked_at IS NULL",
        key.as_bytes().as_slice(),
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(())
}

/// Adds the session with the versions that the account has now. The caller
/// holds the lock of the account.
async fn insert_session(
    connection: &mut PgConnection,
    user: &str,
    session: NewSession<'_>,
) -> Result<(), StoreError> {
    if let Some(previous) = session.replaces {
        end(connection, previous).await?;
    }
    let key = key(session.token);
    sqlx::query!(
        "INSERT INTO sessions (token_hash, user_id, kind, stage, origin, recent_auth_at,
            credential_version, mfa_version, revocation_version,
            created_at, idle_expires_at, expires_at)
        SELECT $1, id, 'browser', 'authenticated', 'password', now,
            credential_version, mfa_version, revocation_version,
            now, now + $3::bigint * interval '1 second', now + $3::bigint * interval '1 second'
        FROM users, clock_timestamp() AS now WHERE id = $2::text::uuid",
        key.as_bytes().as_slice(),
        user,
        i64::from(session.lifetime_secs),
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(())
}

/// A session, unless it has ended or its account lost its access.
async fn open_session(
    executor: impl PgExecutor<'_>,
    key: SessionKey,
) -> Result<Option<StoredSession>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT s.user_id::text AS "user_id!", u.admin,
            extract(epoch FROM now() - s.recent_auth_at)::bigint AS login_age
        FROM sessions s JOIN users u ON u.id = s.user_id
        WHERE s.token_hash = $1 AND s.kind = 'browser' AND s.stage = 'authenticated'
            AND s.revoked_at IS NULL AND s.idle_expires_at > now() AND s.expires_at > now()
            AND u.disabled_at IS NULL AND s.revocation_version = u.revocation_version"#,
        key.as_bytes().as_slice(),
    )
    .fetch_optional(executor)
    .await
    .map_err(failure)?;
    row.map(|row| {
        Ok(StoredSession {
            key,
            user: stored(UserId::parse(&row.user_id))?,
            role: role(row.admin),
            // Without the time of a sign-in the session never counts as fresh.
            login_age_secs: row.login_age.map_or(u32::MAX, |age| {
                u32::try_from(age.max(0)).unwrap_or(u32::MAX)
            }),
        })
    })
    .transpose()
}

/// Whether this is the session of an administrator. In a transaction with write
/// access the account stays enabled until its end, because disabling waits until
/// nobody else has that access.
pub(super) async fn is_administrator(
    connection: &mut PgConnection,
    key: SessionKey,
) -> Result<bool, StoreError> {
    let session = open_session(connection, key).await?;
    Ok(session.is_some_and(|session| session.role == Role::Admin))
}

const fn account_change(change: Change) -> AccountChange {
    match change {
        Change::NotFound => AccountChange::NoAccount,
        Change::Changed | Change::Unchanged => AccountChange::Done,
    }
}

/// Whether this is still the password of the account.
async fn is_current(
    connection: &mut PgConnection,
    password: &PasswordRecord,
) -> Result<bool, StoreError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM password_credentials
            WHERE user_id = $1::text::uuid AND revision = $2::text::numeric) AS "current!""#,
        password.user.to_string(),
        password.revision.to_string(),
    )
    .fetch_one(connection)
    .await
    .map_err(failure)
}

/// Stores a password and ends all sessions, also the sign-ins under way, which
/// find another revision. A link for a new password ends as well. The caller
/// holds the lock of the account.
pub(super) async fn replace_password(
    connection: &mut PgConnection,
    user: &str,
    password_hash: &str,
) -> Result<(), StoreError> {
    sqlx::query!(
        "INSERT INTO password_credentials AS stored (user_id, hash_algorithm, password_hash)
        VALUES ($1::text::uuid, 'argon2id', $2)
        ON CONFLICT (user_id) DO UPDATE SET hash_algorithm = excluded.hash_algorithm,
            password_hash = excluded.password_hash, revision = stored.revision + 1",
        user,
        password_hash,
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    users::remove_password_link(connection, user).await?;
    users::end_sessions(connection, user).await
}

impl AccountStore for Database {
    fn has_administrator(&self) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async move {
            sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM users WHERE admin) AS "exists!""#)
                .fetch_one(self.pool())
                .await
                .map_err(failure)
        })
    }

    fn create_first_administrator<'a>(
        &'a self,
        account: &'a NewAccount,
        password_hash: &'a str,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            // Two setups at the same time wait for each other here.
            sqlx::query!("SELECT singleton FROM server_settings FOR UPDATE")
                .fetch_one(&mut *connection)
                .await
                .map_err(failure)?;
            let id = sqlx::query_scalar!(
                r#"INSERT INTO users
                    (id, username, username_normalized, email, display_name, admin, updated_at)
                SELECT gen_random_uuid(), $1, lower(normalize($1, NFC)), $2, $3, true, now()
                WHERE NOT EXISTS (SELECT 1 FROM users WHERE admin)
                RETURNING id::text AS "id!""#,
                account.username,
                account.email,
                account.display_name,
            )
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?;
            let Some(id) = id else {
                return Ok(None);
            };
            sqlx::query!(
                "INSERT INTO password_credentials (user_id, hash_algorithm, password_hash)
                VALUES ($1::text::uuid, 'argon2id', $2)",
                id,
                password_hash,
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            insert_session(connection, &id, session).await?;
            transaction.commit().await?;
            stored(UserId::parse(&id)).map(Some)
        })
    }

    fn password<'a>(
        &'a self,
        username: &'a str,
    ) -> BoxFuture<'a, Result<PasswordLookup, StoreError>> {
        Box::pin(async move {
            let row = sqlx::query!(
                r#"SELECT name.normalized AS "normalized!", c.user_id::text AS "user_id?",
                    c.password_hash AS "password_hash?", trunc(c.revision)::text AS "revision?"
                FROM (SELECT lower(normalize($1, NFC)) AS normalized) AS name
                LEFT JOIN users u ON u.username_normalized = name.normalized
                LEFT JOIN password_credentials c ON c.user_id = u.id"#,
                username,
            )
            .fetch_one(self.pool())
            .await
            .map_err(failure)?;
            let record = match (row.user_id, row.password_hash, row.revision) {
                (Some(user), Some(hash), Some(revision)) => Some(PasswordRecord {
                    user: stored(UserId::parse(&user))?,
                    hash,
                    revision: stored_u64(&revision)?,
                }),
                _ => None,
            };
            Ok(PasswordLookup {
                normalized_name: row.normalized,
                record,
            })
        })
    }

    fn password_of(
        &self,
        user: UserId,
    ) -> BoxFuture<'_, Result<Option<PasswordRecord>, StoreError>> {
        Box::pin(async move {
            let row = sqlx::query!(
                r#"SELECT password_hash, trunc(revision)::text AS "revision!"
                FROM password_credentials WHERE user_id = $1::text::uuid"#,
                user.to_string(),
            )
            .fetch_optional(self.pool())
            .await
            .map_err(failure)?;
            row.map(|row| {
                Ok(PasswordRecord {
                    user,
                    hash: row.password_hash,
                    revision: stored_u64(&row.revision)?,
                })
            })
            .transpose()
        })
    }

    fn change_password<'a>(
        &'a self,
        checked: &'a PasswordRecord,
        current: SessionKey,
        password_hash: &'a str,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<bool, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            let id = checked.user.to_string();
            if !users::lock(connection, &id).await? || !is_current(connection, checked).await? {
                return Ok(false);
            }
            // A session that somebody ended in the meantime must not come back.
            let owner = open_session(&mut *connection, current).await?;
            if owner.is_none_or(|session| session.user != checked.user) {
                return Ok(false);
            }
            replace_password(connection, &id, password_hash).await?;
            insert_session(connection, &id, session).await?;
            transaction.commit().await?;
            Ok(true)
        })
    }

    fn reset_password<'a>(
        &'a self,
        username: &'a str,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<PasswordReset>, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            let account = sqlx::query!(
                r#"SELECT id::text AS "id!", username, disabled_at IS NOT NULL AS "disabled!",
                    EXISTS (SELECT 1 FROM totp_credentials WHERE user_id = u.id)
                        OR EXISTS (SELECT 1 FROM passkey_credentials WHERE user_id = u.id)
                        AS "second_factor!"
                FROM users u WHERE username_normalized = lower(normalize($1, NFC)) FOR UPDATE"#,
                username,
            )
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?;
            let Some(account) = account else {
                return Ok(None);
            };
            replace_password(connection, &account.id, password_hash).await?;
            transaction.commit().await?;
            Ok(Some(PasswordReset {
                username: account.username,
                disabled: account.disabled,
                second_factor: account.second_factor,
            }))
        })
    }

    fn start_session<'a>(
        &'a self,
        password: &'a PasswordRecord,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<SessionStart, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            let id = password.user.to_string();
            if !users::lock(connection, &id).await? {
                return Ok(SessionStart::PasswordChanged);
            }
            // Read after the lock, so that it includes what the last holder did.
            if !is_current(connection, password).await? {
                return Ok(SessionStart::PasswordChanged);
            }
            let account = sqlx::query!(
                r#"SELECT disabled_at IS NOT NULL AS "disabled!",
                    EXISTS (SELECT 1 FROM totp_credentials WHERE user_id = u.id)
                        OR EXISTS (SELECT 1 FROM passkey_credentials WHERE user_id = u.id)
                        AS "second_factor!"
                FROM users u WHERE id = $1::text::uuid"#,
                id,
            )
            .fetch_one(&mut *connection)
            .await
            .map_err(failure)?;
            if account.disabled {
                return Ok(SessionStart::Disabled);
            }
            if account.second_factor {
                return Ok(SessionStart::SecondFactor);
            }
            insert_session(connection, &id, session).await?;
            transaction.commit().await?;
            Ok(SessionStart::Started)
        })
    }

    fn session<'a>(
        &'a self,
        token: &'a str,
    ) -> BoxFuture<'a, Result<Option<StoredSession>, StoreError>> {
        Box::pin(open_session(self.pool(), key(token)))
    }

    fn end_session(&self, key: SessionKey) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            end(&mut transaction.transaction, key).await?;
            transaction.commit().await
        })
    }

    fn profile(&self, id: UserId) -> BoxFuture<'_, Result<Option<AccountProfile>, StoreError>> {
        Box::pin(async move {
            let row = sqlx::query!(
                r#"SELECT username, email, display_name, admin,
                    avatar_object_id::text AS "avatar?"
                FROM users WHERE id = $1::text::uuid"#,
                id.to_string(),
            )
            .fetch_optional(self.pool())
            .await
            .map_err(failure)?;
            row.map(|row| {
                Ok(AccountProfile {
                    id,
                    username: row.username,
                    email: row.email,
                    display_name: row.display_name,
                    role: role(row.admin),
                    avatar: object(row.avatar)?,
                })
            })
            .transpose()
        })
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<AccountEntry>, StoreError>> {
        Box::pin(async move {
            let rows = sqlx::query!(
                r#"SELECT u.id::text AS "id!", username, email, display_name, admin,
                    avatar_object_id::text AS "avatar?", disabled_at IS NOT NULL AS "disabled!",
                    c.user_id IS NOT NULL AS "has_password!"
                FROM users u LEFT JOIN password_credentials c ON c.user_id = u.id
                ORDER BY username_normalized"#
            )
            .fetch_all(self.pool())
            .await
            .map_err(failure)?;
            rows.into_iter()
                .map(|row| {
                    Ok(AccountEntry {
                        profile: AccountProfile {
                            id: stored(UserId::parse(&row.id))?,
                            username: row.username,
                            email: row.email,
                            display_name: row.display_name,
                            role: role(row.admin),
                            avatar: object(row.avatar)?,
                        },
                        disabled: row.disabled,
                        has_password: row.has_password,
                    })
                })
                .collect()
        })
    }

    fn disable_account(
        &self,
        user: UserId,
        by: SessionKey,
    ) -> BoxFuture<'_, Result<AccountChange, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_exclusive_write().await?;
            let connection = &mut *transaction.transaction;
            if !is_administrator(connection, by).await? {
                return Ok(AccountChange::SessionEnded);
            }
            let change = users::disable(connection, user).await?;
            transaction.commit().await?;
            Ok(account_change(change))
        })
    }

    fn enable_account(
        &self,
        user: UserId,
        by: SessionKey,
    ) -> BoxFuture<'_, Result<AccountChange, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            if !is_administrator(connection, by).await? {
                return Ok(AccountChange::SessionEnded);
            }
            let change = users::enable(connection, user).await?;
            transaction.commit().await?;
            Ok(account_change(change))
        })
    }

    fn instance_settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        Box::pin(async move {
            let row = sqlx::query!(
                r#"SELECT server_name, logo_object_id::text AS "logo?",
                    show_game_panel_text_decoration
                FROM server_settings"#
            )
            .fetch_one(self.pool())
            .await
            .map_err(failure)?;
            Ok(InstanceSettings {
                name: row.server_name,
                logo: object(row.logo)?,
                show_game_panel_text_decoration: row.show_game_panel_text_decoration,
            })
        })
    }
}

impl SessionCleanup for Database {
    fn remove_ended_sessions(&self) -> BoxFuture<'_, Result<u64, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            sqlx::query!("DELETE FROM invitations WHERE expires_at <= now()")
                .execute(&mut *transaction.transaction)
                .await
                .map_err(failure)?;
            let removed = sqlx::query!(
                "DELETE FROM sessions
                WHERE revoked_at IS NOT NULL OR idle_expires_at <= now() OR expires_at <= now()"
            )
            .execute(&mut *transaction.transaction)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            Ok(removed.rows_affected())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_named_by_the_hash_of_its_token() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let hex: String = key("abc")
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(hex, expected);
    }
}
