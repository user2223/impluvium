// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The sources of the library and what is in them.
//!
//! The disk always comes first and the database second. A slow drive therefore never holds up
//! anybody who writes.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::library::LibrarySourceFields;
use server_domain::ports::sources::{
    AddedGames, FolderOutcome, FolderProblem, FreeFolder, KnownFolder, KnownSource, LibraryPlace,
    ListedSource, SavedSource, SourceContents, SourceError, SourceState, SourceStore, Sources,
    WantedGame, has_source,
};
use server_domain::record_id::LibrarySourceId;

use crate::folders::{Library, Listing, Reader, cleaned, reads_as};
use crate::logging::Level;
use crate::news::is_line;
use crate::start::Console;

const MAX_NAME_CHARS: usize = 100;
pub(crate) const MAX_GAME_NAME_CHARS: usize = 200;

pub(crate) struct SourceService {
    pub(crate) store: Arc<dyn SourceStore>,
    pub(crate) library: Library,
    pub(crate) reader: Reader,
    pub(crate) console: Console,
}

/// The name of a game made from its folder, as somebody would write it.
fn suggestion(folder: &str) -> String {
    let name = folder.replace(|letter: char| letter == '_' || letter.is_control(), " ");
    let name: String = name.trim().chars().take(MAX_GAME_NAME_CHARS).collect();
    if name.is_empty() { folder.into() } else { name }
}

/// Compares what is in the folder with what the database knows.
fn contents(known: KnownSource, listing: &Listing) -> SourceContents {
    let mut games: BTreeMap<String, KnownFolder> = known
        .games
        .into_iter()
        .map(|game| (game.folder.clone(), game))
        .collect();
    let has_games = games.values().any(|game| !game.archived);
    let mut free = Vec::new();
    let mut found_any = false;
    for folder in &listing.folders {
        let game = games.remove(folder);
        if has_source(&known.root, folder, &known.other_roots) {
            continue;
        }
        found_any = true;
        let (name, archived) = match game {
            Some(game) if !game.archived => continue,
            Some(game) => (game.name, true),
            None => (suggestion(folder), false),
        };
        free.push(FreeFolder {
            folder: folder.clone(),
            name,
            archived,
        });
    }
    if has_games && !found_any {
        return SourceContents {
            state: SourceState::Empty,
            free: Vec::new(),
            missing: Vec::new(),
            skipped: listing.skipped,
            names: known.names,
        };
    }
    SourceContents {
        state: SourceState::Ready,
        free,
        missing: games.into_values().filter(|game| !game.archived).collect(),
        skipped: listing.skipped,
        names: known.names,
    }
}

impl SourceService {
    fn unavailable(&self, error: StoreError) -> SourceError {
        let message = format!("a library source could not be changed: {error}");
        self.console.log(Level::Warn, &message);
        SourceError::Unavailable
    }

    fn log(&self, source: &ListedSource, what: &str, by: Actor) {
        let message = format!(
            "library source {} {what}, games: {}",
            source.id, source.games
        );
        self.console.admin_event(&message, by, None);
    }

    /// The fields as they are stored. The folder is not looked at yet.
    fn checked(&self, entered: &LibrarySourceFields) -> Result<LibrarySourceFields, SourceError> {
        let name = entered.name.trim().to_owned();
        if !is_line(&name, MAX_NAME_CHARS) {
            return Err(SourceError::InvalidName);
        }
        let outside = SourceError::Folder(FolderProblem::Outside);
        let root_path = cleaned(&entered.root_path).ok_or(outside)?;
        Ok(LibrarySourceFields { name, root_path })
    }

    fn check_place(&self, folder: &str) -> Result<(), SourceError> {
        if self.library.contains(folder) {
            Ok(())
        } else {
            Err(SourceError::Folder(FolderProblem::Outside))
        }
    }

    /// The folder has to be readable, but may be empty.
    async fn check_folder(&self, folder: &str) -> Result<(), SourceError> {
        let read = self.reader.read(folder).await;
        read.map(|_| ()).map_err(SourceError::Folder)
    }

    async fn add(
        &self,
        entered: LibrarySourceFields,
        by: Actor,
    ) -> Result<ListedSource, SourceError> {
        let fields = self.checked(&entered)?;
        self.check_place(&fields.root_path)?;
        let removed = self.store.is_removed(&fields.root_path).await;
        // A source comes back with its games even while its drive is away.
        if !removed.map_err(|error| self.unavailable(error))? {
            self.check_folder(&fields.root_path).await?;
        }
        let saved = self.store.add_source(&fields).await;
        self.finish(saved, "added", by)
    }

