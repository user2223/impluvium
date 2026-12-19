// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The embedded schema migrations.
//!
//! The files live in `server/migrations` and are compiled into the binary. The
//! database keeps the checksums of the migrations applied to it. A changed
//! file makes [`migrate`] fail instead of running.

use sqlx::PgPool;
use sqlx::migrate::Migrator;

use crate::error::DbError;

/// All migrations of this build, in version order.
pub static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

/// Applies the migrations that are not applied yet. Running it again changes
/// nothing. It refuses a database whose applied history differs from this build.
pub async fn migrate(pool: &PgPool) -> Result<(), DbError> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| DbError::from(sqlx::migrate::MigrateError::from(error)))?;
    // Cancelling the migrator can leave its session lock held.
    connection.close_on_drop();
    if let Err(error) = MIGRATOR.run(&mut *connection).await {
        // The migrator may still hold its session lock.
        let _ = connection.close().await;
        return Err(DbError::from(error));
    }
    Ok(())
}
