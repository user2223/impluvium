// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Library sources.

use std::collections::HashMap;

use server_domain::credential::BoxFuture;
use server_domain::data_model::GameKind;
use server_domain::ports::StoreError;
use server_domain::ports::library::{Archived, Change, LibrarySource, LibrarySourceFields};
use server_domain::ports::sources::{
    AddedGames, FolderOutcome, KnownFolder, KnownSource, ListedSource, Obstacle, SavedSource,
    SourceStore, WantedGame, has_source,
};
use server_domain::record_id::{GameId, LibrarySourceId};
use sqlx::{PgConnection, PgExecutor, PgPool};

use super::{Origin, change, failure, stored};
use crate::pool::Database;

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

/// Locks the row against other changes and waits for transactions that are
/// adding a game to it, so that every game is seen afterwards. `false` when
/// there is no such source.
async fn lock(connection: &mut PgConnection, id: &str) -> Result<bool, StoreError> {
    let found = sqlx::query_scalar!(
        r#"SELECT true AS "found!" FROM library_sources WHERE id = $1::text::uuid FOR UPDATE"#,
        id,
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    Ok(found.is_some())
}

pub(super) async fn update(
    connection: &mut PgConnection,
    id: LibrarySourceId,
    fields: &LibrarySourceFields,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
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

/// Archives or restores a source. Its games appear or disappear with it, so
/// their entry versions rise as well.
pub(super) async fn set_archived(
    connection: &mut PgConnection,
    id: LibrarySourceId,
    archived: bool,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    let updated = sqlx::query!(
        "UPDATE library_sources SET
            archived_at = CASE WHEN $2::boolean THEN clock_timestamp() END, updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND (archived_at IS NOT NULL) <> $2::boolean",
        id,
        archived,
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    let change = change(updated.rows_affected());
    if change == Change::Changed {
        sqlx::query!(
            "UPDATE games SET entry_version = entry_version + 1 WHERE library_source_id = $1::text::uuid",
            id,
        )
        .execute(connection)
        .await
        .map_err(failure)?;
    }
    Ok(change)
}

/// All sources that are not archived, or one of them.
async fn list(
    executor: impl PgExecutor<'_>,
    id: Option<LibrarySourceId>,
) -> Result<Vec<ListedSource>, StoreError> {
    let rows = sqlx::query!(
        r#"SELECT s.id::text AS "id!", s.name, s.root_path,
            (SELECT count(*) FROM games g
                WHERE g.library_source_id = s.id AND g.archived_at IS NULL) AS "games!"
        FROM library_sources s
        WHERE s.archived_at IS NULL AND ($1::text IS NULL OR s.id = $1::text::uuid)
        ORDER BY s.name, s.id"#,
        id.map(|id| id.to_string()),
    )
    .fetch_all(executor)
    .await
    .map_err(failure)?;
    rows.into_iter()
        .map(|row| {
            Ok(ListedSource {
                id: stored(LibrarySourceId::parse(&row.id))?,
                name: row.name,
                root: row.root_path,
                games: stored(u64::try_from(row.games).ok())?,
            })
        })
        .collect()
}

/// The source with this folder: its id, its name and whether it is archived.
async fn at(
    connection: &mut PgConnection,
    root: &str,
) -> Result<Option<(LibrarySourceId, String, bool)>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT id::text AS "id!", name, archived_at IS NOT NULL AS "archived!"
        FROM library_sources WHERE root_path = $1"#,
        root,
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    row.map(|row| {
        Ok((
            stored(LibrarySourceId::parse(&row.id))?,
            row.name,
            row.archived,
        ))
    })
    .transpose()
}

/// The game of another source that has this folder or one above it.
async fn game_above(
    connection: &mut PgConnection,
    root: &str,
    own: Option<LibrarySourceId>,
) -> Result<Option<Obstacle>, StoreError> {
    let name = sqlx::query_scalar!(
        "SELECT g.name FROM games g
        JOIN library_sources s ON s.id = g.library_source_id
        CROSS JOIN LATERAL (
            SELECT rtrim(s.root_path, '/') || '/' || g.relative_path AS path
        ) AS folder
        WHERE g.archived_at IS NULL AND s.archived_at IS NULL
            AND s.id IS DISTINCT FROM $2::text::uuid
            AND ($1 = folder.path OR starts_with($1, folder.path || '/'))
        ORDER BY g.name LIMIT 1",
        root,
        own.map(|id| id.to_string()),
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    Ok(name.map(Obstacle::Game))
}

/// The other source that is in one of the games of a source with this folder.
async fn source_in_game(
    connection: &mut PgConnection,
    root: &str,
    id: LibrarySourceId,
) -> Result<Option<Obstacle>, StoreError> {
    let name = sqlx::query_scalar!(
        "SELECT s.name FROM library_sources s
        CROSS JOIN games g
        CROSS JOIN LATERAL (SELECT rtrim($1, '/') || '/' || g.relative_path AS path) AS folder
        WHERE s.archived_at IS NULL AND s.id <> $2::text::uuid
            AND g.archived_at IS NULL AND g.library_source_id = $2::text::uuid
            AND (s.root_path = folder.path OR starts_with(s.root_path, folder.path || '/'))
        ORDER BY s.name LIMIT 1",
        root,
        id.to_string(),
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    Ok(name.map(Obstacle::InnerSource))
}

async fn saved(
    connection: &mut PgConnection,
    id: LibrarySourceId,
) -> Result<SavedSource, StoreError> {
    let source = list(connection, Some(id)).await?.into_iter().next();
    Ok(SavedSource::Saved(stored(source)?))
}

async fn add(
    connection: &mut PgConnection,
    fields: &LibrarySourceFields,
) -> Result<SavedSource, StoreError> {
    let existing = at(connection, &fields.root_path).await?;
    if let Some((_, name, false)) = existing {
        return Ok(SavedSource::Blocked(Obstacle::Source(name)));
    }
    if let Some(game) = game_above(connection, &fields.root_path, None).await? {
        return Ok(SavedSource::Blocked(game));
    }
    let id = match existing {
        Some((id, _, _)) => {
            if let Some(inner) = source_in_game(connection, &fields.root_path, id).await? {
                return Ok(SavedSource::Blocked(inner));
            }
            set_archived(connection, id, false).await?;
            update(connection, id, fields).await?;
            id
        }
        None => insert(connection, Origin::default(), fields).await?,
    };
    saved(connection, id).await
}

async fn change_fields(
    connection: &mut PgConnection,
    id: LibrarySourceId,
    fields: &LibrarySourceFields,
) -> Result<SavedSource, StoreError> {
    let Some(current) = list(&mut *connection, Some(id)).await?.into_iter().next() else {
        return Ok(SavedSource::NotFound);
    };
    if current.root != fields.root_path {
        let obstacle = match at(connection, &fields.root_path).await? {
            Some((_, name, false)) => Some(Obstacle::Source(name)),
            Some((_, name, true)) => Some(Obstacle::RemovedSource(name)),
            None => match game_above(connection, &fields.root_path, Some(id)).await? {
                Some(game) => Some(game),
                None => source_in_game(connection, &fields.root_path, id).await?,
            },
        };
        if let Some(obstacle) = obstacle {
            return Ok(SavedSource::Blocked(obstacle));
        }
    }
    update(connection, id, fields).await?;
    saved(connection, id).await
}

async fn remove(
    connection: &mut PgConnection,
    id: LibrarySourceId,
) -> Result<Option<u64>, StoreError> {
    let Some(source) = list(&mut *connection, Some(id)).await?.into_iter().next() else {
        return Ok(None);
    };
    // Without games there is nothing to keep, and the folder becomes free.
    let deleted = sqlx::query!(
        "DELETE FROM library_sources s WHERE id = $1::text::uuid
            AND NOT EXISTS (SELECT 1 FROM games g WHERE g.library_source_id = s.id)
            AND NOT EXISTS (SELECT 1 FROM version_sources v WHERE v.library_source_id = s.id)",
        id.to_string(),
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    if deleted.rows_affected() == 0 {
        set_archived(connection, id, true).await?;
    }
    Ok(Some(source.games))
}

/// Every folder is there. The row of the source is locked, so nobody else adds
/// a game to it meanwhile.
async fn add_games(
    connection: &mut PgConnection,
    id: LibrarySourceId,
    root: &str,
    games: &[WantedGame],
) -> Result<AddedGames, StoreError> {
    if !lock(connection, &id.to_string()).await? {
        return Ok(AddedGames::SourceChanged);
    }
    let sources = list(&mut *connection, None).await?;
    if !sources
        .iter()
        .any(|source| source.id == id && source.root == root)
    {
        return Ok(AddedGames::SourceChanged);
    }
    let others = sources.into_iter().filter(|source| source.id != id);
    let others: Vec<String> = others.map(|source| source.root).collect();
    let folders: Vec<String> = games.iter().map(|game| game.folder.clone()).collect();
    let known = sqlx::query!(
        r#"SELECT relative_path, archived_at IS NOT NULL AS "archived!" FROM games
        WHERE library_source_id = $1::text::uuid AND relative_path = ANY($2)"#,
        id.to_string(),
        &folders,
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(failure)?;
    let mut known: HashMap<String, bool> = known
        .into_iter()
        .map(|row| (row.relative_path, row.archived))
        .collect();
    let (mut outcomes, mut new, mut names, mut back) = (vec![], vec![], vec![], vec![]);
    for game in games {
        let folder = game.folder.clone();
        outcomes.push(if has_source(root, &folder, &others) {
            FolderOutcome::NotFound
        } else {
            // The same folder twice is there the second time.
            match known.insert(folder.clone(), false) {
                Some(false) => FolderOutcome::AlreadyThere,
                Some(true) => {
                    back.push(folder);
                    FolderOutcome::Restored
                }
                None => {
                    new.push(folder);
                    names.push(game.name.clone());
                    FolderOutcome::Added
                }
            }
        });
    }
    sqlx::query!(
        "INSERT INTO games
            (id, library_source_id, relative_path, kind, name, short_description, description, updated_at)
        SELECT gen_random_uuid(), $1::text::uuid, wanted.folder, $2, wanted.name, '', '', now()
        FROM unnest($3::text[], $4::text[]) AS wanted (folder, name)",
        id.to_string(),
        GameKind::Game.as_str(),
        &new,
        &names,
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    sqlx::query!(
        "UPDATE games SET archived_at = NULL, entry_version = entry_version + 1, updated_at = clock_timestamp()
        WHERE library_source_id = $1::text::uuid AND relative_path = ANY($2) AND archived_at IS NOT NULL",
        id.to_string(),
        &back,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(AddedGames::Added(outcomes))
}

impl SourceStore for Database {
    fn sources(&self) -> BoxFuture<'_, Result<Vec<ListedSource>, StoreError>> {
        Box::pin(list(self.pool(), None))
    }

    fn is_removed<'a>(&'a self, root: &'a str) -> BoxFuture<'a, Result<bool, StoreError>> {
        Box::pin(async move {
            sqlx::query_scalar!(
                r#"SELECT EXISTS (
                    SELECT 1 FROM library_sources WHERE root_path = $1 AND archived_at IS NOT NULL
                ) AS "removed!""#,
                root,
            )
            .fetch_one(self.pool())
            .await
            .map_err(failure)
        })
    }

    fn known_source(
        &self,
        id: LibrarySourceId,
    ) -> BoxFuture<'_, Result<Option<KnownSource>, StoreError>> {
        Box::pin(async move {
            let mut snapshot = self.snapshot().await?;
            let mut sources = list(&mut *snapshot, None).await?;
            let Some(position) = sources.iter().position(|source| source.id == id) else {
                return Ok(None);
            };
            let source = sources.swap_remove(position);
            let games = sqlx::query!(
                r#"SELECT id::text AS "id!", relative_path, name, archived_at IS NOT NULL AS "archived!"
                FROM games WHERE library_source_id = $1::text::uuid ORDER BY relative_path"#,
                id.to_string(),
            )
            .fetch_all(&mut *snapshot)
            .await
            .map_err(failure)?;
            let names = sqlx::query_scalar!(
                "SELECT g.name FROM games g JOIN library_sources s ON s.id = g.library_source_id
                WHERE g.archived_at IS NULL AND s.archived_at IS NULL",
            )
            .fetch_all(&mut *snapshot)
            .await
            .map_err(failure)?;
            snapshot.commit().await.map_err(failure)?;
            Ok(Some(KnownSource {
                root: source.root,
                games: games
                    .into_iter()
                    .map(|row| {
                        Ok(KnownFolder {
                            game: stored(GameId::parse(&row.id))?,
                            folder: row.relative_path,
                            name: row.name,
                            archived: row.archived,
                        })
                    })
                    .collect::<Result<_, StoreError>>()?,
                other_roots: sources.into_iter().map(|source| source.root).collect(),
                names,
            }))
        })
    }

    fn add_source<'a>(
        &'a self,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<SavedSource, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_exclusive_write().await?;
            let outcome = add(&mut transaction.transaction, fields).await?;
            transaction.commit().await?;
            Ok(outcome)
        })
    }

    fn change_source<'a>(
        &'a self,
        id: LibrarySourceId,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<SavedSource, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_exclusive_write().await?;
            let outcome = change_fields(&mut transaction.transaction, id, fields).await?;
            transaction.commit().await?;
            Ok(outcome)
        })
    }

    fn remove_source(&self, id: LibrarySourceId) -> BoxFuture<'_, Result<Option<u64>, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_exclusive_write().await?;
            let games = remove(&mut transaction.transaction, id).await?;
            transaction.commit().await?;
            Ok(games)
        })
    }

    fn add_games<'a>(
        &'a self,
        id: LibrarySourceId,
        root: &'a str,
        games: &'a [WantedGame],
    ) -> BoxFuture<'a, Result<AddedGames, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let added = add_games(&mut transaction.transaction, id, root, games).await?;
            transaction.commit().await?;
            Ok(added)
        })
    }
}