    async fn change(
        &self,
        id: LibrarySourceId,
        entered: LibrarySourceFields,
        by: Actor,
    ) -> Result<ListedSource, SourceError> {
        let fields = self.checked(&entered)?;
        let sources = self.store.sources().await;
        let sources = sources.map_err(|error| self.unavailable(error))?;
        let current = sources.into_iter().find(|source| source.id == id);
        if current.ok_or(SourceError::NotFound)?.root != fields.root_path {
            self.check_place(&fields.root_path)?;
            self.check_folder(&fields.root_path).await?;
        }
        let saved = self.store.change_source(id, &fields).await;
        self.finish(saved, "changed", by)
    }

    fn finish(
        &self,
        saved: Result<SavedSource, StoreError>,
        what: &str,
        by: Actor,
    ) -> Result<ListedSource, SourceError> {
        match saved.map_err(|error| self.unavailable(error))? {
            SavedSource::Saved(source) => {
                self.log(&source, what, by);
                Ok(source)
            }
            SavedSource::Blocked(obstacle) => Err(SourceError::Blocked(obstacle)),
            SavedSource::NotFound => Err(SourceError::NotFound),
        }
    }

    async fn hide(&self, id: LibrarySourceId, by: Actor) -> Result<(), SourceError> {
        let removed = self.store.remove_source(id).await;
        let games = removed.map_err(|error| self.unavailable(error))?;
        let games = games.ok_or(SourceError::NotFound)?;
        let message = format!("library source {id} removed, games: {games}");
        self.console.admin_event(&message, by, None);
        Ok(())
    }

    async fn add_found(
        &self,
        id: LibrarySourceId,
        root: &str,
        mut games: Vec<WantedGame>,
        by: Actor,
    ) -> Result<AddedGames, SourceError> {
        for game in &mut games {
            game.name = game.name.trim().to_owned();
            if !is_line(&game.name, MAX_GAME_NAME_CHARS) {
                return Err(SourceError::InvalidName);
            }
        }
        let known = self.store.known_source(id).await;
        let known = known.map_err(|error| self.unavailable(error))?;
        if known.ok_or(SourceError::NotFound)?.root != root {
            return Ok(AddedGames::SourceChanged);
        }
        // Only what the disk shows can become a game. The names from the request are never opened.
        let listing = self.reader.read(root).await.map_err(SourceError::Folder)?;
        let there: HashSet<&str> = listing.folders.iter().map(String::as_str).collect();
        let wanted: Vec<bool> = games
            .iter()
            .map(|game| there.contains(game.folder.as_str()))
            .collect();
        games.retain(|game| there.contains(game.folder.as_str()));
        let added = self.store.add_games(id, root, &games).await;
        let AddedGames::Added(outcomes) = added.map_err(|error| self.unavailable(error))? else {
            return Ok(AddedGames::SourceChanged);
        };
        let count = |wanted| {
            outcomes
                .iter()
                .filter(|outcome| **outcome == wanted)
                .count()
        };
        let (new, back) = (count(FolderOutcome::Added), count(FolderOutcome::Restored));
        if new + back > 0 {
            let message = format!("library source {id}: {new} games added, {back} brought back");
            self.console.admin_event(&message, by, None);
        }
        let mut outcomes = outcomes.into_iter();
        let outcomes = wanted.into_iter().map(|there| {
            let outcome = there.then(|| outcomes.next()).flatten();
            outcome.unwrap_or(FolderOutcome::NotFound)
        });
        Ok(AddedGames::Added(outcomes.collect()))
    }

    async fn look(&self, id: LibrarySourceId) -> Result<Option<SourceContents>, StoreError> {
        let Some(known) = self.store.known_source(id).await? else {
            return Ok(None);
        };
        Ok(Some(match self.reader.read(&known.root).await {
            Ok(listing) => contents(known, &listing),
            Err(problem) => SourceContents {
                state: SourceState::Problem(problem),
                free: Vec::new(),
                missing: Vec::new(),
                skipped: 0,
                names: known.names,
            },
        }))
    }
}

impl Sources for SourceService {
    fn place(&self) -> LibraryPlace {
        let (uid, gid) = reads_as();
        LibraryPlace {
            directory: self.library.directory.to_string_lossy().into_owned(),
            uid,
            gid,
        }
    }

