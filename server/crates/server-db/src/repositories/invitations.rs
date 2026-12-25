// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invitations. Their codes are hashed here, so a statement never carries one.

use server_domain::credential::BoxFuture;
use server_domain::ports::accounts::NewAccount;
use server_domain::ports::invitations::{InvitationStore, InvitationTerms, OpenInvitation};
use server_domain::ports::{StoreError, UnixMicros};
use server_domain::principal::Role;
use server_domain::record_id::{InvitationId, UserId};
use sha2::{Digest, Sha256};

use super::accounts::{replace_password, role};
use super::{failure, stored};
use crate::pool::Database;

fn hash(code: &str) -> [u8; 32] {
    Sha256::digest(code.as_bytes()).into()
}

struct Row {
    id: String,
    admin: bool,
    username: Option<String>,
    email: Option<String>,
    created: UnixMicros,
    expires: UnixMicros,
}

fn open(row: Row) -> Result<OpenInvitation, StoreError> {
    Ok(OpenInvitation {
        id: stored(InvitationId::parse(&row.id))?,
        terms: InvitationTerms {
            role: role(row.admin),
            username: row.username,
            email: row.email,
        },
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
    ) -> BoxFuture<'a, Result<Option<OpenInvitation>, StoreError>> {
        Box::pin(async move {
            let code_hash = hash(code);
            let mut transaction = self.begin_write().await?;
            let row = sqlx::query_as!(
                Row,
                r#"INSERT INTO invitations (id, code_hash, admin, username, email, expires_at)
                SELECT gen_random_uuid(), $1, $2, $3, $4, now() + $5::bigint * interval '1 second'
                WHERE NOT EXISTS (
                    SELECT 1 FROM users WHERE username_normalized = lower(normalize($3, NFC)))
                RETURNING id::text AS "id!", admin, username, email,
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
            row.map(open).transpose()
        })
    }

    fn open_invitations(&self) -> BoxFuture<'_, Result<Vec<OpenInvitation>, StoreError>> {
        Box::pin(async move {
            let rows = sqlx::query_as!(
                Row,
                r#"SELECT id::text AS "id!", admin, username, email,
                    (extract(epoch FROM created_at) * 1000000)::bigint AS "created!",
                    (extract(epoch FROM expires_at) * 1000000)::bigint AS "expires!"
                FROM invitations WHERE user_id IS NULL AND expires_at > now()
                ORDER BY created_at DESC, id"#
            )
            .fetch_all(self.pool())
            .await
            .map_err(failure)?;
            rows.into_iter().map(open).collect()
        })
    }

    fn remove_invitation(&self, id: InvitationId) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let removed = sqlx::query!(
                "DELETE FROM invitations WHERE id = $1::text::uuid",
                id.to_string(),
            )
            .execute(&mut *transaction.transaction)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            Ok(removed.rows_affected() > 0)
        })
    }

    fn invitation<'a>(
        &'a self,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<OpenInvitation>, StoreError>> {
        Box::pin(async move {
            let code_hash = hash(code);
            let row = sqlx::query_as!(
                Row,
                r#"SELECT id::text AS "id!", admin, username, email,
                    (extract(epoch FROM created_at) * 1000000)::bigint AS "created!",
                    (extract(epoch FROM expires_at) * 1000000)::bigint AS "expires!"
                FROM invitations
                WHERE code_hash = $1 AND user_id IS NULL AND expires_at > now()"#,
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
}
