// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Disabling and enabling accounts.

use server_domain::ports::StoreError;
use server_domain::ports::library::Change;
use server_domain::record_id::UserId;
use sqlx::PgConnection;

use super::{change, failure};

/// Locks the account and waits for transactions that are adding records to it,
/// so that a token they issue is seen afterwards. `false` when there is no
/// such account.
pub(super) async fn lock(connection: &mut PgConnection, id: &str) -> Result<bool, StoreError> {
    let found = sqlx::query_scalar!(
        r#"SELECT true AS "found!" FROM users WHERE id = $1::text::uuid FOR UPDATE"#,
        id,
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    Ok(found.is_some())
}

/// Ends every session of an account. The caller holds the lock of the account.
pub(super) async fn end_sessions(
    connection: &mut PgConnection,
    id: &str,
) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE sessions SET revoked_at = greatest(clock_timestamp(), created_at)
        WHERE user_id = $1::text::uuid AND revoked_at IS NULL",
        id,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(())
}

/// The caller holds the lock of the account.
pub(super) async fn is_disabled(
    connection: &mut PgConnection,
    id: &str,
) -> Result<bool, StoreError> {
    sqlx::query_scalar!(
        r#"SELECT disabled_at IS NOT NULL AS "disabled!" FROM users WHERE id = $1::text::uuid"#,
        id,
    )
    .fetch_one(connection)
    .await
    .map_err(failure)
}

/// Removes the link with which somebody could set a new password. The caller
/// holds the lock of the account.
pub(super) async fn remove_password_link(
    connection: &mut PgConnection,
    id: &str,
) -> Result<(), StoreError> {
    sqlx::query!("DELETE FROM invitations WHERE user_id = $1::text::uuid", id)
        .execute(connection)
        .await
        .map_err(failure)?;
    Ok(())
}

pub(super) async fn disable(
    connection: &mut PgConnection,
    id: UserId,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    let was_administrator = sqlx::query_scalar!(
        "UPDATE users SET
            disabled_at = clock_timestamp(), revocation_version = revocation_version + 1,
            updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND disabled_at IS NULL RETURNING admin",
        id,
    )
    .fetch_optional(&mut *connection)
    .await
    .map_err(failure)?;
    // API tokens are not bound to a revocation version. Without this they would
    // work again once the account is enabled.
    sqlx::query!(
        "UPDATE api_tokens SET revoked_at = greatest(clock_timestamp(), created_at)
        WHERE user_id = $1::text::uuid AND revoked_at IS NULL",
        id,
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    if was_administrator == Some(true) {
        // Nobody knows who made a link. One of this account could open another.
        sqlx::query!("DELETE FROM invitations")
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
    } else {
        remove_password_link(connection, &id).await?;
    }
    end_sessions(connection, &id).await?;
    Ok(change(u64::from(was_administrator.is_some())))
}

pub(super) async fn enable(
    connection: &mut PgConnection,
    id: UserId,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    let updated = sqlx::query!(
        "UPDATE users SET disabled_at = NULL, updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND disabled_at IS NOT NULL",
        id,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(change(updated.rows_affected()))
}
