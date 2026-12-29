// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Games, their images and the related records shown with them.

use std::collections::BTreeSet;

use server_domain::data_model::{AgeRatingOrganization, GameCompanyRole, GameImageRole, GameKind};
use server_domain::object::ObjectPurpose;
use server_domain::ports::catalog::{Card, CardDetails, Cards};
use server_domain::ports::collections::OwnList;
use server_domain::ports::library::{
    AgeRating, Archived, Change, CompanySummary, Game, GameDetails, GameFields, GameFilter,
    GameImages, GameList, GamePatch, GameScope, GameSort, ListWindow, MetadataReference, NewGame,
    ReviewSummary, SortDirection, Tag,
};
use server_domain::ports::{StoreError, UnixMicros};
use server_domain::record_id::{AgeRatingId, CompanyId, GameId, LibrarySourceId, ObjectId, TagId};
use sqlx::PgConnection;

use super::{Origin, change, failure, stored, stored_u64};

/// Runs a query macro of sqlx on the games `g` of the sources `s` that the
/// scope shows. This is the only place with that rule. The scope takes `$1` and
/// `$2`, the arguments of the caller follow.
macro_rules! of_visible_games {
    ($query:ident, $before:literal, $after:literal, $scope:expr $(, $argument:expr)* $(,)?) => {
        sqlx::$query!(
            $before
                + r#"($1::boolean OR (g.archived_at IS NULL AND s.archived_at IS NULL))
                AND ($2::text IS NULL OR NOT EXISTS (
                        SELECT 1 FROM user_group_memberships m
                            JOIN banned_age_ratings b ON b.group_id = m.group_id
                        WHERE m.user_id = $2::text::uuid
                    )
                    OR (EXISTS (SELECT 1 FROM game_age_ratings r WHERE r.game_id = g.id)
                        AND NOT EXISTS (
                            SELECT 1 FROM game_age_ratings r
                                JOIN banned_age_ratings b
                                    ON b.organization = r.organization AND b.rating = r.rating
                                JOIN user_group_memberships m ON m.group_id = b.group_id
                            WHERE r.game_id = g.id AND m.user_id = $2::text::uuid
                        )))"#
                + $after,
            $scope.archived == server_domain::ports::library::Archived::Included,
            $scope.restricted_for.map(|user| user.to_string()),
            $($argument),*
        )
    };
}

pub(super) use of_visible_games;

pub(super) async fn is_visible(
    connection: &mut PgConnection,
    id: GameId,
    scope: GameScope,
) -> Result<bool, StoreError> {
    of_visible_games!(
        query_scalar,
        r#"SELECT EXISTS (
            SELECT 1 FROM games g JOIN library_sources s ON s.id = g.library_source_id
            WHERE g.id = $3::text::uuid AND "#,
        r#") AS "visible!""#,
        scope,
        id.to_string(),
    )
    .fetch_one(connection)
    .await
    .map_err(failure)
}

