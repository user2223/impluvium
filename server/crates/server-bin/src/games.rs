// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as an administrator manages them.

use std::collections::HashMap;
use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::games::{
    EditError, EditedGame, GameField, GamePage, GameQuery, Games, ListedGame,
};
use server_domain::ports::library::{
    ArchivableRecord, Archived, Change, Game, GameFilter, GamePatch, GameScope, LibraryReader,
    LibraryWriter,
};
use server_domain::ports::objects::ObjectError;
use server_domain::ports::sources::SourceStore;
use server_domain::record_id::{GameId, LibrarySourceId, ObjectId};

use crate::logging::Level;
use crate::news::{OWN_PICTURES, is_line};
use crate::pictures::Pictures;
use crate::sources::MAX_GAME_NAME_CHARS;
use crate::start::Console;

const MAX_SHORT_DESCRIPTION_CHARS: usize = 300;
const MAX_DESCRIPTION_CHARS: usize = 100_000;
const MAX_IMAGES: usize = 20;

/// Whatever ratings somebody may see, but not what was removed.
const MANAGED: GameScope = GameScope {
    archived: Archived::Hidden,
    restricted_for: None,
};

pub(crate) struct GameService {
    pub(crate) reader: Arc<dyn LibraryReader>,
    pub(crate) sources: Arc<dyn SourceStore>,
    pub(crate) writer: Arc<dyn LibraryWriter>,
    pub(crate) pictures: Pictures,
    pub(crate) console: Console,
}

type SourceNames = HashMap<LibrarySourceId, String>;

fn listed(game: &Game, names: &SourceNames) -> ListedGame {
    let source = game.library_source_id;
    ListedGame {
        id: game.id,
        name: game.fields.name.clone(),
        source,
        // Without a name the source was removed just now, and the game with it.
        source_name: names.get(&source).cloned().unwrap_or_default(),
        folder: game.relative_path.clone(),
        added_at: game.created_at,
    }
}

/// The change as it is stored.
fn checked(patch: GamePatch) -> Result<GamePatch, EditError> {
    let trimmed = |text: Option<String>| text.map(|text| text.trim().to_owned());
    let patch = GamePatch {
        name: trimmed(patch.name),
        short_description: trimmed(patch.short_description),
        description: patch.description.map(|text| {
            if text.trim().is_empty() {
                String::new()
            } else {
                text
            }
        }),
        ..patch
    };
    let texts = [
        (GameField::Name, &patch.name),
        (GameField::ShortDescription, &patch.short_description),
        (GameField::Description, &patch.description),
    ];
    for (field, text) in texts {
        let valid = text.as_ref().is_none_or(|text| match field {
            GameField::Name => is_line(text, MAX_GAME_NAME_CHARS),
            GameField::ShortDescription => {
                text.is_empty() || is_line(text, MAX_SHORT_DESCRIPTION_CHARS)
            }
            _ => text.chars().count() <= MAX_DESCRIPTION_CHARS && !text.contains('\0'),
        });
        if !valid {
            return Err(EditError::Invalid(field));
        }
    }
    for (field, text) in texts {
        if text
            .as_ref()
            .is_some_and(|text| text.contains(OWN_PICTURES))
        {
            return Err(EditError::OwnPicture(field));
        }
    }
    let images = patch.carousel.as_ref();
    if images.is_some_and(|images| images.len() > MAX_IMAGES) {
        return Err(EditError::Invalid(GameField::Images));
    }
    Ok(patch)
}

impl GameService {
    async fn source_names(&self) -> Result<SourceNames, StoreError> {
        let sources = self.sources.sources().await?;
        Ok(sources
            .into_iter()
            .map(|source| (source.id, source.name))
            .collect())
    }

    async fn page(&self, query: GameQuery) -> Result<GamePage, StoreError> {
        let filter = GameFilter {
            library_source: query.source,
            name_contains: query.name,
            ..GameFilter::default()
        };
        let (sort, direction) = (query.sort, query.direction);
        let list = self
            .reader
            .games(MANAGED, &filter, sort, direction, query.window)
            .await?;
        let names = self.source_names().await?;
        Ok(GamePage {
            games: list.games.iter().map(|game| listed(game, &names)).collect(),
            total: list.total,
        })
    }

    async fn read(&self, id: GameId) -> Result<Option<EditedGame>, StoreError> {
        let Some(found) = self.reader.game(id, MANAGED).await? else {
            return Ok(None);
        };
        let game = found.game;
        Ok(Some(EditedGame {
            listed: listed(&game, &self.source_names().await?),
            short_description: game.fields.short_description,
            description: game.fields.description,
            released_at: game.fields.released_at,
            featured: game.fields.featured,
            cover: game.images.cover,
            banner: game.images.banner,
            images: game.images.carousel,
        }))
    }

    /// Finds the field with something that was not uploaded for a game. The
    /// store checks it again, but does not say which one it was.
    async fn foreign_picture(&self, patch: &GamePatch) -> Result<Option<GameField>, StoreError> {
        let one = |picture: Option<Option<ObjectId>>| Vec::from_iter(picture.flatten());
        for (field, pictures) in [
            (GameField::Cover, one(patch.cover)),
            (GameField::Banner, one(patch.banner)),
            (
                GameField::Images,
                patch.carousel.clone().unwrap_or_default(),
            ),
        ] {
            for picture in pictures {
                let found = self.reader.object_metadata(picture).await?;
                if found.is_none_or(|found| found.purpose != ObjectPurpose::GameImage) {
                    return Ok(Some(field));
                }
            }
        }
        Ok(None)
    }

