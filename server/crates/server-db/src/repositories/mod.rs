// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The library records: the adapters behind the ports of the domain.
//!
//! Every query is checked against the schema when the crate is built. Rows are
//! turned into domain records here and never leave this crate. Ids and 64-bit
//! unsigned numbers cross the driver as text; times are microseconds since the
//! Unix epoch, converted by the database.
//!
//! An update first locks its row and then takes the current time instead of
//! the start of the transaction, so waiting for another writer does not leave
//! an earlier time than that writer recorded.

mod accounts;
mod catalog;
mod collections;
mod games;
mod instance;
mod invitations;
mod jobs;
mod news;
pub(crate) mod objects;
mod purge;
mod sources;
mod users;
mod versions;

use std::collections::HashSet;

use server_domain::credential::BoxFuture;
use server_domain::ports::accounts::SessionKey;
use server_domain::ports::library::{
    AddedGame, ArchivableRecord, Archived, Change, GameDetails, GameFields, GameFilter, GameImages,
    GameList, GamePatch, GameScope, GameSort, LibraryReader, LibrarySource, LibrarySourceFields,
    LibraryTransaction, LibraryWriter, ListWindow, NewGame, NewVersion, ObjectMetadata,
    SortDirection, Version, VersionDetails,
};
use server_domain::ports::objects::{CleanupLimit, Removal, StagedObject};
use server_domain::ports::purge::{
    PurgeOutcome, PurgePreview, PurgeStore, PurgeTarget, PurgeToken,
};
use server_domain::ports::{StoreError, UnixMicros};
use server_domain::record_id::{GameId, LibrarySourceId, ObjectId, UserId, VersionId};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::pool::Database;
use crate::write_access::WritePermit;

/// Classifies a failed statement without passing on the driver's message.
fn failure(error: sqlx::Error) -> StoreError {
    match &error {
        sqlx::Error::PoolTimedOut
        | sqlx::Error::Io(_)
        | sqlx::Error::PoolClosed
        | sqlx::Error::WorkerCrashed => StoreError::Unavailable,
        sqlx::Error::Database(database) => database
            .code()
            .map_or(StoreError::Failed, |code| sqlstate_failure(&code)),
        _ => StoreError::Failed,
    }
}

fn sqlstate_failure(code: &str) -> StoreError {
    match code {
        // unique_violation
        "23505" => StoreError::Duplicate,
        // foreign_key_violation
        "23503" => StoreError::MissingReference,
        // not_null_violation, check_violation
        "23502" | "23514" => StoreError::InvalidValue,
        // serialization_failure, deadlock_detected
        "40001" | "40P01" => StoreError::Conflict,
        // query_canceled, which is how the statement timeout reports itself, and
        // statement_completion_unknown
        "57014" | "40003" => StoreError::Unavailable,
        // data exceptions, such as a character that text cannot hold
        _ if code.starts_with("22") => StoreError::InvalidValue,
        // lost connections, exhausted resources, a server that shuts down
        _ if code.starts_with("08") || code.starts_with("53") || code.starts_with("57P") => {
            StoreError::Unavailable
        }
        _ => StoreError::Failed,
    }
}

/// A commit that the server refused has been rolled back. Without a clear
/// refusal nobody can tell.
fn commit_failure(error: sqlx::Error) -> StoreError {
    if !matches!(error, sqlx::Error::Database(_)) {
        return StoreError::OutcomeUnknown;
    }
    match failure(error) {
        StoreError::Unavailable => StoreError::OutcomeUnknown,
        refused => refused,
    }
}

/// Reads an id that the database returned as text.
fn stored<T>(value: Option<T>) -> Result<T, StoreError> {
    value.ok_or(StoreError::Failed)
}

fn stored_u64(text: &str) -> Result<u64, StoreError> {
    stored(text.parse().ok())
}

fn stored_digest(bytes: &[u8]) -> Result<[u8; 32], StoreError> {
    stored(bytes.try_into().ok())
}

/// The effect of an update on a record that exists.
fn change(rows_affected: u64) -> Change {
    if rows_affected == 0 {
        Change::Unchanged
    } else {
        Change::Changed
    }
}

/// The id and times of a new record. Without values the database assigns them.
#[derive(Default)]
struct Origin {
    id: Option<String>,
    created_at: Option<UnixMicros>,
    updated_at: Option<UnixMicros>,
}

