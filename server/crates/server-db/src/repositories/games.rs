// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Games, their images and the related records shown with them.

use std::collections::BTreeSet;

use server_domain::data_model::{AgeRatingOrganization, GameCompanyRole, GameImageRole, GameKind};
use server_domain::object::ObjectPurpose;
use server_domain::ports::StoreError;
use server_domain::ports::library::{
    AgeRating, Archived, Change, CompanySummary, GameDetails, GameFields, GameImages,
    MetadataReference, NewGame, ReviewSummary, Tag,
};
use server_domain::record_id::{AgeRatingId, CompanyId, GameId, LibrarySourceId, ObjectId, TagId};
use sqlx::PgConnection;

use super::{Origin, change, failure, stored, stored_u64};

pub(super) async fn is_visible(
    connection: &mut PgConnection,
    id: GameId,
    archived: Archived,
) -> Result<bool, StoreError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
            SELECT 1 FROM games g JOIN library_sources s ON s.id = g.library_source_id
            WHERE g.id = $1::text::uuid
                AND ($2::boolean OR (g.archived_at IS NULL AND s.archived_at IS NULL))
        ) AS "visible!""#,
        id.to_string(),
        archived == Archived::Included,
    )
    .fetch_one(connection)
    .await
    .map_err(failure)
}

/// Reads a game and its related records. The connection must be in a
/// transaction whose queries share one snapshot.
pub(super) async fn read(
    connection: &mut PgConnection,
    id: GameId,
    archived: Archived,
) -> Result<Option<GameDetails>, StoreError> {
    let Some(row) = sqlx::query!(
        r#"SELECT g.library_source_id::text AS "library_source_id!", g.relative_path, g.kind, g.name,
            g.short_description, g.description,
            (extract(epoch FROM g.released_at) * 1000000)::bigint AS "released_at?",
            g.metadata_source, g.metadata_id, g.featured,
            g.icon_object_id::text AS "icon?", g.banner_object_id::text AS "banner?",
            g.cover_object_id::text AS "cover?", trunc(g.entry_version)::text AS "entry_version!",
            (extract(epoch FROM g.archived_at) * 1000000)::bigint AS "archived_at?",
            s.archived_at IS NOT NULL AS "source_archived!",
            (extract(epoch FROM g.created_at) * 1000000)::bigint AS "created_at!",
            (extract(epoch FROM g.updated_at) * 1000000)::bigint AS "updated_at!"
        FROM games g JOIN library_sources s ON s.id = g.library_source_id
        WHERE g.id = $1::text::uuid
            AND ($2::boolean OR (g.archived_at IS NULL AND s.archived_at IS NULL))"#,
        id.to_string(),
        archived == Archived::Included,
    )
    .fetch_optional(&mut *connection)
    .await
    .map_err(failure)?
    else {
        return Ok(None);
    };
    let (carousel, library) = read_image_lists(connection, id).await?;
    let (developers, publishers) = read_companies(connection, id).await?;
    Ok(Some(GameDetails {
        id,
        library_source_id: stored(LibrarySourceId::parse(&row.library_source_id))?,
        relative_path: row.relative_path,
        fields: GameFields {
            kind: stored(GameKind::from_stored(&row.kind))?,
            name: row.name,
            short_description: row.short_description,
            description: row.description,
            released_at: row.released_at,
            metadata: row
                .metadata_source
                .zip(row.metadata_id)
                .map(|(source, id)| MetadataReference { source, id }),
            featured: row.featured,
        },
        images: GameImages {
            icon: optional_object(row.icon)?,
            banner: optional_object(row.banner)?,
            cover: optional_object(row.cover)?,
            carousel,
            library,
        },
        entry_version: stored_u64(&row.entry_version)?,
        archived_at: row.archived_at,
        source_archived: row.source_archived,
        created_at: row.created_at,
        updated_at: row.updated_at,
        developers,
        publishers,
        tags: read_tags(connection, id).await?,
        age_ratings: read_age_ratings(connection, id).await?,
        reviews: read_reviews(connection, id).await?,
        platforms: read_platforms(connection, id, archived).await?,
    }))
}

fn optional_object(id: Option<String>) -> Result<Option<ObjectId>, StoreError> {
    id.map(|id| stored(ObjectId::parse(&id))).transpose()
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
            let objects: Vec<String> = objects.iter().map(ToString::to_string).collect();
            sqlx::query!(
                "INSERT INTO game_images (game_id, object_id, role, position)
                SELECT $1::text::uuid, image.object_id::uuid, $2, (image.ordinal - 1)::integer
                FROM unnest($3::text[]) WITH ORDINALITY AS image (object_id, ordinal)",
                id,
                role.as_str(),
                objects.as_slice(),
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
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
