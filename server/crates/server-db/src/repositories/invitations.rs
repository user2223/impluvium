// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invitations and links for a new password. Their codes are hashed here, so a
//! statement never carries one.
//!
//! Whoever changes several of these takes the account first, then its link, then
//! its sessions. Otherwise two of them could wait for each other.

use server_domain::credential::BoxFuture;
use server_domain::ports::accounts::{NewAccount, SessionKey};
use server_domain::ports::invitations::{
    InvitationStore, InvitationTerms, Invited, LinkPurpose, OpenLink, PasswordLink, RemovedLink,
};
use server_domain::ports::{StoreError, UnixMicros};
use server_domain::principal::Role;
use server_domain::record_id::{InvitationId, UserId};
use sha2::{Digest, Sha256};

use super::accounts::{is_administrator, replace_password, role};
use super::{failure, stored, users};
use crate::pool::Database;

fn hash(code: &str) -> [u8; 32] {
    Sha256::digest(code.as_bytes()).into()
}

struct Row {
    id: String,
    admin: bool,
    username: Option<String>,
    email: Option<String>,
    /// The account that gets a new password.
    user_id: Option<String>,
    created: UnixMicros,
    expires: UnixMicros,
}

fn open(row: Row) -> Result<OpenLink, StoreError> {
    let purpose = match row.user_id {
        Some(user) => LinkPurpose::NewPassword {
            user: stored(UserId::parse(&user))?,
            username: stored(row.username)?,
        },
        None => LinkPurpose::NewAccount(InvitationTerms {
            role: role(row.admin),
            username: row.username,
            email: row.email,
        }),
    };
    Ok(OpenLink {
        id: stored(InvitationId::parse(&row.id))?,
        purpose,
        created: row.created,
        expires: row.expires,
    })
}