    async fn patch(&self, id: GameId, patch: &GamePatch) -> Result<Change, StoreError> {
        let mut transaction = self.writer.begin().await?;
        let change = transaction.patch_game(id, patch).await?;
        transaction.commit().await?;
        Ok(change)
    }

    async fn change(
        &self,
        id: GameId,
        patch: GamePatch,
        by: Actor,
    ) -> Result<EditedGame, EditError> {
        let patch = checked(patch)?;
        let failed = |error: StoreError| {
            let message = format!("game {id} could not be changed: {error}");
            self.console.log(Level::Warn, &message);
            EditError::Unavailable
        };
        if let Some(field) = self.foreign_picture(&patch).await.map_err(failed)? {
            return Err(EditError::Invalid(field));
        }
        match self.patch(id, &patch).await.map_err(failed)? {
            Change::NotFound => return Err(EditError::NotFound),
            Change::Unchanged => {}
            Change::Changed => {
                let message = format!("game {id} changed");
                self.console.admin_event(&message, by, None);
            }
        }
        let game = self.read(id).await.map_err(|_| EditError::Unavailable)?;
        game.ok_or(EditError::NotFound)
    }

    async fn archive(&self, id: GameId) -> Result<Change, StoreError> {
        let mut transaction = self.writer.begin().await?;
        let change = transaction.archive(ArchivableRecord::Game(id)).await?;
        transaction.commit().await?;
        Ok(change)
    }

    async fn hide(&self, id: GameId, by: Actor) -> Result<bool, StoreError> {
        let change = self.archive(id).await.inspect_err(|error| {
            let message = format!("game {id} could not be removed: {error}");
            self.console.log(Level::Warn, &message);
        })?;
        if change == Change::Changed {
            let message = format!("game {id} removed");
            self.console.admin_event(&message, by, None);
        }
        Ok(change != Change::NotFound)
    }
}

impl Games for GameService {
    fn list(&self, query: GameQuery) -> BoxFuture<'_, Result<GamePage, StoreError>> {
        Box::pin(self.page(query))
    }

    fn game(&self, id: GameId) -> BoxFuture<'_, Result<Option<EditedGame>, StoreError>> {
        Box::pin(self.read(id))
    }

    fn edit(
        &self,
        id: GameId,
        patch: GamePatch,
        by: Actor,
    ) -> BoxFuture<'_, Result<EditedGame, EditError>> {
        Box::pin(self.change(id, patch, by))
    }

    fn upload_picture(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        let (purpose, visibility) = (ObjectPurpose::GameImage, ObjectVisibility::Users);
        Box::pin(self.pictures.keep(purpose, visibility, picture))
    }

    fn remove(&self, id: GameId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(self.hide(id, by))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> GamePatch {
        GamePatch {
            name: Some(text.into()),
            ..GamePatch::default()
        }
    }

    fn short(text: &str) -> GamePatch {
        GamePatch {
            short_description: Some(text.into()),
            ..GamePatch::default()
        }
    }

    fn long(text: &str) -> GamePatch {
        GamePatch {
            description: Some(text.into()),
            ..GamePatch::default()
        }
    }

    #[test]
    fn a_change_is_stored_without_surplus_spaces_and_leaves_the_rest_alone() {
        assert_eq!(checked(GamePatch::default()), Ok(GamePatch::default()));
        assert_eq!(checked(name(" Half Life ")), Ok(name("Half Life")));
        assert_eq!(checked(short(" ")), Ok(short("")));
        assert_eq!(checked(long(" \n")), Ok(long("")));
        let text = "    code\n\n![](https://example.test/picture.png)\n";
        assert_eq!(checked(long(text)), Ok(long(text)));
    }

    #[test]
    fn a_text_that_cannot_be_shown_is_refused_with_its_field() {
        use GameField::{Description, Name, ShortDescription};
        let at_most = |limit| ["\u{e4}".repeat(limit), "\u{e4}".repeat(limit + 1)];
        for (field, limit, patch) in [
            (Name, 200, name as fn(&str) -> GamePatch),
            (ShortDescription, 300, short),
            (Description, 100_000, long),
        ] {
            let [fits, exceeds] = at_most(limit);
            assert!(checked(patch(&fits)).is_ok(), "{field:?}");
            assert_eq!(checked(patch(&exceeds)), Err(EditError::Invalid(field)));
            assert_eq!(checked(patch("a\0b")), Err(EditError::Invalid(field)));
            let picture = "![](https://games.example.test/api/v1/object/1)";
            assert_eq!(checked(patch(picture)), Err(EditError::OwnPicture(field)));
        }
        let picture = ObjectId::parse("50000000-0000-0000-0000-000000000001").unwrap();
        for (count, valid) in [(20, true), (21, false)] {
            let patch = GamePatch {
                carousel: Some(vec![picture; count]),
                ..GamePatch::default()
            };
            let images = Err(EditError::Invalid(GameField::Images));
            assert_eq!(
                checked(patch.clone()),
                if valid { Ok(patch) } else { images }
            );
        }
        for refused in [name(" "), name("two\nlines")] {
            assert_eq!(checked(refused), Err(EditError::Invalid(Name)));
        }
        let lines = checked(short("two\nlines"));
        assert_eq!(lines, Err(EditError::Invalid(ShortDescription)));
    }
}