impl Database {
    /// The tables a permanent deletion touches, in order.
    #[doc(hidden)]
    pub fn purge_tables(target: PurgeTarget) -> Vec<&'static str> {
        purge::tables(target)
    }

    pub(crate) async fn new_object_id(&self) -> Result<ObjectId, StoreError> {
        objects::new_id(self.pool()).await
    }

    pub(crate) async fn trashed_objects(&self) -> Result<Vec<objects::Trashed>, StoreError> {
        objects::trashed(self.pool()).await
    }

    pub(crate) async fn forget_trashed(&self, ids: &[ObjectId]) -> Result<u64, StoreError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
        let mut transaction = self.begin_write().await?;
        let count = objects::forget(&mut transaction.transaction, &ids).await?;
        transaction.commit().await?;
        Ok(count)
    }

    pub(crate) async fn object_names(
        &self,
    ) -> Result<(HashSet<String>, HashSet<String>), StoreError> {
        objects::names(self.pool()).await
    }

    pub(crate) async fn trash_unused_objects(
        &self,
        limit: CleanupLimit,
    ) -> Result<objects::Trashing, StoreError> {
        let mut transaction = self.begin_exclusive_write().await?;
        let outcome = objects::trash_unused(&mut transaction.transaction, limit).await?;
        transaction.commit().await?;
        Ok(outcome)
    }

    /// A transaction in which every query sees the same state of the database.
    async fn snapshot(&self) -> Result<Transaction<'static, Postgres>, StoreError> {
        self.pool()
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failure)
    }

    /// Lists games and lets a test change the database halfway through. See
    /// [`LibraryReader::games`].
    #[doc(hidden)]
    pub async fn games_with_pause(
        &self,
        scope: GameScope,
        filter: &GameFilter,
        sort: GameSort,
        direction: SortDirection,
        window: ListWindow,
        between: impl Future<Output = ()> + Send,
    ) -> Result<GameList, StoreError> {
        let mut snapshot = self.snapshot().await?;
        let list = games::list(
            &mut snapshot,
            scope,
            filter,
            sort,
            direction,
            window,
            between,
        )
        .await?;
        snapshot.commit().await.map_err(failure)?;
        Ok(list)
    }

    /// Waits for shared write access and begins a transaction.
    pub async fn begin_write(&self) -> Result<WriteTransaction, StoreError> {
        let permit = self.write_access().shared().await;
        // Statements must see what was committed while they waited for a lock,
        // also when the database has another default.
        self.write_transaction(permit, "BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
    }

    /// Waits until no other write transaction runs and begins one that keeps
    /// all others out until it ends. Meant for permanent deletion.
    pub async fn begin_exclusive_write(&self) -> Result<WriteTransaction, StoreError> {
        let permit = self.write_access().exclusive().await;
        self.write_transaction(permit, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .await
    }

    async fn write_transaction(
        &self,
        permit: WritePermit,
        begin: &'static str,
    ) -> Result<WriteTransaction, StoreError> {
        Ok(WriteTransaction {
            transaction: self.pool().begin_with(begin).await.map_err(failure)?,
            usable: true,
            staged: Vec::new(),
            _permit: permit,
        })
    }

    /// Begins a transaction that adds records with their existing ids and times.
    ///
    /// This is for taking over an existing library. It is not part of the
    /// domain ports, so request handlers cannot reach it.
    pub async fn begin_import(&self) -> Result<ImportTransaction, StoreError> {
        Ok(ImportTransaction(self.begin_write().await?))
    }
}

impl LibraryReader for Database {
    fn library_source(
        &self,
        id: LibrarySourceId,
        archived: Archived,
    ) -> BoxFuture<'_, Result<Option<LibrarySource>, StoreError>> {
        Box::pin(sources::read(self.pool(), id, archived))
    }

    fn game(
        &self,
        id: GameId,
        scope: GameScope,
    ) -> BoxFuture<'_, Result<Option<GameDetails>, StoreError>> {
        Box::pin(async move {
            let mut snapshot = self.snapshot().await?;
            let game = games::read(&mut snapshot, id, scope).await?;
            snapshot.commit().await.map_err(failure)?;
            Ok(game)
        })
    }

    fn games<'a>(
        &'a self,
        scope: GameScope,
        filter: &'a GameFilter,
        sort: GameSort,
        direction: SortDirection,
        window: ListWindow,
    ) -> BoxFuture<'a, Result<GameList, StoreError>> {
        Box::pin(self.games_with_pause(scope, filter, sort, direction, window, async {}))
    }

    fn game_versions(
        &self,
        id: GameId,
        archived: Archived,
    ) -> BoxFuture<'_, Result<Option<Vec<Version>>, StoreError>> {
        let scope = GameScope {
            archived,
            restricted_for: None,
        };
        Box::pin(async move {
            let mut snapshot = self.snapshot().await?;
            let versions = if games::is_visible(&mut snapshot, id, scope).await? {
                Some(versions::read_all(&mut snapshot, id, archived).await?)
            } else {
                None
            };
            snapshot.commit().await.map_err(failure)?;
            Ok(versions)
        })
    }

    fn version(
        &self,
        id: VersionId,
        archived: Archived,
    ) -> BoxFuture<'_, Result<Option<VersionDetails>, StoreError>> {
        Box::pin(async move {
            let mut snapshot = self.snapshot().await?;
            let version = versions::read(&mut snapshot, id, archived).await?;
            snapshot.commit().await.map_err(failure)?;
            Ok(version)
        })
    }

    fn object_metadata(
        &self,
        id: ObjectId,
    ) -> BoxFuture<'_, Result<Option<ObjectMetadata>, StoreError>> {
        Box::pin(objects::read(self.pool(), id))
    }
}

