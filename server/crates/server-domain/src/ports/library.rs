// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Library sources, games, versions and the metadata of stored objects.

use std::collections::BTreeMap;

use super::collections::ListFilter;
use super::objects::StagedObject;
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::data_model::{
    AgeRatingOrganization, GameCompanyRole, GameKind, VersionKind, VersionStatus,
};
use crate::object::{ObjectPurpose, ObjectVisibility};
use crate::record_id::{
    AgeRatingId, CompanyId, GameId, LibrarySourceId, ObjectId, TagId, UserId, VersionId,
};

/// Whether archived records are part of an answer. A record also counts as
/// archived while its game or library source is.
///
/// The server decides this from the caller's rights. It must never be taken
/// from a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archived {
    Hidden,
    Included,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySource {
    pub id: LibrarySourceId,
    pub name: String,
    pub root_path: String,
    pub archived_at: Option<UnixMicros>,
    pub created_at: UnixMicros,
    pub updated_at: UnixMicros,
}

/// The editable fields of a library source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySourceFields {
    pub name: String,
    pub root_path: String,
}

/// Where the descriptive data of a game came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataReference {
    pub source: String,
    pub id: String,
}

/// The editable fields of a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFields {
    pub kind: GameKind,
    pub name: String,
    pub short_description: String,
    pub description: String,
    pub released_at: Option<UnixMicros>,
    pub metadata: Option<MetadataReference>,
    pub featured: bool,
}

impl GameFields {
    /// An ordinary game of which only the name is known.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            kind: GameKind::Game,
            name: name.into(),
            short_description: String::new(),
            description: String::new(),
            released_at: None,
            metadata: None,
            featured: false,
        }
    }
}

/// What somebody changes about a game. A field that is `None` stays as it is,
/// and an inner `None` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GamePatch {
    pub name: Option<String>,
    pub short_description: Option<String>,
    pub description: Option<String>,
    pub released_at: Option<Option<UnixMicros>>,
    pub featured: Option<bool>,
    pub cover: Option<Option<ObjectId>>,
    pub banner: Option<Option<ObjectId>>,
    pub carousel: Option<Vec<ObjectId>>,
}

/// A game to be added. Its source and path identify the content on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewGame {
    pub library_source_id: LibrarySourceId,
    pub relative_path: String,
    pub fields: GameFields,
}

/// The images of a game. The lists keep their order, and an image may appear
/// more than once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameImages {
    pub icon: Option<ObjectId>,
    pub banner: Option<ObjectId>,
    pub cover: Option<ObjectId>,
    pub carousel: Vec<ObjectId>,
    pub library: Vec<ObjectId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub id: TagId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanySummary {
    pub id: CompanyId,
    pub name: String,
    pub short_description: String,
    pub logo: Option<ObjectId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgeRating {
    pub id: AgeRatingId,
    pub organization: AgeRatingOrganization,
    pub rating: String,
    pub cover_url: Option<String>,
}

/// All reviews of a game taken together. Both values are absent without a review.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ReviewSummary {
    /// The mean of the ratings, from 0 to 1.
    pub average: Option<f64>,
    pub count: Option<u64>,
}

/// A game with its own fields and images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub id: GameId,
    pub library_source_id: LibrarySourceId,
    pub relative_path: String,
    pub fields: GameFields,
    pub images: GameImages,
    /// Rises with every change to the game's fields or images, and whenever the
    /// game or its library source is archived or restored.
    pub entry_version: u64,
    /// When the game itself was archived.
    pub archived_at: Option<UnixMicros>,
    /// Whether the library source is archived, which hides the game as well.
    pub source_archived: bool,
    pub created_at: UnixMicros,
    pub updated_at: UnixMicros,
}

/// A game with its related records, all read from the same state of the database.
#[derive(Debug, Clone, PartialEq)]
pub struct GameDetails {
    pub game: Game,
    /// By name.
    pub developers: Vec<CompanySummary>,
    /// By name.
    pub publishers: Vec<CompanySummary>,
    /// By name.
    pub tags: Vec<Tag>,
    /// By organization.
    pub age_ratings: Vec<AgeRating>,
    pub reviews: ReviewSummary,
    /// The distinct platform numbers of all launch options and setup steps, ascending.
    pub platforms: Vec<i32>,
}

/// Which games a caller may see at all.
///
/// The server decides this from the caller's rights. It must never be taken
/// from a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameScope {
    pub archived: Archived,
    /// Applies the age ratings that are banned for this account. As soon as
    /// one of its groups bans a rating, games without any rating are left out
    /// as well. `None` applies no restriction.
    pub restricted_for: Option<UserId>,
}

/// Games of one company.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyFilter {
    pub company: CompanyId,
    /// The company has at least one of these roles.
    pub roles: Vec<GameCompanyRole>,
}

