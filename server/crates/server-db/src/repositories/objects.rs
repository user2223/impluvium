// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The records of stored objects. Their bytes are handled elsewhere.

use std::num::NonZeroU64;

use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::library::ObjectMetadata;
use server_domain::record_id::{ObjectId, UserId};
use sqlx::PgPool;

use super::{failure, stored, stored_digest, stored_u64};

pub(super) async fn read(
    pool: &PgPool,
    id: ObjectId,
) -> Result<Option<ObjectMetadata>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT trunc(generation)::text AS "generation!", sha256, trunc(size)::text AS "size!",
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
            generation: stored(NonZeroU64::new(stored_u64(&row.generation)?))?,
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