impl LibraryWriter for Database {
    fn begin(&self) -> BoxFuture<'_, Result<Box<dyn LibraryTransaction>, StoreError>> {
        Box::pin(async move {
            let transaction: Box<dyn LibraryTransaction> = Box::new(self.begin_write().await?);
            Ok(transaction)
        })
    }
}

/// Runs one step. After an error, or when the caller stops waiting for the
/// step, the transaction stays unusable.
macro_rules! step {
    ($transaction:expr, |$connection:ident| $operation:expr) => {
        async move {
            let transaction = $transaction;
            let $connection = transaction.start_step()?;
            let result = $operation.await?;
            transaction.usable = true;
            Ok(result)
        }
    };
}

/// A transaction that changes library records while holding write access.
pub struct WriteTransaction {
    transaction: Transaction<'static, Postgres>,
    /// Cleared while a step runs and set again when it succeeds. PostgreSQL
    /// answers the commit of a failed transaction with success and rolls it
    /// back, so the failure has to be remembered here.
    usable: bool,
    /// The objects recorded so far. Their files go when this is dropped.
    staged: Vec<StagedObject>,
    _permit: WritePermit,
}

impl WriteTransaction {
    /// The connection for one step.
    fn start_step(&mut self) -> Result<&mut PgConnection, StoreError> {
        if !std::mem::replace(&mut self.usable, false) {
            return Err(StoreError::Failed);
        }
        Ok(&mut self.transaction)
    }

    /// Disables an account and ends its access. Its sessions and API tokens are
    /// revoked, and the raised revocation version invalidates everything else
    /// that was issued under the old one, such as device tokens. Its data stays.
    ///
    /// Access that is issued at the same time is covered if the issuer locks
    /// the account first and then checks that it is enabled.
    pub async fn disable_user(&mut self, id: UserId) -> Result<Change, StoreError> {
        step!(self, |connection| users::disable(connection, id)).await
    }

    /// Lets an account sign in again. What was revoked stays revoked.
    pub async fn enable_user(&mut self, id: UserId) -> Result<Change, StoreError> {
        step!(self, |connection| users::enable(connection, id)).await
    }

    /// Makes all changes permanent.
    ///
    /// A commit that has begun runs to its end, also when the caller stops
    /// waiting for it. Until then it keeps its write access.
    pub async fn commit(mut self) -> Result<(), StoreError> {
        if !self.usable {
            return Err(StoreError::Failed);
        }
        // From here on the files stay, unless the commit is clearly refused.
        // That is decided where the commit runs, also when nobody waits for it.
        let files: Vec<Removal> = std::mem::take(&mut self.staged)
            .into_iter()
            .filter_map(StagedObject::keep)
            .collect();
        let commit = tokio::spawn(async move {
            let Self {
                transaction,
                _permit,
                ..
            } = self;
            let result = transaction.commit().await.map_err(commit_failure);
            if !matches!(result, Ok(()) | Err(StoreError::OutcomeUnknown)) {
                files.into_iter().for_each(|remove| remove());
            }
            result
        });
        commit.await.unwrap_or(Err(StoreError::OutcomeUnknown))
    }
}

