// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Versions of games with their launch options, setup steps and dependencies.

use std::collections::BTreeMap;

use server_domain::data_model::{VersionKind, VersionStatus};
use server_domain::ports::library::{
    Archived, Change, Command, EmulatorReference, LaunchOption, ManifestBinding, NewVersion,
    SetupStep, Version, VersionDetails,
};
use server_domain::ports::{StoreError, UnixMicros};
use server_domain::record_id::{GameId, ObjectId, VersionId};
use sqlx::PgConnection;

use super::{Origin, change, failure, stored, stored_digest, stored_u64};

struct VersionRow {
    id: String,
    game_id: String,
    name: String,
    sort_key: String,
    kind: String,
    status: String,
    manifest_object_id: Option<String>,
    manifest_id: Option<Vec<u8>>,
    manifest_format: Option<i32>,
    descriptor_revision: Option<String>,
    manifest_size: Option<String>,
    file_count: Option<String>,
    total_size: Option<String>,
    chunk_count: Option<String>,
    archived_at: Option<UnixMicros>,
    parent_archived: bool,
    created_at: UnixMicros,
    updated_at: UnixMicros,
}

/// Selects complete versions that match the condition.
macro_rules! select_versions {
    ($condition:literal, $($argument:expr),+ $(,)?) => {
        sqlx::query_as!(
            VersionRow,
            r#"SELECT v.id::text AS "id!", v.game_id::text AS "game_id!", v.name, v.sort_key, v.kind, v.status,
                v.manifest_object_id::text AS "manifest_object_id?", v.manifest_id, v.manifest_format,
                trunc(v.descriptor_revision)::text AS "descriptor_revision?",
                trunc(v.manifest_size)::text AS "manifest_size?",
                trunc(v.file_count)::text AS "file_count?",
                trunc(v.total_size)::text AS "total_size?",
                trunc(v.chunk_count)::text AS "chunk_count?",
                (extract(epoch FROM v.archived_at) * 1000000)::bigint AS "archived_at?",
                (g.archived_at IS NOT NULL OR s.archived_at IS NOT NULL) AS "parent_archived!",
                (extract(epoch FROM v.created_at) * 1000000)::bigint AS "created_at!",
                (extract(epoch FROM v.updated_at) * 1000000)::bigint AS "updated_at!"
            FROM versions v
                JOIN games g ON g.id = v.game_id
                JOIN library_sources s ON s.id = g.library_source_id
            WHERE ($2::boolean
                OR (v.archived_at IS NULL AND g.archived_at IS NULL AND s.archived_at IS NULL))
                AND "# + $condition,
            $($argument),+
        )
    };
}

