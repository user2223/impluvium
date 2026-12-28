// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The library and the collections of each account. Every list is looked up
//! together with its account, so nobody reaches one of somebody else.

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::catalog::{CardQuery, Viewer};
use server_domain::ports::collections::{
    CollectionName, CollectionSummary, Collections, ListFilter, ListSummary, ListedGames, OwnList,
    OwnLists,
};
use server_domain::ports::library::GameFilter;
use server_domain::record_id::{CollectionId, GameId};
use sqlx::PgConnection;

use super::catalog::{cards, sorted};
use super::{failure, games, stored};
use crate::pool::Database;

/// Finds a list and keeps it from being deleted until the transaction ends.
async fn find(
    connection: &mut PgConnection,
    viewer: Viewer,
    list: OwnList,
) -> Result<Option<String>, StoreError> {
    let id = match list {
        OwnList::Library => None,
        OwnList::Collection(id) => Some(id.to_string()),
    };
    sqlx::query_scalar!(
        r#"SELECT id::text AS "id!" FROM collections
        WHERE user_id = $1::text::uuid AND CASE WHEN $2::text IS NULL THEN kind = 'library'
            ELSE id = $2::text::uuid AND kind IS NULL END
        FOR KEY SHARE"#,
        viewer.account().to_string(),
        id,
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)
}

async fn read_lists(
    connection: &mut PgConnection,
    viewer: Viewer,
    game: Option<GameId>,
) -> Result<OwnLists, StoreError> {
    let rows = games::of_visible_games!(
        query,
        r#"SELECT c.id::text AS "id!", c.name, c.kind IS NOT NULL AS "library!",
            count(shown.game_id) AS "games!",
            coalesce(bool_or(shown.game_id = $4::text::uuid), false) AS "holds_game!"
        FROM collections c LEFT JOIN (
            SELECT e.collection_id, e.game_id FROM collection_entries e
                JOIN collections own ON own.id = e.collection_id AND own.user_id = $3::text::uuid
                JOIN games g ON g.id = e.game_id
                JOIN library_sources s ON s.id = g.library_source_id
            WHERE "#,
        ") AS shown ON shown.collection_id = c.id
        WHERE c.user_id = $3::text::uuid
        GROUP BY c.id ORDER BY c.name, c.id",
        viewer.scope(),
        viewer.account().to_string(),
        game.map(|game| game.to_string()),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?;
    let mut lists = OwnLists::default();
    for row in rows {
        let summary = ListSummary {
            games: stored(u64::try_from(row.games).ok())?,
            holds_game: row.holds_game,
        };
        if row.library {
            lists.library = summary;
        } else {
            lists.collections.push(CollectionSummary {
                id: stored(CollectionId::parse(&row.id))?,
                name: row.name,
                summary,
            });
        }
    }
    Ok(lists)
}

/// Finds the library, or begins it.
async fn library(connection: &mut PgConnection, viewer: Viewer) -> Result<String, StoreError> {
    sqlx::query!(
        "INSERT INTO collections (id, user_id, name, kind)
        VALUES (gen_random_uuid(), $1::text::uuid, 'Library', 'library')
        ON CONFLICT (user_id, kind) DO NOTHING",
        viewer.account().to_string(),
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    stored(find(connection, viewer, OwnList::Library).await?)
}

impl Collections for Database {
    fn lists(
        &self,
        viewer: Viewer,
        game: Option<GameId>,
    ) -> BoxFuture<'_, Result<OwnLists, StoreError>> {
        Box::pin(async move {
            let mut connection = self.pool().acquire().await.map_err(failure)?;
            read_lists(&mut connection, viewer, game).await
        })
    }

    fn games(
        &self,
        viewer: Viewer,
        list: OwnList,
        query: CardQuery,
    ) -> BoxFuture<'_, Result<Option<ListedGames>, StoreError>> {
        Box::pin(async move {
            let mut snapshot = self.snapshot().await?;
            let name = match list {
                OwnList::Library => None,
                OwnList::Collection(id) => {
                    let name = sqlx::query_scalar!(
                        "SELECT name FROM collections
                        WHERE id = $1::text::uuid AND user_id = $2::text::uuid AND kind IS NULL",
                        id.to_string(),
                        viewer.account().to_string(),
                    )
                    .fetch_optional(&mut *snapshot)
                    .await
                    .map_err(failure)?;
                    if name.is_none() {
                        return Ok(None);
                    }
                    name
                }
            };
            let filter = GameFilter {
                own_list: Some(ListFilter {
                    owner: viewer.account(),
                    list,
                }),
                name_contains: query.name,
                ..GameFilter::default()
            };
            let (sort, direction) = sorted(query.order);
            let found = games::list(
                &mut snapshot,
                viewer.scope(),
                &filter,
                sort,
                direction,
                query.window,
                async {},
            )
            .await?;
            snapshot.commit().await.map_err(failure)?;
            Ok(Some(ListedGames {
                name,
                cards: cards(found),
            }))
        })
    }

    fn create(
        &self,
        viewer: Viewer,
        name: CollectionName,
    ) -> BoxFuture<'_, Result<CollectionId, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let id = sqlx::query_scalar!(
                r#"INSERT INTO collections (id, user_id, name)
                VALUES (gen_random_uuid(), $1::text::uuid, $2) RETURNING id::text AS "id!""#,
                viewer.account().to_string(),
                name.as_str(),
            )
            .fetch_one(&mut *transaction.transaction)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            stored(CollectionId::parse(&id))
        })
    }

    fn delete(&self, viewer: Viewer, id: CollectionId) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async move {
            let id = id.to_string();
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            // Waits for games that are being added right now.
            let found = sqlx::query_scalar!(
                r#"SELECT true AS "found!" FROM collections
                WHERE id = $1::text::uuid AND user_id = $2::text::uuid AND kind IS NULL
                FOR UPDATE"#,
                id,
                viewer.account().to_string(),
            )
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?;
            if found.is_none() {
                return Ok(false);
            }
            sqlx::query!(
                "DELETE FROM collection_entries WHERE collection_id = $1::text::uuid",
                id
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            sqlx::query!("DELETE FROM collections WHERE id = $1::text::uuid", id)
                .execute(&mut *connection)
                .await
                .map_err(failure)?;
            transaction.commit().await?;
            Ok(true)
        })
    }

    fn add(
        &self,
        viewer: Viewer,
        list: OwnList,
        game: GameId,
    ) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            if !games::is_visible(connection, game, viewer.scope()).await? {
                return Ok(false);
            }
            let list = match list {
                OwnList::Library => Some(library(connection, viewer).await?),
                OwnList::Collection(_) => find(connection, viewer, list).await?,
            };
            let Some(list) = list else {
                return Ok(false);
            };
            sqlx::query!(
                "INSERT INTO collection_entries (collection_id, game_id)
                VALUES ($1::text::uuid, $2::text::uuid) ON CONFLICT DO NOTHING",
                list,
                game.to_string(),
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            Ok(true)
        })
    }

    fn remove(
        &self,
        viewer: Viewer,
        list: OwnList,
        game: GameId,
    ) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            let Some(found) = find(connection, viewer, list).await? else {
                return Ok(list == OwnList::Library);
            };
            sqlx::query!(
                "DELETE FROM collection_entries
                WHERE collection_id = $1::text::uuid AND game_id = $2::text::uuid",
                found,
                game.to_string(),
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            transaction.commit().await?;
            Ok(true)
        })
    }
}