impl PurgeStore for Database {
    fn preview_purge(
        &self,
        actor: UserId,
        target: PurgeTarget,
    ) -> BoxFuture<'_, Result<PurgePreview, StoreError>> {
        Box::pin(async move {
            let permit = self.write_access().shared().await;
            let begin = "BEGIN ISOLATION LEVEL REPEATABLE READ";
            let mut transaction = self.write_transaction(permit, begin).await?;
            let preview = purge::preview(&mut transaction.transaction, actor, target).await?;
            transaction.commit().await?;
            Ok(preview)
        })
    }

    fn purge<'a>(
        &'a self,
        actor: UserId,
        session: Option<SessionKey>,
        target: PurgeTarget,
        token: &'a PurgeToken,
    ) -> BoxFuture<'a, Result<PurgeOutcome, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_exclusive_write().await?;
            if let Some(session) = session
                && !accounts::is_administrator(&mut transaction.transaction, session).await?
            {
                return Ok(PurgeOutcome::SessionEnded);
            }
            let outcome =
                purge::execute(&mut transaction.transaction, actor, target, token).await?;
            if outcome == PurgeOutcome::Purged {
                transaction.commit().await?;
            }
            Ok(outcome)
        })
    }
}

/// Restores the archived game at the same place or adds a new one. When
/// another writer does either first, the key is taken and this fails.
async fn add_game(connection: &mut PgConnection, game: &NewGame) -> Result<AddedGame, StoreError> {
    let restored =
        games::restore_at(connection, game.library_source_id, &game.relative_path).await?;
    if let Some(id) = restored {
        return Ok(AddedGame::Restored(id));
    }
    let created = games::insert(connection, Origin::default(), game).await?;
    Ok(AddedGame::Created(created))
}

async fn set_archived(
    connection: &mut PgConnection,
    record: ArchivableRecord,
    archived: bool,
) -> Result<Change, StoreError> {
    match record {
        ArchivableRecord::LibrarySource(id) => {
            sources::set_archived(connection, id, archived).await
        }
        ArchivableRecord::Game(id) => games::set_archived(connection, id, archived).await,
        ArchivableRecord::Version(id) => versions::set_archived(connection, id, archived).await,
    }
}

impl LibraryTransaction for WriteTransaction {
    fn create_library_source<'a>(
        &'a mut self,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<LibrarySourceId, StoreError>> {
        Box::pin(step!(self, |connection| sources::insert(
            connection,
            Origin::default(),
            fields
        )))
    }

    fn update_library_source<'a>(
        &'a mut self,
        id: LibrarySourceId,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<Change, StoreError>> {
        Box::pin(step!(self, |connection| sources::update(
            connection, id, fields
        )))
    }

    fn create_game<'a>(
        &'a mut self,
        game: &'a NewGame,
    ) -> BoxFuture<'a, Result<AddedGame, StoreError>> {
        Box::pin(step!(self, |connection| add_game(connection, game)))
    }

    fn update_game<'a>(
        &'a mut self,
        id: GameId,
        fields: &'a GameFields,
    ) -> BoxFuture<'a, Result<Change, StoreError>> {
        Box::pin(step!(self, |connection| games::update(
            connection, id, fields
        )))
    }

    fn patch_game<'a>(
        &'a mut self,
        id: GameId,
        patch: &'a GamePatch,
    ) -> BoxFuture<'a, Result<Change, StoreError>> {
        Box::pin(step!(self, |connection| games::patch(
            connection, id, patch
        )))
    }

    fn set_game_images<'a>(
        &'a mut self,
        id: GameId,
        images: &'a GameImages,
    ) -> BoxFuture<'a, Result<Change, StoreError>> {
        Box::pin(step!(self, |connection| games::set_images(
            connection, id, images
        )))
    }

    fn create_version<'a>(
        &'a mut self,
        version: &'a NewVersion,
    ) -> BoxFuture<'a, Result<VersionId, StoreError>> {
        Box::pin(step!(self, |connection| versions::insert(
            connection,
            Origin::default(),
            version
        )))
    }

    fn set_version_sort_key<'a>(
        &'a mut self,
        id: VersionId,
        sort_key: &'a str,
    ) -> BoxFuture<'a, Result<Change, StoreError>> {
        Box::pin(step!(self, |connection| versions::set_sort_key(
            connection, id, sort_key
        )))
    }

    fn add_object(&mut self, object: StagedObject) -> BoxFuture<'_, Result<ObjectId, StoreError>> {
        Box::pin(async move {
            let id = objects::insert(self.start_step()?, &object).await?;
            self.staged.push(object);
            self.usable = true;
            Ok(id)
        })
    }

    fn archive(&mut self, record: ArchivableRecord) -> BoxFuture<'_, Result<Change, StoreError>> {
        Box::pin(step!(self, |connection| set_archived(
            connection, record, true
        )))
    }

    fn restore(&mut self, record: ArchivableRecord) -> BoxFuture<'_, Result<Change, StoreError>> {
        Box::pin(step!(self, |connection| set_archived(
            connection, record, false
        )))
    }

    fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), StoreError>> {
        Box::pin(WriteTransaction::commit(*self))
    }
}