impl InvitationStore for Database {
    fn invite<'a>(
        &'a self,
        terms: &'a InvitationTerms,
        code: &'a str,
        lifetime_secs: u32,
        by: SessionKey,
    ) -> BoxFuture<'a, Result<Invited, StoreError>> {
        Box::pin(async move {
            let code_hash = hash(code);
            let mut transaction = self.begin_write().await?;
            if !is_administrator(&mut transaction.transaction, by).await? {
                return Ok(Invited::SessionEnded);
            }
            let row = sqlx::query_as!(
                Row,
                r#"INSERT INTO invitations (id, code_hash, admin, username, email, expires_at)
                SELECT gen_random_uuid(), $1, $2, $3, $4, now() + $5::bigint * interval '1 second'
                WHERE NOT EXISTS (
                    SELECT 1 FROM users WHERE username_normalized = lower(normalize($3, NFC)))
                RETURNING id::text AS "id!", admin, username, email, user_id::text AS "user_id?",
                    (extract(epoch FROM created_at) * 1000000)::bigint AS "created!",
                    (extract(epoch FROM expires_at) * 1000000)::bigint AS "expires!""#,
                code_hash.as_slice(),
                terms.role == Role::Admin,
                terms.username,
                terms.email,
                i64::from(lifetime_secs),
            )
            .fetch_optional(&mut *transaction.transaction)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            row.map_or(Ok(Invited::UsernameTaken), |row| {
                open(row).map(Invited::Added)
            })
        })
    }

    fn add_password_link<'a>(
        &'a self,
        user: UserId,
        code: &'a str,
        lifetime_secs: u32,
        by: SessionKey,
    ) -> BoxFuture<'a, Result<PasswordLink, StoreError>> {
        Box::pin(async move {
            let code_hash = hash(code);
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            if !is_administrator(connection, by).await? {
                return Ok(PasswordLink::SessionEnded);
            }
            let user = user.to_string();
            if !users::lock(connection, &user).await? {
                return Ok(PasswordLink::NoAccount);
            }
            if users::is_disabled(connection, &user).await? {
                return Ok(PasswordLink::Disabled);
            }
            users::remove_password_link(connection, &user).await?;
            let row = sqlx::query_as!(
                Row,
                r#"INSERT INTO invitations (id, code_hash, user_id, expires_at)
                SELECT gen_random_uuid(), $1, id, now() + $3::bigint * interval '1 second'
                FROM users WHERE id = $2::text::uuid
                RETURNING id::text AS "id!", admin, email, user_id::text AS "user_id?",
                    (SELECT u.username FROM users u WHERE u.id = user_id) AS username,
                    (extract(epoch FROM created_at) * 1000000)::bigint AS "created!",
                    (extract(epoch FROM expires_at) * 1000000)::bigint AS "expires!""#,
                code_hash.as_slice(),
                user,
                i64::from(lifetime_secs),
            )
            .fetch_one(&mut *connection)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            open(row).map(PasswordLink::Added)
        })
    }

    fn open_links(&self) -> BoxFuture<'_, Result<Vec<OpenLink>, StoreError>> {
        Box::pin(async move {
            let rows = sqlx::query_as!(
                Row,
                r#"SELECT i.id::text AS "id!", i.admin, i.email, i.user_id::text AS "user_id?",
                    coalesce(u.username, i.username) AS username,
                    (extract(epoch FROM i.created_at) * 1000000)::bigint AS "created!",
                    (extract(epoch FROM i.expires_at) * 1000000)::bigint AS "expires!"
                FROM invitations i LEFT JOIN users u ON u.id = i.user_id
                WHERE i.expires_at > now() AND u.disabled_at IS NULL
                ORDER BY i.created_at DESC, i.id"#
            )
            .fetch_all(self.pool())
            .await
            .map_err(failure)?;
            rows.into_iter().map(open).collect()
        })
    }

    fn remove_link(
        &self,
        id: InvitationId,
    ) -> BoxFuture<'_, Result<Option<RemovedLink>, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let removed = sqlx::query_scalar!(
                "DELETE FROM invitations WHERE id = $1::text::uuid RETURNING user_id::text",
                id.to_string(),
            )
            .fetch_optional(&mut *transaction.transaction)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            removed
                .map(|user| {
                    let account = user.map(|user| stored(UserId::parse(&user))).transpose()?;
                    Ok(RemovedLink { account })
                })
                .transpose()
        })
    }

    fn link<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<Option<OpenLink>, StoreError>> {
        Box::pin(async move {
            let code_hash = hash(code);
            let row = sqlx::query_as!(
                Row,
                r#"SELECT i.id::text AS "id!", i.admin, i.email, i.user_id::text AS "user_id?",
                    coalesce(u.username, i.username) AS username,
                    (extract(epoch FROM i.created_at) * 1000000)::bigint AS "created!",
                    (extract(epoch FROM i.expires_at) * 1000000)::bigint AS "expires!"
                FROM invitations i LEFT JOIN users u ON u.id = i.user_id
                WHERE i.code_hash = $1 AND i.expires_at > now() AND u.disabled_at IS NULL"#,
                code_hash.as_slice(),
            )
            .fetch_optional(self.pool())
            .await
            .map_err(failure)?;
            row.map(open).transpose()
        })
    }

    fn create_invited_account<'a>(
        &'a self,
        code: &'a str,
        account: &'a NewAccount,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>> {
        Box::pin(async move {
            let code_hash = hash(code);
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            // Whoever comes second waits here and then finds nothing.
            let terms = sqlx::query!(
                "DELETE FROM invitations
                WHERE code_hash = $1 AND user_id IS NULL AND expires_at > clock_timestamp()
                RETURNING admin, username, email",
                code_hash.as_slice(),
            )
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?;
            let Some(terms) = terms else {
                return Ok(None);
            };
            let id = sqlx::query_scalar!(
                r#"INSERT INTO users
                    (id, username, username_normalized, email, display_name, admin, updated_at)
                VALUES (gen_random_uuid(), $1, lower(normalize($1, NFC)), $2, $3, $4, now())
                RETURNING id::text AS "id!""#,
                terms.username.as_ref().unwrap_or(&account.username),
                terms.email.as_ref().unwrap_or(&account.email),
                account.display_name,
                terms.admin,
            )
            .fetch_one(&mut *connection)
            .await
            .map_err(failure)?;
            replace_password(connection, &id, password_hash).await?;
            transaction.commit().await?;
            stored(UserId::parse(&id)).map(Some)
        })
    }

    fn set_password_with_link<'a>(
        &'a self,
        code: &'a str,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<UserId>, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            let code = hash(code);
            let user = sqlx::query_scalar!(
                r#"SELECT user_id::text AS "user!" FROM invitations
                WHERE code_hash = $1 AND user_id IS NOT NULL"#,
                code.as_slice(),
            )
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?;
            let Some(user) = user else {
                return Ok(None);
            };
            if !users::lock(connection, &user).await?
                || users::is_disabled(connection, &user).await?
            {
                return Ok(None);
            }
            // Only now nobody else can use the link or replace the password.
            let used = sqlx::query!(
                "DELETE FROM invitations WHERE code_hash = $1 AND expires_at > clock_timestamp()",
                code.as_slice(),
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            if used.rows_affected() == 0 {
                return Ok(None);
            }
            replace_password(connection, &user, password_hash).await?;
            transaction.commit().await?;
            stored(UserId::parse(&user)).map(Some)
        })
    }
}