/// Reads what the page of one game shows.
pub(super) async fn read_card(
    connection: &mut PgConnection,
    id: GameId,
    scope: GameScope,
) -> Result<Option<CardDetails>, StoreError> {
    let row = of_visible_games!(
        query,
        r#"SELECT g.name, (extract(epoch FROM g.created_at) * 1000000)::bigint AS "added_at!",
            g.cover_object_id::text AS "cover?", g.short_description, g.description,
            (extract(epoch FROM g.released_at) * 1000000)::bigint AS "released_at?",
            g.banner_object_id::text AS "banner?",
            ARRAY (SELECT i.object_id::text FROM game_images i
                WHERE i.game_id = g.id AND i.role = 'carousel' ORDER BY i.position) AS "images!"
        FROM games g JOIN library_sources s ON s.id = g.library_source_id
        WHERE g.id = $3::text::uuid AND "#,
        "",
        scope,
        id.to_string(),
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    row.map(|row| {
        Ok(CardDetails {
            card: Card {
                id,
                name: row.name,
                added_at: row.added_at,
                cover: optional_object(row.cover)?,
            },
            short_description: row.short_description,
            description: row.description,
            released_at: row.released_at,
            banner: optional_object(row.banner)?,
            images: object_list(&row.images)?,
        })
    })
    .transpose()
}

struct GameRow {
    id: String,
    library_source_id: String,
    relative_path: String,
    kind: String,
    name: String,
    short_description: String,
    description: String,
    released_at: Option<UnixMicros>,
    metadata_source: Option<String>,
    metadata_id: Option<String>,
    featured: bool,
    icon: Option<String>,
    banner: Option<String>,
    cover: Option<String>,
    carousel: Vec<String>,
    library: Vec<String>,
    entry_version: String,
    archived_at: Option<UnixMicros>,
    source_archived: bool,
    created_at: UnixMicros,
    updated_at: UnixMicros,
}

/// Selects complete games that match the condition.
macro_rules! select_games {
    ($condition:literal, $($argument:expr),+ $(,)?) => {
        sqlx::query_as!(
            GameRow,
            r#"SELECT g.id::text AS "id!", g.library_source_id::text AS "library_source_id!",
                g.relative_path, g.kind, g.name, g.short_description, g.description,
                (extract(epoch FROM g.released_at) * 1000000)::bigint AS "released_at?",
                g.metadata_source, g.metadata_id, g.featured,
                g.icon_object_id::text AS "icon?", g.banner_object_id::text AS "banner?",
                g.cover_object_id::text AS "cover?",
                ARRAY (SELECT i.object_id::text FROM game_images i
                    WHERE i.game_id = g.id AND i.role = 'carousel' ORDER BY i.position) AS "carousel!",
                ARRAY (SELECT i.object_id::text FROM game_images i
                    WHERE i.game_id = g.id AND i.role = 'library' ORDER BY i.position) AS "library!",
                trunc(g.entry_version)::text AS "entry_version!",
                (extract(epoch FROM g.archived_at) * 1000000)::bigint AS "archived_at?",
                s.archived_at IS NOT NULL AS "source_archived!",
                (extract(epoch FROM g.created_at) * 1000000)::bigint AS "created_at!",
                (extract(epoch FROM g.updated_at) * 1000000)::bigint AS "updated_at!"
            FROM games g JOIN library_sources s ON s.id = g.library_source_id
            WHERE "# + $condition,
            $($argument),+
        )
    };
}

impl GameRow {
    fn into_game(self) -> Result<Game, StoreError> {
        Ok(Game {
            id: stored(GameId::parse(&self.id))?,
            library_source_id: stored(LibrarySourceId::parse(&self.library_source_id))?,
            relative_path: self.relative_path,
            fields: GameFields {
                kind: stored(GameKind::from_stored(&self.kind))?,
                name: self.name,
                short_description: self.short_description,
                description: self.description,
                released_at: self.released_at,
                metadata: self
                    .metadata_source
                    .zip(self.metadata_id)
                    .map(|(source, id)| MetadataReference { source, id }),
                featured: self.featured,
            },
            images: GameImages {
                icon: optional_object(self.icon)?,
                banner: optional_object(self.banner)?,
                cover: optional_object(self.cover)?,
                carousel: object_list(&self.carousel)?,
                library: object_list(&self.library)?,
            },
            entry_version: stored_u64(&self.entry_version)?,
            archived_at: self.archived_at,
            source_archived: self.source_archived,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

fn optional_object(id: Option<String>) -> Result<Option<ObjectId>, StoreError> {
    id.map(|id| stored(ObjectId::parse(&id))).transpose()
}

fn object_list(ids: &[String]) -> Result<Vec<ObjectId>, StoreError> {
    ids.iter().map(|id| stored(ObjectId::parse(id))).collect()
}

/// Reads a game and its related records. The connection must be in a
/// transaction whose queries share one snapshot.
pub(super) async fn read(
    connection: &mut PgConnection,
    id: GameId,
    scope: GameScope,
) -> Result<Option<GameDetails>, StoreError> {
    if !is_visible(connection, id, scope).await? {
        return Ok(None);
    }
    let row = select_games!("g.id = $1::text::uuid", id.to_string())
        .fetch_one(&mut *connection)
        .await
        .map_err(failure)?;
    let (developers, publishers) = read_companies(connection, id).await?;
    Ok(Some(GameDetails {
        game: row.into_game()?,
        developers,
        publishers,
        tags: read_tags(connection, id).await?,
        age_ratings: read_age_ratings(connection, id).await?,
        reviews: read_reviews(connection, id).await?,
        platforms: read_platforms(connection, id, scope.archived).await?,
    }))
}

/// The games on one part of a list, in its order, and the size of all of it.
struct Matches {
    ids: Vec<String>,
    total: u64,
}

/// Finds the games of a list.
///
/// The filters are parameters of one fixed query, so no input ever becomes
/// part of the SQL text.
async fn find(
    connection: &mut PgConnection,
    scope: GameScope,
    filter: &GameFilter,
    sort: GameSort,
    direction: SortDirection,
    window: ListWindow,
) -> Result<Matches, StoreError> {
    let tags: Option<Vec<String>> = filter
        .tags
        .as_ref()
        .map(|tags| tags.iter().map(ToString::to_string).collect());
    let company = filter.company.as_ref();
    let roles: Vec<String> = company
        .iter()
        .flat_map(|company| &company.roles)
        .map(|role| role.as_str().to_owned())
        .collect();
    let sort = match sort {
        GameSort::Released => "released",
        GameSort::Added => "added",
        GameSort::Name => "name",
    };
    let matches = of_visible_games!(
        query,
        r#"WITH matching AS (
            SELECT g.id, g.name, g.released_at, g.created_at
            FROM games g JOIN library_sources s ON s.id = g.library_source_id
            WHERE "#,
        r#"
                AND ($3::text IS NULL OR g.kind = $3)
                AND ($4::text[] IS NULL OR EXISTS (
                    SELECT 1 FROM game_tag_links l
                    WHERE l.game_id = g.id AND l.tag_id = ANY ($4::text[]::uuid[])
                ))
                AND ($5::integer[] IS NULL OR EXISTS (
                    SELECT 1 FROM versions v
                    WHERE v.game_id = g.id AND ($1::boolean OR v.archived_at IS NULL) AND (
                        EXISTS (SELECT 1 FROM launch_options o
                            WHERE o.version_id = v.id AND o.platform = ANY ($5::integer[]))
                        OR EXISTS (SELECT 1 FROM setup_steps t
                            WHERE t.version_id = v.id AND t.platform = ANY ($5::integer[]))
                    )
                ))
                AND ($6::text IS NULL OR EXISTS (
                    SELECT 1 FROM game_companies c
                    WHERE c.game_id = g.id AND c.company_id = $6::text::uuid
                        AND c.role = ANY ($7::text[])
                ))
                AND ($8::text IS NULL OR strpos(lower(g.name), lower($8)) > 0)
                AND (NOT $9::boolean OR g.featured)
                AND (NOT $10::boolean OR g.description = '')
                AND (NOT $11::boolean OR NOT EXISTS (
                    SELECT 1 FROM game_images i WHERE i.game_id = g.id AND i.role = 'carousel'
                ))
                AND (NOT $12::boolean OR NOT EXISTS (
                    SELECT 1 FROM versions v
                    WHERE v.game_id = g.id AND ($1::boolean OR v.archived_at IS NULL)
                ))
                AND ($17::text IS NULL OR g.library_source_id = $17::text::uuid)
                AND ($18::text IS NULL OR EXISTS (
                    SELECT 1 FROM collection_entries e
                        JOIN collections c ON c.id = e.collection_id
                    WHERE e.game_id = g.id AND c.user_id = $18::text::uuid
                        AND CASE WHEN $19::text IS NULL THEN c.kind = 'library'
                            ELSE c.id = $19::text::uuid AND c.kind IS NULL END
                ))
        )
        SELECT count(*) AS "total!", ARRAY (
            SELECT id::text FROM matching
            ORDER BY
                CASE WHEN $13::text = 'released' AND NOT $14::boolean THEN released_at END,
                CASE WHEN $13::text = 'released' AND $14::boolean THEN released_at END DESC NULLS LAST,
                CASE WHEN $13::text = 'added' AND NOT $14::boolean THEN created_at END,
                CASE WHEN $13::text = 'added' AND $14::boolean THEN created_at END DESC NULLS LAST,
                CASE WHEN $13::text = 'name' AND NOT $14::boolean THEN name END,
                CASE WHEN $13::text = 'name' AND $14::boolean THEN name END DESC NULLS LAST,
                id
            LIMIT $15::bigint OFFSET $16::bigint
        ) AS "ids!"
        FROM matching"#,
        scope,
        filter.kind.map(GameKind::as_str),
        tags.as_deref(),
        filter.platforms.as_deref(),
        company.map(|company| company.company.to_string()),
        roles.as_slice(),
        filter.name_contains.as_deref(),
        filter.only_featured,
        filter.without_description,
        filter.without_carousel,
        filter.without_versions,
        sort,
        direction == SortDirection::Descending,
        i64::from(window.take()),
        i64::from(window.skip()),
        filter.library_source.map(|source| source.to_string()),
        filter.own_list.map(|own| own.owner.to_string()),
        filter.own_list.and_then(|own| match own.list {
            OwnList::Library => None,
            OwnList::Collection(id) => Some(id.to_string()),
        }),
    )
    .fetch_one(connection)
    .await
    .map_err(failure)?;
    Ok(Matches {
        ids: matches.ids,
        total: stored(u64::try_from(matches.total).ok())?,
    })
}

/// Reads one part of a game list. The connection must be in a transaction
/// whose queries share one snapshot. `between` runs after the matches are
/// known and before their records are read.
pub(super) async fn list(
    connection: &mut PgConnection,
    scope: GameScope,
    filter: &GameFilter,
    sort: GameSort,
    direction: SortDirection,
    window: ListWindow,
    between: impl Future<Output = ()>,
) -> Result<GameList, StoreError> {
    let matches = find(connection, scope, filter, sort, direction, window).await?;
    between.await;
    let games = select_games!(
        "g.id = ANY ($1::text[]::uuid[]) ORDER BY array_position($1::text[], g.id::text)",
        matches.ids.as_slice(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(GameRow::into_game)
    .collect::<Result<_, _>>()?;
    Ok(GameList {
        games,
        total: matches.total,
    })
}

/// Like [`list`], with only what a list shows: descriptions can be long.
pub(super) async fn cards(
    connection: &mut PgConnection,
    scope: GameScope,
    filter: &GameFilter,
    sort: GameSort,
    direction: SortDirection,
    window: ListWindow,
) -> Result<Cards, StoreError> {
    let matches = find(connection, scope, filter, sort, direction, window).await?;
    let games = sqlx::query!(
        r#"SELECT id::text AS "id!", name,
            (extract(epoch FROM created_at) * 1000000)::bigint AS "added_at!",
            cover_object_id::text AS "cover?"
        FROM games WHERE id = ANY ($1::text[]::uuid[])
        ORDER BY array_position($1::text[], id::text)"#,
        matches.ids.as_slice(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(|row| {
        Ok(Card {
            id: stored(GameId::parse(&row.id))?,
            name: row.name,
            added_at: row.added_at,
            cover: optional_object(row.cover)?,
        })
    })
    .collect::<Result<_, StoreError>>()?;
    Ok(Cards {
        games,
        total: matches.total,
    })
}

/// The carousel and library images.
async fn read_image_lists(
    connection: &mut PgConnection,
    id: GameId,
) -> Result<(Vec<ObjectId>, Vec<ObjectId>), StoreError> {
    let rows = sqlx::query!(
        r#"SELECT role, object_id::text AS "object_id!" FROM game_images
        WHERE game_id = $1::text::uuid ORDER BY role, position"#,
        id.to_string(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?;
    let (mut carousel, mut library) = (Vec::new(), Vec::new());
    for row in rows {
        let object = stored(ObjectId::parse(&row.object_id))?;
        match stored(GameImageRole::from_stored(&row.role))? {
            GameImageRole::Carousel => carousel.push(object),
            GameImageRole::Library => library.push(object),
        }
    }
    Ok((carousel, library))
}

/// Developers and publishers.
async fn read_companies(
    connection: &mut PgConnection,
    id: GameId,
) -> Result<(Vec<CompanySummary>, Vec<CompanySummary>), StoreError> {
    let rows = sqlx::query!(
        r#"SELECT gc.role, c.id::text AS "id!", c.name, c.short_description,
            c.logo_object_id::text AS "logo?"
        FROM game_companies gc JOIN companies c ON c.id = gc.company_id
        WHERE gc.game_id = $1::text::uuid ORDER BY c.name, c.id"#,
        id.to_string(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?;
    let (mut developers, mut publishers) = (Vec::new(), Vec::new());
    for row in rows {
        let company = CompanySummary {
            id: stored(CompanyId::parse(&row.id))?,
            name: row.name,
            short_description: row.short_description,
            logo: optional_object(row.logo)?,
        };
        match stored(GameCompanyRole::from_stored(&row.role))? {
            GameCompanyRole::Developer => developers.push(company),
            GameCompanyRole::Publisher => publishers.push(company),
        }
    }
    Ok((developers, publishers))
}

async fn read_tags(connection: &mut PgConnection, id: GameId) -> Result<Vec<Tag>, StoreError> {
    sqlx::query!(
        r#"SELECT t.id::text AS "id!", t.name
        FROM game_tag_links l JOIN game_tags t ON t.id = l.tag_id
        WHERE l.game_id = $1::text::uuid ORDER BY t.name, t.id"#,
        id.to_string(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(|row| {
        Ok(Tag {
            id: stored(TagId::parse(&row.id))?,
            name: row.name,
        })
    })
    .collect()
}

async fn read_age_ratings(
    connection: &mut PgConnection,
    id: GameId,
) -> Result<Vec<AgeRating>, StoreError> {
    sqlx::query!(
        r#"SELECT id::text AS "id!", organization, rating, rating_cover_url
        FROM game_age_ratings WHERE game_id = $1::text::uuid ORDER BY organization, id"#,
        id.to_string(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(|row| {
        Ok(AgeRating {
            id: stored(AgeRatingId::parse(&row.id))?,
            organization: stored(AgeRatingOrganization::from_stored(&row.organization))?,
            rating: row.rating,
            cover_url: row.rating_cover_url,
        })
    })
    .collect()
}

async fn read_reviews(
    connection: &mut PgConnection,
    id: GameId,
) -> Result<ReviewSummary, StoreError> {
    let row = sqlx::query!(
        r#"SELECT avg(review_rating) AS "average?", sum(review_count)::text AS "count?"
        FROM game_ratings WHERE game_id = $1::text::uuid"#,
        id.to_string(),
    )
    .fetch_one(connection)
    .await
    .map_err(failure)?;
    Ok(ReviewSummary {
        average: row.average,
        count: row.count.as_deref().map(stored_u64).transpose()?,
    })
}

async fn read_platforms(
    connection: &mut PgConnection,
    id: GameId,
    archived: Archived,
) -> Result<Vec<i32>, StoreError> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT target.platform AS "platform!"
        FROM versions v CROSS JOIN LATERAL (
            SELECT platform FROM launch_options WHERE version_id = v.id
            UNION ALL
            SELECT platform FROM setup_steps WHERE version_id = v.id
        ) AS target
        WHERE v.game_id = $1::text::uuid AND ($2::boolean OR v.archived_at IS NULL)
        ORDER BY 1"#,
        id.to_string(),
        archived == Archived::Included,
    )
    .fetch_all(connection)
    .await
    .map_err(failure)
}

pub(super) async fn insert(
    connection: &mut PgConnection,
    origin: Origin,
    game: &NewGame,
) -> Result<GameId, StoreError> {
    let fields = &game.fields;
    let metadata = fields.metadata.as_ref();
    let id = sqlx::query_scalar!(
        r#"INSERT INTO games (
            id, library_source_id, relative_path, kind, name, short_description, description,
            released_at, metadata_source, metadata_id, featured, created_at, updated_at
        )
        VALUES (
            coalesce($1::text::uuid, gen_random_uuid()), $2::text::uuid, $3, $4, $5, $6, $7,
            timestamptz 'epoch' + $8::bigint * interval '1 microsecond', $9, $10, $11,
            coalesce(timestamptz 'epoch' + $12::bigint * interval '1 microsecond', now()),
            coalesce(timestamptz 'epoch' + $13::bigint * interval '1 microsecond', now())
        )
        RETURNING id::text AS "id!""#,
        origin.id,
        game.library_source_id.to_string(),
        game.relative_path,
        fields.kind.as_str(),
        fields.name,
        fields.short_description,
        fields.description,
        fields.released_at,
        metadata.map(|metadata| metadata.source.as_str()),
        metadata.map(|metadata| metadata.id.as_str()),
        fields.featured,
        origin.created_at,
        origin.updated_at,
    )
    .fetch_one(connection)
    .await
    .map_err(failure)?;
    stored(GameId::parse(&id))
}

/// Restores the archived game with this source and path, if there is one.
pub(super) async fn restore_at(
    connection: &mut PgConnection,
    source: LibrarySourceId,
    relative_path: &str,
) -> Result<Option<GameId>, StoreError> {
    let id = sqlx::query_scalar!(
        r#"UPDATE games SET archived_at = NULL, entry_version = entry_version + 1, updated_at = clock_timestamp()
        WHERE library_source_id = $1::text::uuid AND relative_path = $2 AND archived_at IS NOT NULL
        RETURNING id::text AS "id!""#,
        source.to_string(),
        relative_path,
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    id.map(|id| stored(GameId::parse(&id))).transpose()
}

/// Locks the row against other changes. `false` when there is no such game.
async fn lock(connection: &mut PgConnection, id: &str) -> Result<bool, StoreError> {
    let found = sqlx::query_scalar!(
        r#"SELECT true AS "found!" FROM games WHERE id = $1::text::uuid FOR NO KEY UPDATE"#,
        id,
    )
    .fetch_optional(connection)
    .await
    .map_err(failure)?;
    Ok(found.is_some())
}

pub(super) async fn update(
    connection: &mut PgConnection,
    id: GameId,
    fields: &GameFields,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    let metadata = fields.metadata.as_ref();
    let updated = sqlx::query!(
        "UPDATE games g SET
            kind = new.kind, name = new.name, short_description = new.short_description,
            description = new.description, released_at = new.released_at,
            metadata_source = new.metadata_source, metadata_id = new.metadata_id,
            featured = new.featured, entry_version = g.entry_version + 1, updated_at = clock_timestamp()
        FROM (
            SELECT $2::text, $3::text, $4::text, $5::text,
                timestamptz 'epoch' + $6::bigint * interval '1 microsecond',
                $7::text, $8::text, $9::boolean
        ) AS new (
            kind, name, short_description, description, released_at, metadata_source, metadata_id,
            featured
        )
        WHERE g.id = $1::text::uuid AND (
            new.kind, new.name, new.short_description, new.description, new.released_at,
            new.metadata_source, new.metadata_id, new.featured
        ) IS DISTINCT FROM (
            g.kind, g.name, g.short_description, g.description, g.released_at,
            g.metadata_source, g.metadata_id, g.featured
        )",
        id,
        fields.kind.as_str(),
        fields.name,
        fields.short_description,
        fields.description,
        fields.released_at,
        metadata.map(|metadata| metadata.source.as_str()),
        metadata.map(|metadata| metadata.id.as_str()),
        fields.featured,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(change(updated.rows_affected()))
}

/// Changes only what the patch names. Everything else stays, also the icon and
/// the library images of a game that was imported.
pub(super) async fn patch(
    connection: &mut PgConnection,
    game: GameId,
    patch: &GamePatch,
) -> Result<Change, StoreError> {
    let id = game.to_string();
    let found = sqlx::query_scalar!(
        r#"SELECT true AS "found!" FROM games g JOIN library_sources s ON s.id = g.library_source_id
        WHERE g.id = $1::text::uuid AND g.archived_at IS NULL AND s.archived_at IS NULL
        FOR NO KEY UPDATE OF g"#,
        id,
    )
    .fetch_optional(&mut *connection)
    .await
    .map_err(failure)?;
    if found.is_none() {
        return Ok(Change::NotFound);
    }
    let new = GameImages {
        cover: patch.cover.flatten(),
        banner: patch.banner.flatten(),
        carousel: patch.carousel.clone().unwrap_or_default(),
        ..GameImages::default()
    };
    require_game_images(connection, &new).await?;

    let carousel = match &patch.carousel {
        Some(carousel) => {
            let (before, _) = read_image_lists(connection, game).await?;
            (before != *carousel).then_some(carousel)
        }
        None => None,
    };
    let updated = sqlx::query!(
        "UPDATE games g SET
            name = new.name, short_description = new.short_description,
            description = new.description, released_at = new.released_at, featured = new.featured,
            cover_object_id = new.cover_object_id, banner_object_id = new.banner_object_id,
            entry_version = g.entry_version + 1, updated_at = clock_timestamp()
        FROM (
            SELECT coalesce($2::text, name), coalesce($3::text, short_description),
                coalesce($4::text, description),
                CASE WHEN $5::boolean THEN timestamptz 'epoch' + $6::bigint * interval '1 microsecond'
                    ELSE released_at END,
                coalesce($7::boolean, featured),
                CASE WHEN $8::boolean THEN $9::text::uuid ELSE cover_object_id END,
                CASE WHEN $10::boolean THEN $11::text::uuid ELSE banner_object_id END
            FROM games WHERE id = $1::text::uuid
        ) AS new (
            name, short_description, description, released_at, featured, cover_object_id,
            banner_object_id
        )
        WHERE g.id = $1::text::uuid AND ($12::boolean OR (
            new.name, new.short_description, new.description, new.released_at, new.featured,
            new.cover_object_id, new.banner_object_id
        ) IS DISTINCT FROM (
            g.name, g.short_description, g.description, g.released_at, g.featured,
            g.cover_object_id, g.banner_object_id
        ))",
        id,
        patch.name.as_deref(),
        patch.short_description.as_deref(),
        patch.description.as_deref(),
        patch.released_at.is_some(),
        patch.released_at.flatten(),
        patch.featured,
        patch.cover.is_some(),
        new.cover.map(|object| object.to_string()),
        patch.banner.is_some(),
        new.banner.map(|object| object.to_string()),
        carousel.is_some(),
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    if let Some(carousel) = carousel {
        sqlx::query!(
            "DELETE FROM game_images WHERE game_id = $1::text::uuid AND role = 'carousel'",
            id,
        )
        .execute(&mut *connection)
        .await
        .map_err(failure)?;
        insert_images(connection, &id, GameImageRole::Carousel, carousel).await?;
    }
    Ok(change(updated.rows_affected()))
}

async fn insert_images(
    connection: &mut PgConnection,
    game: &str,
    role: GameImageRole,
    objects: &[ObjectId],
) -> Result<(), StoreError> {
    let objects: Vec<String> = objects.iter().map(ToString::to_string).collect();
    sqlx::query!(
        "INSERT INTO game_images (game_id, object_id, role, position)
        SELECT $1::text::uuid, image.object_id::uuid, $2, (image.ordinal - 1)::integer
        FROM unnest($3::text[]) WITH ORDINALITY AS image (object_id, ordinal)",
        game,
        role.as_str(),
        objects.as_slice(),
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(())
}

pub(super) async fn set_archived(
    connection: &mut PgConnection,
    id: GameId,
    archived: bool,
) -> Result<Change, StoreError> {
    let id = id.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    let updated = sqlx::query!(
        "UPDATE games SET
            archived_at = CASE WHEN $2::boolean THEN clock_timestamp() END,
            entry_version = entry_version + 1, updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND (archived_at IS NOT NULL) <> $2::boolean",
        id,
        archived,
    )
    .execute(connection)
    .await
    .map_err(failure)?;
    Ok(change(updated.rows_affected()))
}

pub(super) async fn set_images(
    connection: &mut PgConnection,
    game: GameId,
    images: &GameImages,
) -> Result<Change, StoreError> {
    let id = game.to_string();
    if !lock(connection, &id).await? {
        return Ok(Change::NotFound);
    }
    require_game_images(connection, images).await?;

    let (carousel, library) = read_image_lists(connection, game).await?;
    let lists_changed = carousel != images.carousel || library != images.library;
    let updated = sqlx::query!(
        "UPDATE games SET
            icon_object_id = $2::text::uuid, banner_object_id = $3::text::uuid,
            cover_object_id = $4::text::uuid, entry_version = entry_version + 1, updated_at = clock_timestamp()
        WHERE id = $1::text::uuid AND ($5::boolean OR
            (icon_object_id, banner_object_id, cover_object_id)
                IS DISTINCT FROM ($2::text::uuid, $3::text::uuid, $4::text::uuid))",
        id,
        images.icon.map(|object| object.to_string()),
        images.banner.map(|object| object.to_string()),
        images.cover.map(|object| object.to_string()),
        lists_changed,
    )
    .execute(&mut *connection)
    .await
    .map_err(failure)?;
    if lists_changed {
        sqlx::query!("DELETE FROM game_images WHERE game_id = $1::text::uuid", id)
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
        for (role, objects) in [
            (GameImageRole::Carousel, &images.carousel),
            (GameImageRole::Library, &images.library),
        ] {
            insert_images(connection, &id, role, objects).await?;
        }
    }
    Ok(change(updated.rows_affected()))
}

/// Checks that every image exists and was published as a game image, and keeps
/// the objects from being deleted until the transaction ends. They are locked
/// in ascending order, like everywhere else.
async fn require_game_images(
    connection: &mut PgConnection,
    images: &GameImages,
) -> Result<(), StoreError> {
    let objects: BTreeSet<ObjectId> = [images.icon, images.banner, images.cover]
        .into_iter()
        .flatten()
        .chain(images.carousel.iter().copied())
        .chain(images.library.iter().copied())
        .collect();
    let ids: Vec<String> = objects.iter().map(ToString::to_string).collect();
    let purposes = sqlx::query_scalar!(
        "SELECT purpose FROM stored_objects WHERE id = ANY ($1::text[]::uuid[])
        ORDER BY id FOR KEY SHARE",
        ids.as_slice(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?;
    if purposes.len() != objects.len() {
        return Err(StoreError::MissingReference);
    }
    if purposes
        .iter()
        .any(|purpose| ObjectPurpose::from_stored(purpose) != Some(ObjectPurpose::GameImage))
    {
        return Err(StoreError::InvalidValue);
    }
    Ok(())
}
