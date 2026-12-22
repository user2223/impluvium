// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Library sources.

use server_domain::ports::StoreError;
use server_domain::ports::library::{Archived, Change, LibrarySource, LibrarySourceFields};
use server_domain::record_id::LibrarySourceId;
use sqlx::{PgConnection, PgPool};

use super::{Origin, change, failure, stored};

pub(super) async fn read(
    pool: &PgPool,
    id: LibrarySourceId,
    archived: Archived,
) -> Result<Option<LibrarySource>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT name, root_path,
            (extract(epoch FROM archived_at) * 1000000)::bigint AS "archived_at?",
            (extract(epoch FROM created_at) * 1000000)::bigint AS "created_at!",
            (extract(epoch FROM updated_at) * 1000000)::bigint AS "updated_at!"
        FROM library_sources
        WHERE id = $1::text::uuid AND ($2::boolean OR archived_at IS NULL)"#,
        id.to_string(),
        archived == Archived::Included,
    )
    .fetch_optional(pool)
    .await
    .map_err(failure)?;
    Ok(row.map(|row| LibrarySource {
        id,
        name: row.name,
        root_path: row.root_path,
        archived_at: row.archived_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }))
}

pub(super) async fn insert(
    connection: &mut PgConnection,
    origin: Origin,
    fields: &LibrarySourceFields,
) -> Result<LibrarySourceId, StoreError> {
    let id = sqlx::query_scalar!(
        r#"INSERT INTO library_sources (id, name, root_path, created_at, updated_at)
        VALUES (
            coalesce($1::text::uuid, gen_random_uuid()), $2, $3,
            coalesce(timestamptz 'epoch' + $4::bigint * interval '1 microsecond', now()),
            coalesce(timestamptz 'epoch' + $5::bigint * interval '1 microsecond', now())
        )
        RETURNING id::text AS "id!""#,
        origin.id,
        fields.name,
        fields.root_path,
        origin.created_at,
        origin.updated_at,
    )
    .fetch_one(connection)
    .await
    .map_err(failure)?;
    stored(LibrarySourceId::parse(&id))
}

pub(super) async fn update(
    connection: &mut PgConnection,
    id: LibrarySourceId,
    fields: &LibrarySourceFields,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    let found = sqlx::query_scalar!(
        r#"SELECT true AS "found!" FROM library_sources WHERE id = $1::text::uuid FOR NO KEY UPDATE"#,
        id,
    )
    .fetch_optional(&mut *connection)
    .await
    .map_err(failure)?;
    if found.is_none() {
        return Ok(Change::NotFound);
    }
    let updated = sqlx::query!(
        "UPDATE library_sources SET name = $2, root_path = $3, updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND (name, root_path) IS DISTINCT FROM ($2, $3)",
        id,
        fields.name,
        fields.root_path,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(change(updated.rows_affected()))
}
