// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The records of stored objects. Their files are in the object store.

use std::collections::HashSet;

use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::catalog::Viewer;
use server_domain::ports::library::{Archived, GameScope, ObjectMetadata};
use server_domain::ports::objects::{CleanupLimit, FoundObject, StagedObject};
use server_domain::record_id::{ObjectId, UserId};
use sqlx::{PgConnection, PgPool};

use super::games::of_visible_games;
use super::{failure, stored, stored_digest, stored_u64};

pub(super) async fn read(
    pool: &PgPool,
    id: ObjectId,
) -> Result<Option<ObjectMetadata>, StoreError> {
    let found = find(pool, id, None).await?;
    Ok(found.map(|found| found.metadata))
}

/// Reads an object and whether the viewer may see a game that has it. Every
/// use is looked up by its own index.
pub(crate) async fn find(
    pool: &PgPool,
    id: ObjectId,
    viewer: Option<Viewer>,
) -> Result<Option<FoundObject>, StoreError> {
    let nobody = GameScope {
        archived: Archived::Hidden,
        restricted_for: None,
    };
    let scope = viewer.map_or(nobody, Viewer::scope);
    let row = of_visible_games!(
        query,
        r#"SELECT o.sha256, trunc(o.size)::text AS "size!", o.mime, o.purpose, o.visibility,
            o.owner_user_id::text AS "owner?",
            (extract(epoch FROM o.created_at) * 1000000)::bigint AS "created_at!",
            $4::boolean AND o.purpose = 'game_image' AND EXISTS (
                SELECT 1 FROM (
                    SELECT id FROM games WHERE cover_object_id = $3::text::uuid
                    UNION ALL SELECT id FROM games WHERE banner_object_id = $3::text::uuid
                    UNION ALL SELECT id FROM games WHERE icon_object_id = $3::text::uuid
                    UNION ALL SELECT game_id FROM game_images WHERE object_id = $3::text::uuid
                ) AS used
                    JOIN games g ON g.id = used.id
                    JOIN library_sources s ON s.id = g.library_source_id
                WHERE "#,
        r#") AS "in_visible_game!"
        FROM stored_objects o WHERE o.id = $3::text::uuid"#,
        scope,
        id.to_string(),
        viewer.is_some(),
    )
    .fetch_optional(pool)
    .await
    .map_err(failure)?;
    row.map(|row| {
        Ok(FoundObject {
            metadata: ObjectMetadata {
                id,
                sha256: stored_digest(&row.sha256)?,
                size: stored_u64(&row.size)?,
                media_type: row.mime,
                purpose: stored(ObjectPurpose::from_stored(&row.purpose))?,
                visibility: stored(ObjectVisibility::from_stored(&row.visibility))?,
                owner: row
                    .owner
                    .map(|owner| stored(UserId::parse(&owner)))
                    .transpose()?,
                created_at: row.created_at,
            },
            in_visible_game: row.in_visible_game,
        })
    })
    .transpose()
}

/// An id for an object whose file is about to be written.
pub(super) async fn new_id(pool: &PgPool) -> Result<ObjectId, StoreError> {
    let id = sqlx::query_scalar!(r#"SELECT gen_random_uuid()::text AS "id!""#)
        .fetch_one(pool)
        .await
        .map_err(failure)?;
    stored(ObjectId::parse(&id))
}

pub(super) async fn insert(
    connection: &mut PgConnection,
    staged: &StagedObject,
) -> Result<ObjectId, StoreError> {
    let object = staged.object();
    sqlx::query!(
        "INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility, owner_user_id)
        VALUES ($1::text::uuid, $2, $3::text::numeric, $4, $5, $6, $7::text::uuid)",
        staged.id().to_string(),
        staged.sha256().as_slice(),
        staged.size().to_string(),
        staged.format().media_type(),
        object.purpose.as_str(),
        object.visibility.as_str(),
        object.owner.map(|owner| owner.to_string()),
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(staged.id())
}

/// An object that has no record any more.
pub(crate) struct Trashed {
    pub(crate) id: ObjectId,
    /// Its time in the trash is over.
    pub(crate) expired: bool,
}

pub(super) async fn trashed(pool: &PgPool) -> Result<Vec<Trashed>, StoreError> {
    sqlx::query!(
        r#"SELECT id::text AS "id!", trashed_at <= now() - interval '14 days' AS "expired!"
        FROM trashed_objects ORDER BY id"#
    )
    .fetch_all(pool)
    .await
    .map_err(failure)?
    .into_iter()
    .map(|row| {
        Ok(Trashed {
            id: stored(ObjectId::parse(&row.id))?,
            expired: row.expired,
        })
    })
    .collect()
}

/// Deletes the entries of objects whose files are gone.
pub(super) async fn forget(
    connection: &mut PgConnection,
    ids: &[String],
) -> Result<u64, StoreError> {
    let deleted = sqlx::query!(
        "DELETE FROM trashed_objects WHERE id = ANY ($1::text[]::uuid[])",
        ids
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(deleted.rows_affected())
}

/// The ids of all objects and of those in the trash, as their files are named.
pub(super) async fn names(pool: &PgPool) -> Result<(HashSet<String>, HashSet<String>), StoreError> {
    let rows = sqlx::query!(
        r#"SELECT id::text AS "id!", false AS "trashed!" FROM stored_objects
        UNION ALL SELECT id::text, true FROM trashed_objects"#
    )
    .fetch_all(pool)
    .await
    .map_err(failure)?;
    let (mut stored, mut trashed) = (HashSet::new(), HashSet::new());
    for row in rows {
        if row.trashed {
            trashed.insert(row.id);
        } else {
            stored.insert(row.id);
        }
    }
    Ok((stored, trashed))
}

#[derive(Default)]
pub(crate) struct Trashing {
    pub(crate) trashed: u64,
    pub(crate) held_back: Option<u64>,
}

/// Replaces the records of unused objects with entries in the trash. The
/// connection must be in a transaction with exclusive write access, so that no
/// use can be added in between.
///
/// The query names every column that refers to an object. A test compares it
/// with the foreign keys of the schema, and a use it does not know of makes the
/// deletion fail.
pub(super) async fn trash_unused(
    connection: &mut PgConnection,
    limit: CleanupLimit,
) -> Result<Trashing, StoreError> {
    let unused = sqlx::query_scalar!(
        r#"SELECT o.id::text AS "id!" FROM stored_objects o
        WHERE o.created_at < now() - interval '7 days'
            AND NOT EXISTS (SELECT 1 FROM articles r WHERE r.image_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM companies r WHERE r.banner_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM companies r WHERE r.logo_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM game_images r WHERE r.object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM games r WHERE r.banner_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM games r WHERE r.cover_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM games r WHERE r.icon_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM save_slot_revisions r WHERE r.object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM screenshots r WHERE r.object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM server_settings r WHERE r.logo_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM users r WHERE r.avatar_object_id = o.id)
            AND NOT EXISTS (SELECT 1 FROM versions r WHERE r.manifest_object_id = o.id)"#
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(failure)?;
    let count = stored(u64::try_from(unused.len()).ok())?;
    if limit == CleanupLimit::Respect && count > 50 {
        let total = sqlx::query_scalar!(r#"SELECT count(*) AS "total!" FROM stored_objects"#)
            .fetch_one(&mut *connection)
            .await
            .map_err(failure)?;
        if count.saturating_mul(5) > stored(u64::try_from(total).ok())? {
            return Ok(Trashing {
                trashed: 0,
                held_back: Some(count),
            });
        }
    }
    let trashed = sqlx::query!(
        "WITH unused AS (
            DELETE FROM stored_objects WHERE id = ANY ($1::text[]::uuid[]) RETURNING id, sha256, size
        )
        INSERT INTO trashed_objects (id, sha256, size, trashed_at)
        SELECT id, sha256, size, clock_timestamp() FROM unused",
        unused.as_slice(),
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(Trashing {
        trashed: trashed.rows_affected(),
        held_back: None,
    })
}
