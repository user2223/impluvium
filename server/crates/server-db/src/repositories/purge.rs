// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Permanent deletion.
//!
//! A deletion is a fixed list of steps, one per table. A step's condition
//! serves both the fingerprint of the preview and the deletion, so the two
//! cannot disagree about which rows are meant. The statements are put together
//! from literals when the crate is built and take only ids as parameters.

use server_domain::ports::purge::{
    DependentGame, PURGE_TOKEN_TTL, PurgeImpact, PurgeOutcome, PurgePreview, PurgeTarget,
    PurgeToken,
};
use server_domain::ports::{StoreError, UnixMicros};
use server_domain::record_id::{GameId, UserId};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

use super::{failure, stored, stored_digest, stored_u64, users};

/// The ids a step compares with.
#[derive(Clone, Copy)]
enum Key {
    Sources,
    Games,
    Versions,
    User,
}

struct Step {
    table: &'static str,
    key: Key,
    /// Hashes the rows of this step. The rows themselves stay in the database.
    digest: Option<&'static str>,
    statement: &'static str,
}

macro_rules! delete {
    ($key:ident, $table:literal, $condition:literal) => {
        Step {
            digest: Some(concat!(
                "SELECT sha256(coalesce(string_agg(r.hash, ''::bytea ORDER BY r.hash), ''))
                FROM (SELECT sha256(convert_to(t::text, 'UTF8')) AS hash FROM ",
                $table, " t WHERE ", $condition, ") r"
            )),
            ..delete!(unseen $key, $table, $condition)
        }
    };
    // Rows that are deleted but not part of the fingerprint.
    (unseen $key:ident, $table:literal, $condition:literal) => {
        Step {
            table: $table,
            key: Key::$key,
            digest: None,
            statement: concat!("DELETE FROM ", $table, " t WHERE ", $condition),
        }
    };
}

/// This table has one row for every file of a version, millions in a large
/// library. The version's own row stands for them in the fingerprint, and
/// they are deleted version by version to stay below the statement timeout.
const FILES: &str = "version_source_files";

/// Children before the rows they refer to, over the whole target at once:
/// games and versions of one target may refer to each other.
const LIBRARY_STEPS: &[Step] = &[
    delete!(
        Versions,
        "launch_options",
        "t.version_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        Versions,
        "setup_steps",
        "t.version_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        Versions,
        "version_dependencies",
        "t.version_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(unseen Versions, "version_source_files", "t.version_id = ANY ($1::text[]::uuid[])"),
    delete!(
        Versions,
        "version_sources",
        "t.version_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(Versions, "versions", "t.id = ANY ($1::text[]::uuid[])"),
    delete!(Games, "launch_keys", "t.game_id = ANY ($1::text[]::uuid[])"),
    delete!(Games, "game_images", "t.game_id = ANY ($1::text[]::uuid[])"),
    delete!(
        Games,
        "game_tag_links",
        "t.game_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        Games,
        "game_companies",
        "t.game_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        Games,
        "game_age_ratings",
        "t.game_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        Games,
        "game_ratings",
        "t.game_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        Games,
        "save_slot_revisions",
        "t.slot_id IN (SELECT s.id FROM save_slots s WHERE s.game_id = ANY ($1::text[]::uuid[]))"
    ),
    delete!(Games, "save_slots", "t.game_id = ANY ($1::text[]::uuid[])"),
    delete!(Games, "playtime", "t.game_id = ANY ($1::text[]::uuid[])"),
    delete!(Games, "screenshots", "t.game_id = ANY ($1::text[]::uuid[])"),
    delete!(
        Games,
        "collection_entries",
        "t.game_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(Games, "games", "t.id = ANY ($1::text[]::uuid[])"),
    delete!(
        Sources,
        "library_sources",
        "t.id = ANY ($1::text[]::uuid[])"
    ),
];

const ACCOUNT_STEPS: &[Step] = &[
    delete!(
        User,
        "save_slot_revisions",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(User, "save_slots", "t.user_id = ANY ($1::text[]::uuid[])"),
    delete!(User, "playtime", "t.user_id = ANY ($1::text[]::uuid[])"),
    delete!(User, "screenshots", "t.user_id = ANY ($1::text[]::uuid[])"),
    delete!(
        User,
        "collection_entries",
        "t.collection_id IN (SELECT c.id FROM collections c WHERE c.user_id = ANY ($1::text[]::uuid[]))"
    ),
    delete!(User, "collections", "t.user_id = ANY ($1::text[]::uuid[])"),
    delete!(
        User,
        "user_group_memberships",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "library_tombstones",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "oidc_auth_flows",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "pairing_requests",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "device_challenges",
        "t.device_id IN (SELECT d.id FROM devices d WHERE d.user_id = ANY ($1::text[]::uuid[]))"
    ),
    delete!(
        User,
        "device_access_tokens",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(User, "sessions", "t.user_id = ANY ($1::text[]::uuid[])"),
    delete!(User, "api_tokens", "t.user_id = ANY ($1::text[]::uuid[])"),
    delete!(
        User,
        "passkey_credentials",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "totp_recovery_codes",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "totp_credentials",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "password_credentials",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(
        User,
        "external_identities",
        "t.user_id = ANY ($1::text[]::uuid[])"
    ),
    delete!(User, "devices", "t.user_id = ANY ($1::text[]::uuid[])"),
    // A link for a new password.
    delete!(unseen User, "invitations", "t.user_id = ANY ($1::text[]::uuid[])"),
    // Previews this account has made of other targets.
    delete!(unseen User, "purge_confirmations", "t.actor_id = ANY ($1::text[]::uuid[])"),
    // What the account published stays. Its personal objects can no longer be
    // read by anyone and are left for the cleanup of unused objects.
    Step {
        table: "articles",
        key: Key::User,
        digest: None,
        statement: "UPDATE articles SET author_id = NULL WHERE author_id = ANY ($1::text[]::uuid[])",
    },
    Step {
        table: "stored_objects",
        key: Key::User,
        digest: None,
        statement: "UPDATE stored_objects SET owner_user_id = NULL,
                visibility = CASE WHEN purpose IN ('avatar', 'screenshot', 'save_revision')
                    THEN 'owner' ELSE visibility END
            WHERE owner_user_id = ANY ($1::text[]::uuid[])",
    },
    delete!(User, "users", "t.id = ANY ($1::text[]::uuid[])"),
];

fn steps(target: PurgeTarget) -> &'static [Step] {
    match target {
        PurgeTarget::LibrarySource(_) | PurgeTarget::Game(_) | PurgeTarget::Version(_) => {
            LIBRARY_STEPS
        }
        PurgeTarget::User(_) => ACCOUNT_STEPS,
    }
}

/// The tables a deletion touches, in order. A test compares them with the
/// foreign keys of the schema.
pub(super) fn tables(target: PurgeTarget) -> Vec<&'static str> {
    steps(target).iter().map(|step| step.table).collect()
}

/// The stored kind and the id of a target.
fn name(target: PurgeTarget) -> (&'static str, String) {
    match target {
        PurgeTarget::LibrarySource(id) => ("library_source", id.to_string()),
        PurgeTarget::Game(id) => ("game", id.to_string()),
        PurgeTarget::Version(id) => ("version", id.to_string()),
        PurgeTarget::User(id) => ("user", id.to_string()),
    }
}

/// The ids of everything a target covers.
#[derive(Default)]
struct Scope {
    sources: Vec<String>,
    games: Vec<String>,
    versions: Vec<String>,
    user: Vec<String>,
}

impl Scope {
    fn ids(&self, key: Key) -> &[String] {
        match key {
            Key::Sources => &self.sources,
            Key::Games => &self.games,
            Key::Versions => &self.versions,
            Key::User => &self.user,
        }
    }
}

enum Found {
    Missing,
    NotArchived,
    Scope(Scope),
}

async fn find(connection: &mut PgConnection, target: PurgeTarget) -> Result<Found, StoreError> {
    let (_, id) = name(target);
    let archived = match target {
        PurgeTarget::LibrarySource(_) => {
            sqlx::query_scalar!(
                r#"SELECT archived_at IS NOT NULL AS "archived!" FROM library_sources
                WHERE id = $1::text::uuid"#,
                id
            )
            .fetch_optional(&mut *connection)
            .await
        }
        PurgeTarget::Game(_) => {
            sqlx::query_scalar!(
                r#"SELECT archived_at IS NOT NULL AS "archived!" FROM games
                WHERE id = $1::text::uuid"#,
                id
            )
            .fetch_optional(&mut *connection)
            .await
        }
        PurgeTarget::Version(_) => {
            sqlx::query_scalar!(
                r#"SELECT archived_at IS NOT NULL AS "archived!" FROM versions
                WHERE id = $1::text::uuid"#,
                id
            )
            .fetch_optional(&mut *connection)
            .await
        }
        PurgeTarget::User(_) => {
            sqlx::query_scalar!(
                r#"SELECT disabled_at IS NOT NULL AS "disabled!" FROM users
                WHERE id = $1::text::uuid"#,
                id
            )
            .fetch_optional(&mut *connection)
            .await
        }
    }
    .map_err(failure)?;
    match archived {
        None => return Ok(Found::Missing),
        Some(false) => return Ok(Found::NotArchived),
        Some(true) => {}
    }

    let mut scope = Scope::default();
    match target {
        PurgeTarget::LibrarySource(_) => {
            scope.games = sqlx::query_scalar!(
                r#"SELECT id::text AS "id!" FROM games WHERE library_source_id = $1::text::uuid"#,
                id
            )
            .fetch_all(&mut *connection)
            .await
            .map_err(failure)?;
            scope.sources = vec![id];
        }
        PurgeTarget::Game(_) => scope.games = vec![id],
        PurgeTarget::Version(_) => scope.versions = vec![id],
        PurgeTarget::User(_) => scope.user = vec![id],
    }
    if !scope.games.is_empty() {
        scope.versions = sqlx::query_scalar!(
            r#"SELECT id::text AS "id!" FROM versions WHERE game_id = ANY ($1::text[]::uuid[])"#,
            scope.games.as_slice()
        )
        .fetch_all(connection)
        .await
        .map_err(failure)?;
    }
    Ok(Found::Scope(scope))
}

/// Games outside the scope that need something inside it.
async fn dependents(
    connection: &mut PgConnection,
    scope: &Scope,
) -> Result<Vec<DependentGame>, StoreError> {
    sqlx::query!(
        r#"SELECT g.id::text AS "id!", g.name FROM games g
        WHERE EXISTS (
            SELECT 1 FROM versions v
            WHERE v.game_id = g.id AND v.id <> ALL ($1::text[]::uuid[]) AND (
                EXISTS (SELECT 1 FROM version_dependencies d
                    WHERE d.version_id = v.id AND d.required_version_id = ANY ($1::text[]::uuid[]))
                OR EXISTS (SELECT 1 FROM launch_options o
                    WHERE o.version_id = v.id AND o.emulator_target_version_id = ANY ($1::text[]::uuid[]))
                OR EXISTS (SELECT 1 FROM version_sources s
                    WHERE s.version_id = v.id AND s.library_source_id = ANY ($2::text[]::uuid[]))
            )
        )
        ORDER BY g.name, g.id"#,
        scope.versions.as_slice(),
        scope.sources.as_slice(),
    )
    .fetch_all(connection)
    .await
    .map_err(failure)?
    .into_iter()
    .map(|row| {
        Ok(DependentGame {
            id: stored(GameId::parse(&row.id))?,
            name: row.name,
        })
    })
    .collect()
}

async fn impact(connection: &mut PgConnection, scope: &Scope) -> Result<PurgeImpact, StoreError> {
    let row = sqlx::query!(
        r#"WITH slots AS (
            SELECT id, user_id, last_used_device_id FROM save_slots
            WHERE game_id = ANY ($1::text[]::uuid[]) OR user_id = ANY ($2::text[]::uuid[])
        ), played AS (
            SELECT user_id, seconds FROM playtime
            WHERE game_id = ANY ($1::text[]::uuid[]) OR user_id = ANY ($2::text[]::uuid[])
        ), pictures AS (
            SELECT user_id FROM screenshots
            WHERE game_id = ANY ($1::text[]::uuid[]) OR user_id = ANY ($2::text[]::uuid[])
        ), lists AS (
            SELECT c.user_id FROM collections c
            WHERE c.user_id = ANY ($2::text[]::uuid[]) OR EXISTS (
                SELECT 1 FROM collection_entries e
                WHERE e.collection_id = c.id AND e.game_id = ANY ($1::text[]::uuid[])
            )
        )
        SELECT
            (SELECT count(*) FROM (
                SELECT id FROM users WHERE id = ANY ($2::text[]::uuid[])
                UNION SELECT user_id FROM slots UNION SELECT user_id FROM played
                UNION SELECT user_id FROM pictures UNION SELECT user_id FROM lists
            ) affected) AS "users!",
            (SELECT count(*) FROM slots) AS "save_slots!",
            (SELECT count(*) FROM save_slot_revisions r JOIN slots s ON s.id = r.slot_id) AS "save_revisions!",
            (SELECT trunc(coalesce(sum(seconds), 0))::text FROM played) AS "playtime_seconds!",
            (SELECT count(*) FROM pictures) AS "screenshots!",
            (SELECT count(*) FROM lists) AS "collections!",
            (SELECT count(*) FROM devices d WHERE d.user_id = ANY ($2::text[]::uuid[])
                OR d.id IN (SELECT last_used_device_id FROM slots)) AS "devices!""#,
        scope.games.as_slice(),
        scope.user.as_slice(),
    )
    .fetch_one(connection)
    .await
    .map_err(failure)?;
    let count = |number: i64| stored(u64::try_from(number).ok());
    let length = |ids: &[String]| stored(u64::try_from(ids.len()).ok());
    Ok(PurgeImpact {
        games: length(&scope.games)?,
        versions: length(&scope.versions)?,
        users: count(row.users)?,
        save_slots: count(row.save_slots)?,
        save_revisions: count(row.save_revisions)?,
        // The sum of many accounts may exceed what a single one can store.
        playtime_seconds: stored_u64(&row.playtime_seconds).unwrap_or(u64::MAX),
        screenshots: count(row.screenshots)?,
        collections: count(row.collections)?,
        devices: count(row.devices)?,
    })
}

/// Hashes every row the deletion removes. Any change to one of them, and any
/// row that joins or leaves, gives another value.
async fn fingerprint(
    connection: &mut PgConnection,
    target: PurgeTarget,
    scope: &Scope,
) -> Result<[u8; 32], StoreError> {
    let mut hash = Sha256::new();
    for step in steps(target) {
        let Some(digest) = step.digest else { continue };
        let rows = sqlx::query_scalar::<_, Vec<u8>>(digest)
            .bind(scope.ids(step.key))
            .fetch_one(&mut *connection)
            .await
            .map_err(failure)?;
        hash.update(stored_digest(&rows)?);
    }
    Ok(hash.finalize().into())
}

fn token_hash(token: &PurgeToken) -> Vec<u8> {
    Sha256::digest(token.secret()).to_vec()
}

/// Describes a deletion and records the confirmation for it. The connection
/// must be in a transaction whose queries share one snapshot.
pub(super) async fn preview(
    connection: &mut PgConnection,
    actor: UserId,
    target: PurgeTarget,
) -> Result<PurgePreview, StoreError> {
    let scope = match find(connection, target).await? {
        Found::Missing => return Ok(PurgePreview::NotFound),
        Found::NotArchived => return Ok(PurgePreview::NotArchived),
        Found::Scope(scope) => scope,
    };
    let dependents = dependents(connection, &scope).await?;
    if !dependents.is_empty() {
        return Ok(PurgePreview::InUse(dependents));
    }
    let impact = impact(connection, &scope).await?;
    let fingerprint = fingerprint(connection, target, &scope).await?;

    // Two random UUIDs hold 244 bits from the server's secure random source.
    let secret = sqlx::query_scalar!(
        r#"SELECT encode(uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid()), 'hex') AS "secret!""#
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(failure)?;
    let token = PurgeToken::new(secret);
    let (kind, id) = name(target);
    let expires_at: UnixMicros = sqlx::query_scalar!(
        r#"INSERT INTO purge_confirmations (token_hash, actor_id, target_kind, target_id, fingerprint, expires_at)
        VALUES ($1, $2::text::uuid, $3, $4::text::uuid, $5, clock_timestamp() + $6::bigint * interval '1 second')
        ON CONFLICT (actor_id, target_kind, target_id) DO UPDATE SET
            token_hash = excluded.token_hash, fingerprint = excluded.fingerprint, expires_at = excluded.expires_at
        RETURNING (extract(epoch FROM expires_at) * 1000000)::bigint AS "expires_at!""#,
        token_hash(&token),
        actor.to_string(),
        kind,
        id,
        fingerprint.as_slice(),
        stored(i64::try_from(PURGE_TOKEN_TTL.as_secs()).ok())?,
    )
    .fetch_one(connection)
    .await
    .map_err(failure)?;
    Ok(PurgePreview::Ready {
        impact,
        token,
        expires_at,
    })
}

/// Deletes what the token confirms. The connection must be in a serializable
/// transaction with exclusive write access. The caller commits only after
/// [`PurgeOutcome::Purged`]; everything else is rolled back, the use of the
/// token included.
pub(super) async fn execute(
    connection: &mut PgConnection,
    actor: UserId,
    target: PurgeTarget,
    token: &PurgeToken,
) -> Result<PurgeOutcome, StoreError> {
    let (kind, id) = name(target);
    // Whoever sets a password next to the server takes the account first as well.
    if matches!(target, PurgeTarget::User(_)) {
        users::lock(connection, &id).await?;
    }
    let confirmed = sqlx::query_scalar!(
        "DELETE FROM purge_confirmations
        WHERE token_hash = $1 AND actor_id = $2::text::uuid AND target_kind = $3
            AND target_id = $4::text::uuid AND expires_at > clock_timestamp()
        RETURNING fingerprint",
        token_hash(token),
        actor.to_string(),
        kind,
        id,
    )
    .fetch_optional(&mut *connection)
    .await
    .map_err(failure)?;
    let Some(confirmed) = confirmed else {
        return Ok(PurgeOutcome::InvalidToken);
    };
    let Found::Scope(scope) = find(connection, target).await? else {
        return Ok(PurgeOutcome::Changed);
    };
    if !dependents(connection, &scope).await?.is_empty()
        || fingerprint(connection, target, &scope).await? != stored_digest(&confirmed)?
    {
        return Ok(PurgeOutcome::Changed);
    }
    for step in steps(target) {
        let ids = scope.ids(step.key);
        let batch = if step.table == FILES {
            1
        } else {
            ids.len().max(1)
        };
        for ids in ids.chunks(batch) {
            sqlx::query(step.statement)
                .bind(ids)
                .execute(&mut *connection)
                .await
                .map_err(failure)?;
        }
    }
    Ok(PurgeOutcome::Purged)
}