    fn sources(&self) -> BoxFuture<'_, Result<Vec<ListedSource>, StoreError>> {
        self.store.sources()
    }

    fn add(
        &self,
        fields: LibrarySourceFields,
        by: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>> {
        Box::pin(self.add(fields, by))
    }

    fn change(
        &self,
        id: LibrarySourceId,
        fields: LibrarySourceFields,
        by: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>> {
        Box::pin(self.change(id, fields, by))
    }

    fn remove(&self, id: LibrarySourceId, by: Actor) -> BoxFuture<'_, Result<(), SourceError>> {
        Box::pin(self.hide(id, by))
    }

    fn contents(
        &self,
        id: LibrarySourceId,
    ) -> BoxFuture<'_, Result<Option<SourceContents>, StoreError>> {
        Box::pin(self.look(id))
    }

    fn add_games(
        &self,
        id: LibrarySourceId,
        root: String,
        games: Vec<WantedGame>,
        by: Actor,
    ) -> BoxFuture<'_, Result<AddedGames, SourceError>> {
        Box::pin(async move { self.add_found(id, &root, games, by).await })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use server_domain::ports::sources::Obstacle;
    use server_domain::record_id::GameId;

    use super::*;
    use crate::config::LogFormat;
    use crate::folders::tests::{SlowDisk, run};

    /// Remembers sources by their folder, and one folder that a removed source has.
    #[derive(Default)]
    struct FakeStore {
        sources: Mutex<Vec<ListedSource>>,
        removed: &'static str,
        games: Vec<KnownFolder>,
        wanted: Mutex<Vec<WantedGame>>,
    }

    fn id_of(number: usize) -> LibrarySourceId {
        LibrarySourceId::parse(&format!("a0000000-0000-0000-0000-{number:012}")).unwrap()
    }

    impl SourceStore for FakeStore {
        fn sources(&self) -> BoxFuture<'_, Result<Vec<ListedSource>, StoreError>> {
            Box::pin(async { Ok(self.sources.lock().unwrap().clone()) })
        }

        fn is_removed<'a>(&'a self, root: &'a str) -> BoxFuture<'a, Result<bool, StoreError>> {
            Box::pin(async move { Ok(self.removed == root) })
        }

        fn known_source(
            &self,
            id: LibrarySourceId,
        ) -> BoxFuture<'_, Result<Option<KnownSource>, StoreError>> {
            Box::pin(async move {
                let sources = self.sources.lock().unwrap();
                let source = sources.iter().find(|source| source.id == id);
                Ok(source.map(|source| KnownSource {
                    root: source.root.clone(),
                    games: self.games.clone(),
                    other_roots: Vec::new(),
                    names: Vec::new(),
                }))
            })
        }

        fn add_source<'a>(
            &'a self,
            fields: &'a LibrarySourceFields,
        ) -> BoxFuture<'a, Result<SavedSource, StoreError>> {
            Box::pin(async move {
                let mut sources = self.sources.lock().unwrap();
                if let Some(other) = sources.iter().find(|other| other.root == fields.root_path) {
                    let obstacle = Obstacle::Source(other.name.clone());
                    return Ok(SavedSource::Blocked(obstacle));
                }
                let source = ListedSource {
                    id: id_of(sources.len()),
                    name: fields.name.clone(),
                    root: fields.root_path.clone(),
                    games: 0,
                };
                sources.push(source.clone());
                Ok(SavedSource::Saved(source))
            })
        }

        fn change_source<'a>(
            &'a self,
            id: LibrarySourceId,
            fields: &'a LibrarySourceFields,
        ) -> BoxFuture<'a, Result<SavedSource, StoreError>> {
            Box::pin(async move {
                let mut sources = self.sources.lock().unwrap();
                let source = sources.iter_mut().find(|source| source.id == id).unwrap();
                source.name.clone_from(&fields.name);
                source.root.clone_from(&fields.root_path);
                Ok(SavedSource::Saved(source.clone()))
            })
        }

        fn remove_source(
            &self,
            _: LibrarySourceId,
        ) -> BoxFuture<'_, Result<Option<u64>, StoreError>> {
            Box::pin(async { Ok(None) })
        }

        fn add_games<'a>(
            &'a self,
            _: LibrarySourceId,
            _: &'a str,
            games: &'a [WantedGame],
        ) -> BoxFuture<'a, Result<AddedGames, StoreError>> {
            Box::pin(async {
                self.wanted.lock().unwrap().extend_from_slice(games);
                Ok(AddedGames::Added(vec![FolderOutcome::Added; games.len()]))
            })
        }
    }

    fn service(store: FakeStore) -> (SourceService, std::sync::mpsc::Sender<()>) {
        let (disk, open) = SlowDisk::new();
        let service = SourceService {
            store: Arc::new(store),
            library: Library {
                directory: "/library".into(),
                data_directory: "/data".into(),
            },
            reader: Reader::with_patience(disk, Duration::from_millis(200)),
            console: Console::new(LogFormat::Text),
        };
        (service, open)
    }

    fn fields(name: &str, root: &str) -> LibrarySourceFields {
        LibrarySourceFields {
            name: name.into(),
            root_path: root.into(),
        }
    }

    const BY: Actor = Actor {
        session: None,
        address: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
    };

    #[test]
    fn name_and_folder_are_checked_before_anything_else() {
        let (service, _open) = service(FakeStore::default());
        run(async {
            let source = service.add(fields(" Games ", "/library/nas/ "), BY).await;
            let source = source.unwrap();
            assert_eq!(
                (source.name.as_str(), source.root.as_str()),
                ("Games", "/library/nas")
            );
            for (name, root, error) in [
                ("", "/library/a", SourceError::InvalidName),
                ("two\nlines", "/library/a", SourceError::InvalidName),
                ("Games", "/etc", SourceError::Folder(FolderProblem::Outside)),
                (
                    "Games",
                    "/library/../etc",
                    SourceError::Folder(FolderProblem::Outside),
                ),
            ] {
                let added = service.add(fields(name, root), BY).await;
                let changed = service.change(source.id, fields(name, root), BY).await;
                assert_eq!((added, changed), (Err(error.clone()), Err(error)));
            }
            let unknown = service
                .change(id_of(7), fields("Games", "/library/a"), BY)
                .await;
            assert_eq!(unknown, Err(SourceError::NotFound));
        });
    }

    #[test]
    fn a_drive_that_hangs_stops_only_its_own_source() {
        let (service, _open) = service(FakeStore {
            removed: "/library/removed/slow",
            ..FakeStore::default()
        });
        run(async {
            let no_answer = Err(SourceError::Folder(FolderProblem::NoAnswer));
            let (slow, quick) = tokio::join!(
                service.add(fields("Slow", "/library/slow"), BY),
                service.add(fields("Quick", "/library/quick"), BY)
            );
            assert_eq!(slow, no_answer);
            let quick = quick.unwrap();

            // What was removed comes back even now, and can be renamed and looked at.
            let removed = service
                .add(fields("Back", "/library/removed/slow"), BY)
                .await;
            let id = removed.unwrap().id;
            let renamed = service
                .change(id, fields("New", "/library/removed/slow"), BY)
                .await;
            assert_eq!(renamed.unwrap().name, "New");
            let contents = service.contents(id).await.unwrap().unwrap();
            assert_eq!(
                contents.state,
                SourceState::Problem(FolderProblem::NoAnswer)
            );
            assert!(contents.missing.is_empty() && contents.free.is_empty());
            let contents = service.contents(quick.id).await.unwrap().unwrap();
            assert_eq!(contents.state, SourceState::Ready);

            // Nothing moves to a folder that cannot be read.
            let moved = service
                .change(quick.id, fields("Quick", "/library/slow"), BY)
                .await;
            assert_eq!(moved, no_answer);
            assert_eq!(service.sources().await.unwrap()[0].root, "/library/quick");
        });
    }

    #[test]
    fn only_folders_that_the_server_finds_become_games() {
        let (service, _open) = service(FakeStore::default());
        let wanted = |games: &[(&str, &str)]| -> Vec<WantedGame> {
            let games = games.iter().map(|(folder, name)| WantedGame {
                folder: (*folder).into(),
                name: (*name).into(),
            });
            games.collect()
        };
        run(async {
            let source = service.add(fields("Games", "/library/nas"), BY).await;
            let id = source.unwrap().id;
            let games = wanted(&[
                ("../Portal", "A"),
                ("Portal", " Portal 1 "),
                ("Portal/bin", "B"),
                ("Gone", "C"),
            ]);
            let added = service
                .add_games(id, "/library/nas".into(), games, BY)
                .await;
            let nothing = FolderOutcome::NotFound;
            let outcomes = vec![nothing, FolderOutcome::Added, nothing, nothing];
            assert_eq!(added, Ok(AddedGames::Added(outcomes)));

            let portal = || wanted(&[("Portal", "Portal")]);
            let changed = service.add_games(id, "/library".into(), portal(), BY).await;
            assert_eq!(changed, Ok(AddedGames::SourceChanged));
            let unknown = service.add_games(id_of(7), "/library".into(), portal(), BY);
            assert_eq!(unknown.await, Err(SourceError::NotFound));
            for name in ["", "  ", "two\nlines"] {
                let games = wanted(&[("Portal", name)]);
                let refused = service
                    .add_games(id, "/library/nas".into(), games, BY)
                    .await;
                assert_eq!(refused, Err(SourceError::InvalidName), "{name:?}");
            }
            let games = service.store.sources().await.unwrap();
            assert_eq!(games.len(), 1);
        });
    }

    #[test]
    fn a_drive_that_hangs_adds_no_game() {
        let (service, _open) = service(FakeStore {
            removed: "/library/slow",
            ..FakeStore::default()
        });
        run(async {
            let source = service.add(fields("Slow", "/library/slow"), BY).await;
            let games = vec![WantedGame {
                folder: "Portal".into(),
                name: "Portal".into(),
            }];
            let added = service
                .add_games(source.unwrap().id, "/library/slow".into(), games, BY)
                .await;
            assert_eq!(added, Err(SourceError::Folder(FolderProblem::NoAnswer)));
        });
    }

    fn known(games: &[(&str, &str, bool)], other_roots: &[&str]) -> KnownSource {
        KnownSource {
            root: "/library".into(),
            games: games
                .iter()
                .map(|(folder, name, archived)| KnownFolder {
                    game: GameId::parse("b0000000-0000-0000-0000-000000000001").unwrap(),
                    folder: (*folder).into(),
                    name: (*name).into(),
                    archived: *archived,
                })
                .collect(),
            other_roots: other_roots.iter().map(ToString::to_string).collect(),
            names: vec!["half life".into(), "Doom".into()],
        }
    }

    fn listing(folders: &[&str]) -> Listing {
        Listing {
            folders: folders.iter().map(ToString::to_string).collect(),
            skipped: 3,
        }
    }

    #[test]
    fn folders_are_new_removed_or_missing() {
        let known = known(
            &[
                ("doom", "Doom", false),
                ("gone", "Gone", false),
                ("old", "Old Game", true),
                ("older", "Older", true),
            ],
            &["/library/nas", "/library/disks/big", "/library2"],
        );
        let found = listing(&["disks", "doom", "Half_Life", "nas", "nas2", "old"]);
        let contents = contents(known, &found);
        assert_eq!((contents.state, contents.skipped), (SourceState::Ready, 3));
        let free: Vec<_> = contents
            .free
            .iter()
            .map(|free| (free.folder.as_str(), free.name.as_str(), free.archived))
            .collect();
        assert_eq!(contents.names, ["half life", "Doom"]);
        assert_eq!(
            free,
            [
                ("Half_Life", "Half Life", false),
                ("nas2", "nas2", false),
                ("old", "Old Game", true)
            ]
        );
        let missing: Vec<_> = contents
            .missing
            .iter()
            .map(|game| game.name.as_str())
            .collect();
        assert_eq!(missing, ["Gone"]);
    }

    #[test]
    fn the_name_of_a_folder_becomes_the_name_of_a_game() {
        for (folder, name) in [
            ("Half_Life_2", "Half Life 2"),
            ("_Portal_", "Portal"),
            ("Doom (1993) [v1.9]", "Doom (1993) [v1.9]"),
            ("two\nlines", "two lines"),
            ("_", "_"),
        ] {
            assert_eq!(suggestion(folder), name);
        }
        assert_eq!(suggestion(&"x".repeat(255)).len(), MAX_GAME_NAME_CHARS);
    }

    #[test]
    fn a_source_without_any_folder_is_suspicious_only_if_it_has_games() {
        let games = [("doom", "Doom", false)];
        for (games, folders, state) in [
            (&games[..], &[][..], SourceState::Empty),
            (&games, &["nas"], SourceState::Empty),
            (&games, &["other"], SourceState::Ready),
            (&[("doom", "Doom", true)], &[], SourceState::Ready),
            (&[], &[], SourceState::Ready),
        ] {
            let contents = contents(known(games, &["/library/nas"]), &listing(folders));
            assert_eq!(contents.state, state, "{games:?} {folders:?}");
            let missing = usize::from(state == SourceState::Ready && !games.is_empty());
            let missing = if games.iter().any(|game| !game.2) {
                missing
            } else {
                0
            };
            assert_eq!(contents.missing.len(), missing);
        }
    }
}