/// The id and times that an imported record keeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImportedIdentity<I> {
    pub id: I,
    pub created_at: UnixMicros,
    pub updated_at: UnixMicros,
}

impl<I: ToString> ImportedIdentity<I> {
    fn origin(&self) -> Origin {
        Origin {
            id: Some(self.id.to_string()),
            created_at: Some(self.created_at),
            updated_at: Some(self.updated_at),
        }
    }
}

/// Adds existing records unchanged. See [`Database::begin_import`].
pub struct ImportTransaction(WriteTransaction);

impl ImportTransaction {
    pub async fn library_source(
        &mut self,
        identity: ImportedIdentity<LibrarySourceId>,
        fields: &LibrarySourceFields,
    ) -> Result<(), StoreError> {
        step!(&mut self.0, |connection| sources::insert(
            connection,
            identity.origin(),
            fields
        ))
        .await
        .map(|_: LibrarySourceId| ())
    }

    pub async fn game(
        &mut self,
        identity: ImportedIdentity<GameId>,
        game: &NewGame,
    ) -> Result<(), StoreError> {
        step!(&mut self.0, |connection| games::insert(
            connection,
            identity.origin(),
            game
        ))
        .await
        .map(|_: GameId| ())
    }

    pub async fn version(
        &mut self,
        identity: ImportedIdentity<VersionId>,
        version: &NewVersion,
    ) -> Result<(), StoreError> {
        step!(&mut self.0, |connection| versions::insert(
            connection,
            identity.origin(),
            version
        ))
        .await
        .map(|_: VersionId| ())
    }

    /// Makes all records permanent.
    pub async fn commit(self) -> Result<(), StoreError> {
        self.0.commit().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlstates_map_to_what_a_caller_can_do() {
        for (code, expected) in [
            ("23505", StoreError::Duplicate),
            ("23503", StoreError::MissingReference),
            ("23514", StoreError::InvalidValue),
            ("22021", StoreError::InvalidValue),
            ("40001", StoreError::Conflict),
            ("40P01", StoreError::Conflict),
            ("57014", StoreError::Unavailable),
            ("40003", StoreError::Unavailable),
            ("57P01", StoreError::Unavailable),
            ("08006", StoreError::Unavailable),
            ("53300", StoreError::Unavailable),
            ("42P01", StoreError::Failed),
            ("25P02", StoreError::Failed),
        ] {
            assert_eq!(sqlstate_failure(code), expected, "{code}");
        }
    }

    #[test]
    fn a_commit_without_an_answer_has_an_unknown_outcome() {
        let lost = || sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into());
        assert_eq!(failure(lost()), StoreError::Unavailable);
        assert_eq!(commit_failure(lost()), StoreError::OutcomeUnknown);
        assert_eq!(
            commit_failure(sqlx::Error::Protocol("garbled answer".into())),
            StoreError::OutcomeUnknown
        );
    }
}