/// The filters of a game list. A game has to match all that are set. The
/// default matches every game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameFilter {
    pub library_source: Option<LibrarySourceId>,
    /// The library or a collection of an account.
    pub own_list: Option<ListFilter>,
    pub kind: Option<GameKind>,
    /// At least one of these tags. An empty list matches nothing.
    pub tags: Option<Vec<TagId>>,
    /// A launch option or setup step for at least one of these platform
    /// numbers. An empty list matches nothing.
    pub platforms: Option<Vec<i32>>,
    pub company: Option<CompanyFilter>,
    /// Text contained in the name, in any letter case. Every character stands
    /// for itself.
    pub name_contains: Option<String>,
    pub only_featured: bool,
    pub without_description: bool,
    pub without_carousel: bool,
    pub without_versions: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSort {
    /// Games without a release date come last in either direction.
    Released,
    Added,
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// The part of a list to return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListWindow {
    skip: u32,
    take: u32,
}

impl ListWindow {
    /// The largest number of records in one answer.
    pub const MAX_TAKE: u32 = 50;

    /// A larger `take` is cut to [`MAX_TAKE`](Self::MAX_TAKE).
    pub const fn new(skip: u32, take: u32) -> Self {
        Self {
            skip,
            take: if take > Self::MAX_TAKE {
                Self::MAX_TAKE
            } else {
                take
            },
        }
    }

    pub const fn skip(self) -> u32 {
        self.skip
    }

    pub const fn take(self) -> u32 {
        self.take
    }
}

/// One part of a game list and the size of the whole list, both from the same
/// state of the database. Games that sort alike are ordered by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameList {
    pub games: Vec<Game>,
    pub total: u64,
}

/// A version to be added. It starts without a manifest, in the pending state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewVersion {
    pub game_id: GameId,
    /// Unique within the game.
    pub name: String,
    /// Orders the versions of a game and has no other meaning.
    pub sort_key: String,
    pub kind: VersionKind,
}

/// The published manifest of a version and its totals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestBinding {
    pub object_id: ObjectId,
    /// SHA-256 of the manifest payload.
    pub manifest_id: [u8; 32],
    pub format: i32,
    pub descriptor_revision: u64,
    pub manifest_size: u64,
    pub file_count: u64,
    pub total_size: u64,
    pub chunk_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub id: VersionId,
    pub game_id: GameId,
    pub name: String,
    pub sort_key: String,
    pub kind: VersionKind,
    /// Callers decide which states they offer.
    pub status: VersionStatus,
    pub manifest: Option<ManifestBinding>,
    /// When the version itself was archived.
    pub archived_at: Option<UnixMicros>,
    /// Whether the game or its library source is archived, which hides the
    /// version as well.
    pub parent_archived: bool,
    pub created_at: UnixMicros,
    pub updated_at: UnixMicros,
}

/// What a launch option or setup step runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub executable: String,
    pub args: Vec<String>,
    /// Relative to the installation root. Empty means the root.
    pub working_dir: String,
    pub env: BTreeMap<String, String>,
}

/// The launch option of another game that starts this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmulatorReference {
    pub game_id: GameId,
    pub launch_key: String,
    /// The version whose launch option the key resolves to.
    pub version_id: VersionId,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOption {
    pub platform: i32,
    pub key: String,
    pub name: String,
    pub command: Command,
    pub hints: BTreeMap<String, String>,
    pub emulator: Option<EmulatorReference>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupStep {
    pub id: String,
    pub platform: i32,
    pub command: Command,
    pub idempotent: bool,
}

/// A version with its ordered lists, all read from the same state of the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDetails {
    pub version: Version,
    pub launch_options: Vec<LaunchOption>,
    pub setup_steps: Vec<SetupStep>,
    /// The versions that must be installed as well.
    pub dependencies: Vec<VersionId>,
}

/// What is recorded about a stored object. None of it ever changes, except
/// that the object of a deleted account loses its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMetadata {
    pub id: ObjectId,
    pub sha256: [u8; 32],
    pub size: u64,
    pub media_type: String,
    pub purpose: ObjectPurpose,
    pub visibility: ObjectVisibility,
    /// Objects of a deleted account have no owner. With
    /// [`ObjectVisibility::Owner`] nobody may read them any more.
    pub owner: Option<UserId>,
    pub created_at: UnixMicros,
}

/// Reads library records. A single record that does not exist and one that is
/// hidden from the caller both give `None`.
pub trait LibraryReader: Send + Sync {
    fn library_source(
        &self,
        id: LibrarySourceId,
        archived: Archived,
    ) -> BoxFuture<'_, Result<Option<LibrarySource>, StoreError>>;

    fn game(
        &self,
        id: GameId,
        scope: GameScope,
    ) -> BoxFuture<'_, Result<Option<GameDetails>, StoreError>>;

