// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The records of stored objects. Their files are in the object store.

use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::library::ObjectMetadata;
use server_domain::ports::objects::StagedObject;
use server_domain::record_id::{ObjectId, UserId};
use sqlx::{PgConnection, PgPool};

use super::{failure, stored, stored_digest, stored_u64};

pub(super) async fn read(
    pool: &PgPool,
    id: ObjectId,
) -> Result<Option<ObjectMetadata>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT sha256, trunc(size)::text AS "size!",
            mime, purpose, visibility, owner_user_id::text AS "owner?",
            (extract(epoch FROM created_at) * 1000000)::bigint AS "created_at!"
        FROM stored_objects WHERE id = $1::text::uuid"#,
        id.to_string(),
    )
    .fetch_optional(pool)
    .await
    .map_err(failure)?;
    row.map(|row| {
        Ok(ObjectMetadata {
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