impl VersionRow {
    fn into_version(self) -> Result<Version, StoreError> {
        let manifest = self.manifest()?;
        Ok(Version {
            id: stored(VersionId::parse(&self.id))?,
            game_id: stored(GameId::parse(&self.game_id))?,
            name: self.name,
            sort_key: self.sort_key,
            kind: stored(VersionKind::from_stored(&self.kind))?,
            status: stored(VersionStatus::from_stored(&self.status))?,
            manifest,
            archived_at: self.archived_at,
            parent_archived: self.parent_archived,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }

    /// The schema stores either all manifest columns or none.
    fn manifest(&self) -> Result<Option<ManifestBinding>, StoreError> {
        let Some(object) = &self.manifest_object_id else {
            return Ok(None);
        };
        let number = |text: &Option<String>| stored_u64(stored(text.as_deref())?);
        Ok(Some(ManifestBinding {
            object_id: stored(ObjectId::parse(object))?,
            manifest_id: stored_digest(stored(self.manifest_id.as_deref())?)?,
            format: stored(self.manifest_format)?,
            descriptor_revision: number(&self.descriptor_revision)?,
            manifest_size: number(&self.manifest_size)?,
            file_count: number(&self.file_count)?,
            total_size: number(&self.total_size)?,
            chunk_count: number(&self.chunk_count)?,
        }))
    }
}

/// The versions of a game that the caller has already found to be visible.
pub(super) async fn read_all(
    connection: &mut PgConnection,
    game: GameId,
    archived: Archived,
) -> Result<Vec<Version>, StoreError> {
    select_versions!(
        "v.game_id = $1::text::uuid ORDER BY v.sort_key, v.id",
        game.to_string(),
        archived == Archived::Included,
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(VersionRow::into_version)
    .collect()
}

/// Reads a version and its lists. The connection must be in a transaction whose
/// queries share one snapshot.
pub(super) async fn read(
    connection: &mut PgConnection,
    id: VersionId,
    archived: Archived,
) -> Result<Option<VersionDetails>, StoreError> {
    let Some(row) = select_versions!(
        "v.id = $1::text::uuid",
        id.to_string(),
        archived == Archived::Included,
    )
    .fetch_optional(&mut *connection)
    .await
    .map_err(failure)?
    else {
        return Ok(None);
    };
    Ok(Some(VersionDetails {
        version: row.into_version()?,
        launch_options: read_launch_options(connection, id).await?,
        setup_steps: read_setup_steps(connection, id).await?,
        dependencies: read_dependencies(connection, id).await?,
    }))
}

/// Reads a stored JSON object whose values are all text.
fn text_map(json: &str) -> Result<BTreeMap<String, String>, StoreError> {
    stored(serde_json::from_str(json).ok())
}

async fn read_launch_options(
    connection: &mut PgConnection,
    id: VersionId,
) -> Result<Vec<LaunchOption>, StoreError> {
    sqlx::query!(
        r#"SELECT platform, launch_key, name, executable, args, working_dir, env::text AS "env!",
            hints::text AS "hints!", emulator_game_id::text AS "emulator_game_id?",
            emulator_launch_key, emulator_target_version_id::text AS "emulator_version_id?",
            emulator_suggestions
        FROM launch_options WHERE version_id = $1::text::uuid ORDER BY position"#,
        id.to_string(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(|row| {
        // The schema stores either all three columns of the reference or none.
        let emulator = match (
            row.emulator_game_id,
            row.emulator_launch_key,
            row.emulator_version_id,
        ) {
            (Some(game), Some(launch_key), Some(version)) => Some(EmulatorReference {
                game_id: stored(GameId::parse(&game))?,
                launch_key,
                version_id: stored(VersionId::parse(&version))?,
                suggestions: row.emulator_suggestions,
            }),
            _ => None,
        };
        Ok(LaunchOption {
            platform: row.platform,
            key: row.launch_key,
            name: row.name,
            command: Command {
                executable: row.executable,
                args: row.args,
                working_dir: row.working_dir,
                env: text_map(&row.env)?,
            },
            hints: text_map(&row.hints)?,
            emulator,
        })
    })
    .collect()
}

async fn read_setup_steps(
    connection: &mut PgConnection,
    id: VersionId,
) -> Result<Vec<SetupStep>, StoreError> {
    sqlx::query!(
        r#"SELECT step_id, platform, executable, args, working_dir, env::text AS "env!", idempotent
        FROM setup_steps WHERE version_id = $1::text::uuid ORDER BY position"#,
        id.to_string(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(|row| {
        Ok(SetupStep {
            id: row.step_id,
            platform: row.platform,
            command: Command {
                executable: row.executable,
                args: row.args,
                working_dir: row.working_dir,
                env: text_map(&row.env)?,
            },
            idempotent: row.idempotent,
        })
    })
    .collect()
}

async fn read_dependencies(
    connection: &mut PgConnection,
    id: VersionId,
) -> Result<Vec<VersionId>, StoreError> {
    sqlx::query_scalar!(
        r#"SELECT required_version_id::text AS "id!" FROM version_dependencies
        WHERE version_id = $1::text::uuid ORDER BY position"#,
        id.to_string(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .iter()
    .map(|required| stored(VersionId::parse(required)))
    .collect()
}

pub(super) async fn insert(
    connection: &mut PgConnection,
    origin: Origin,
    version: &NewVersion,
) -> Result<VersionId, StoreError> {
    let id = sqlx::query_scalar!(
        r#"INSERT INTO versions (id, game_id, name, sort_key, kind, created_at, updated_at)
        VALUES (
            coalesce($1::text::uuid, gen_random_uuid()), $2::text::uuid, $3, $4, $5,
            coalesce(timestamptz 'epoch' + $6::bigint * interval '1 microsecond', now()),
            coalesce(timestamptz 'epoch' + $7::bigint * interval '1 microsecond', now())
        )
        RETURNING id::text AS "id!""#,
        origin.id,
        version.game_id.to_string(),
        version.name,
        version.sort_key,
        version.kind.as_str(),
        origin.created_at,
        origin.updated_at,
    )
    .fetch_one(connection)
    .await
    .map_err(failure)?;
    stored(VersionId::parse(&id))
}

/// Locks the row against other changes. `false` when there is no such version.
async fn lock(connection: &mut PgConnection, id: &str) -> Result<bool, StoreError> {
    let found = sqlx::query_scalar!(
        r#"SELECT true AS "found!" FROM versions WHERE id = $1::text::uuid FOR NO KEY UPDATE"#,
        id,
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    Ok(found.is_some())
}

pub(super) async fn set_sort_key(
    connection: &mut PgConnection,
    id: VersionId,
    sort_key: &str,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    let updated = sqlx::query!(
        "UPDATE versions SET sort_key = $2, updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND sort_key <> $2",
        id,
        sort_key,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(change(updated.rows_affected()))
}

pub(super) async fn set_archived(
    connection: &mut PgConnection,
    id: VersionId,
    archived: bool,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    let updated = sqlx::query!(
        "UPDATE versions SET
            archived_at = CASE WHEN $2::boolean THEN clock_timestamp() END, updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND (archived_at IS NOT NULL) <> $2::boolean",
        id,
        archived,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(change(updated.rows_affected()))
}