    fn games<'a>(
        &'a self,
        scope: GameScope,
        filter: &'a GameFilter,
        sort: GameSort,
        direction: SortDirection,
        window: ListWindow,
    ) -> BoxFuture<'a, Result<GameList, StoreError>>;

    /// The versions of a game by sort key, or `None` when the game is missing or hidden.
    /// Does not look at age ratings, and neither does [`version`](Self::version).
    fn game_versions(
        &self,
        id: GameId,
        archived: Archived,
    ) -> BoxFuture<'_, Result<Option<Vec<Version>>, StoreError>>;

    fn version(
        &self,
        id: VersionId,
        archived: Archived,
    ) -> BoxFuture<'_, Result<Option<VersionDetails>, StoreError>>;

    fn object_metadata(
        &self,
        id: ObjectId,
    ) -> BoxFuture<'_, Result<Option<ObjectMetadata>, StoreError>>;
}

/// The effect of an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    NotFound,
    /// The record already had these values. Its time of change and its
    /// version stay as they were.
    Unchanged,
    Changed,
}

/// A record that can be archived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchivableRecord {
    LibrarySource(LibrarySourceId),
    Game(GameId),
    Version(VersionId),
}

/// How a game was added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddedGame {
    Created(GameId),
    /// An archived game had the same source and path and is back.
    Restored(GameId),
}

impl AddedGame {
    pub const fn id(self) -> GameId {
        match self {
            Self::Created(id) | Self::Restored(id) => id,
        }
    }
}

/// Starts changes to library records.
pub trait LibraryWriter: Send + Sync {
    /// Waits for write access and begins a transaction. A task holds at most
    /// one at a time: a second one could wait forever for a permanent deletion
    /// that itself waits for the first.
    fn begin(&self) -> BoxFuture<'_, Result<Box<dyn LibraryTransaction>, StoreError>>;
}

/// Changes that take effect together on [`commit`](Self::commit) and are
/// discarded when the transaction is dropped.
///
/// The store assigns ids and times of new records. After any error the
/// transaction accepts no further change and cannot be committed.
pub trait LibraryTransaction: Send {
    fn create_library_source<'a>(
        &'a mut self,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<LibrarySourceId, StoreError>>;

    fn update_library_source<'a>(
        &'a mut self,
        id: LibrarySourceId,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<Change, StoreError>>;

    /// Adds a game. An archived game with the same source and path is restored
    /// instead: it keeps its id, its fields and everything that belongs to it,
    /// and the new fields are not used. A game that is not archived there
    /// makes this a [`StoreError::Duplicate`].
    fn create_game<'a>(
        &'a mut self,
        game: &'a NewGame,
    ) -> BoxFuture<'a, Result<AddedGame, StoreError>>;

    fn update_game<'a>(
        &'a mut self,
        id: GameId,
        fields: &'a GameFields,
    ) -> BoxFuture<'a, Result<Change, StoreError>>;

    /// Changes only what the patch names. A game that is archived, or whose
    /// library source is, gives [`Change::NotFound`]. Each object must have
    /// been published as a game image.
    fn patch_game<'a>(
        &'a mut self,
        id: GameId,
        patch: &'a GamePatch,
    ) -> BoxFuture<'a, Result<Change, StoreError>>;

    /// Replaces all images of a game. Each object must have been published as
    /// a game image.
    fn set_game_images<'a>(
        &'a mut self,
        id: GameId,
        images: &'a GameImages,
    ) -> BoxFuture<'a, Result<Change, StoreError>>;

    /// Adds a version. An archived version still owns its name.
    fn create_version<'a>(
        &'a mut self,
        version: &'a NewVersion,
    ) -> BoxFuture<'a, Result<VersionId, StoreError>>;

    fn set_version_sort_key<'a>(
        &'a mut self,
        id: VersionId,
        sort_key: &'a str,
    ) -> BoxFuture<'a, Result<Change, StoreError>>;

    /// Records an uploaded object. Its file stays once the transaction is
    /// committed and is removed when the transaction ends in any other way.
    fn add_object(&mut self, object: StagedObject) -> BoxFuture<'_, Result<ObjectId, StoreError>>;

    /// Archives a record, which hides it and everything below it. Nothing is
    /// deleted, neither files nor what users have stored for a game. A record
    /// that is already archived keeps its time of archiving.
    fn archive(&mut self, record: ArchivableRecord) -> BoxFuture<'_, Result<Change, StoreError>>;

    /// Takes a record out of the archive. Records below it that were archived
    /// on their own stay archived. The record itself stays hidden for as long
    /// as one above it is archived.
    fn restore(&mut self, record: ArchivableRecord) -> BoxFuture<'_, Result<Change, StoreError>>;

    fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), StoreError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_cut_to_the_largest_answer() {
        for (take, expected) in [(0, 0), (1, 1), (50, 50), (51, 50), (u32::MAX, 50)] {
            let window = ListWindow::new(u32::MAX, take);
            assert_eq!((window.skip(), window.take()), (u32::MAX, expected));
        }
    }
}
