// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Game lists, compared with a model that filters plain table rows in Rust.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use server_db::FileObjectStore;
use server_db::domain::data_model::{GameCompanyRole, GameKind};
use server_db::domain::ports::StoreError;
use server_db::domain::ports::catalog::{Card, CardOrder, CardQuery, Catalog, Viewer};
use server_db::domain::ports::library::{
    Archived, Change, CompanyFilter, GameFields, GameFilter, GameScope, GameSort, LibraryReader,
    ListWindow, SortDirection,
};
use server_db::domain::ports::objects::ObjectStore;
use server_db::domain::principal::Role;
use server_db::domain::record_id::{CompanyId, GameId, ObjectId, TagId, UserId};

use super::super::{TestDb, run_model_fixture};
use super::{begin, unrestricted};

const EVERYTHING: GameScope = GameScope {
    archived: Archived::Included,
    restricted_for: None,
};
const WHOLE: ListWindow = ListWindow::new(0, ListWindow::MAX_TAKE);

struct ModelGame {
    id: GameId,
    kind: String,
    name: String,
    /// Position of the name in the order of the database.
    name_rank: usize,
    description: String,
    featured: bool,
    released: Option<i64>,
    added: i64,
    archived: bool,
    carousel: i64,
    tags: BTreeSet<TagId>,
    companies: BTreeSet<(CompanyId, String)>,
    ratings: BTreeSet<(String, String)>,
    /// Whether each version is archived, and its platforms.
    versions: Vec<(bool, Vec<i32>)>,
}

struct Model {
    games: Vec<ModelGame>,
    /// Banned ratings by account.
    bans: Vec<(UserId, String, String)>,
}

async fn rows<T>(test: &TestDb, sql: &'static str) -> Vec<T>
where
    T: Send + Unpin + for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow>,
{
    sqlx::query_as(sql)
        .fetch_all(test.db.pool())
        .await
        .expect("a plain table reads")
}

impl Model {
    async fn load(test: &TestDb) -> Self {
        let names = test
            .text_column("SELECT DISTINCT name FROM games ORDER BY name")
            .await;
        let tags: Vec<(String, String)> = rows(
            test,
            "SELECT game_id::text, tag_id::text FROM game_tag_links",
        )
        .await;
        let companies: Vec<(String, String, String)> = rows(
            test,
            "SELECT game_id::text, company_id::text, role FROM game_companies",
        )
        .await;
        let ratings: Vec<(String, String, String)> = rows(
            test,
            "SELECT game_id::text, organization, rating FROM game_age_ratings",
        )
        .await;
        let versions: Vec<(String, String, bool)> = rows(
            test,
            "SELECT id::text, game_id::text, archived_at IS NOT NULL FROM versions",
        )
        .await;
        let platforms: Vec<(String, i32)> = rows(
            test,
            "SELECT version_id::text, platform FROM launch_options \
             UNION ALL SELECT version_id::text, platform FROM setup_steps",
        )
        .await;
        type Row = (
            String,
            String,
            String,
            String,
            bool,
            Option<i64>,
            i64,
            bool,
            i64,
        );
        let games: Vec<Row> = rows(
            test,
            "SELECT g.id::text, g.kind, g.name, g.description, g.featured, \
                extract(epoch FROM g.released_at)::bigint, extract(epoch FROM g.created_at)::bigint, \
                g.archived_at IS NOT NULL OR s.archived_at IS NOT NULL, \
                (SELECT count(*) FROM game_images i WHERE i.game_id = g.id AND i.role = 'carousel') \
             FROM games g, library_sources s WHERE s.id = g.library_source_id",
        )
        .await;
        let games = games
            .into_iter()
            .map(
                |(id, kind, name, description, featured, released, added, archived, carousel)| {
                    ModelGame {
                        id: GameId::parse(&id).expect("a game id"),
                        name_rank: names
                            .iter()
                            .position(|other| *other == name)
                            .expect("a rank"),
                        tags: tags
                            .iter()
                            .filter(|row| row.0 == id)
                            .map(|row| TagId::parse(&row.1).expect("a tag id"))
                            .collect(),
                        companies: companies
                            .iter()
                            .filter(|row| row.0 == id)
                            .map(|row| {
                                (
                                    CompanyId::parse(&row.1).expect("a company id"),
                                    row.2.clone(),
                                )
                            })
                            .collect(),
                        ratings: ratings
                            .iter()
                            .filter(|row| row.0 == id)
                            .map(|row| (row.1.clone(), row.2.clone()))
                            .collect(),
                        versions: versions
                            .iter()
                            .filter(|row| row.1 == id)
                            .map(|version| {
                                let own = platforms.iter().filter(|row| row.0 == version.0);
                                (version.2, own.map(|row| row.1).collect())
                            })
                            .collect(),
                        kind,
                        name,
                        description,
                        featured,
                        released,
                        added,
                        archived,
                        carousel,
                    }
                },
            )
            .collect();
        let bans: Vec<(String, String, String)> = rows(
            test,
            "SELECT m.user_id::text, b.organization, b.rating \
             FROM user_group_memberships m, banned_age_ratings b WHERE b.group_id = m.group_id",
        )
        .await;
        Self {
            games,
            bans: bans
                .into_iter()
                .map(|row| (UserId::parse(&row.0).expect("a user id"), row.1, row.2))
                .collect(),
        }
    }

    fn contains(&self, game: &ModelGame, scope: GameScope, filter: &GameFilter) -> bool {
        let with_archived = scope.archived == Archived::Included;
        if game.archived && !with_archived {
            return false;
        }
        if let Some(user) = scope.restricted_for {
            let banned: Vec<_> = self.bans.iter().filter(|ban| ban.0 == user).collect();
            let hit = |ban: &&(UserId, String, String)| {
                game.ratings.contains(&(ban.1.clone(), ban.2.clone()))
            };
            if !banned.is_empty() && (game.ratings.is_empty() || banned.iter().any(hit)) {
                return false;
            }
        }
        let versions: Vec<_> = game
            .versions
            .iter()
            .filter(|(archived, _)| with_archived || !archived)
            .collect();
        filter.kind.is_none_or(|kind| kind.as_str() == game.kind)
            && filter
                .tags
                .as_ref()
                .is_none_or(|tags| tags.iter().any(|tag| game.tags.contains(tag)))
            && filter.platforms.as_ref().is_none_or(|wanted| {
                versions
                    .iter()
                    .any(|(_, own)| own.iter().any(|platform| wanted.contains(platform)))
            })
            && filter.company.as_ref().is_none_or(|filter| {
                filter.roles.iter().any(|role| {
                    let link = (filter.company, role.as_str().to_owned());
                    game.companies.contains(&link)
                })
            })
            && filter
                .name_contains
                .as_ref()
                .is_none_or(|text| game.name.to_lowercase().contains(&text.to_lowercase()))
            && (!filter.only_featured || game.featured)
            && (!filter.without_description || game.description.is_empty())
            && (!filter.without_carousel || game.carousel == 0)
            && (!filter.without_versions || versions.is_empty())
    }

    /// The ids of the whole list in order.
    fn list(
        &self,
        scope: GameScope,
        filter: &GameFilter,
        sort: GameSort,
        direction: SortDirection,
    ) -> Vec<GameId> {
        let mut games: Vec<_> = self
            .games
            .iter()
            .filter(|game| self.contains(game, scope, filter))
            .collect();
        let rank = |game: &ModelGame| match sort {
            GameSort::Released => game.released,
            GameSort::Added => Some(game.added),
            GameSort::Name => i64::try_from(game.name_rank).ok(),
        };
        match direction {
            SortDirection::Ascending => {
                games.sort_by_key(|game| (rank(game).is_none(), rank(game), game.id));
            }
            SortDirection::Descending => {
                games.sort_by_key(|game| (rank(game).is_none(), Reverse(rank(game)), game.id));
            }
        }
        games.iter().map(|game| game.id).collect()
    }
}

/// The lists that arise when one restriction at a time is lifted.
fn relaxed(scope: GameScope, filter: &GameFilter) -> Vec<(&'static str, GameScope, GameFilter)> {
    let lift = |name, change: fn(&mut GameScope, &mut GameFilter)| {
        let (mut scope, mut filter) = (scope, filter.clone());
        change(&mut scope, &mut filter);
        (name, scope, filter)
    };
    vec![
        lift("archived", |scope, _| scope.archived = Archived::Included),
        lift("restricted_for", |scope, _| scope.restricted_for = None),
        lift("kind", |_, filter| filter.kind = None),
        lift("tags", |_, filter| filter.tags = None),
        lift("platforms", |_, filter| filter.platforms = None),
        lift("company", |_, filter| filter.company = None),
        lift("name_contains", |_, filter| filter.name_contains = None),
        lift("only_featured", |_, filter| filter.only_featured = false),
        lift("without_description", |_, filter| {
            filter.without_description = false;
        }),
        lift("without_carousel", |_, filter| {
            filter.without_carousel = false;
        }),
        lift("without_versions", |_, filter| {
            filter.without_versions = false;
        }),
    ]
}

fn tag(number: u8) -> TagId {
    TagId::parse(&format!("90000000-0000-0000-0000-00000000000{number}")).expect("a tag id")
}

fn user(number: u8) -> UserId {
    UserId::parse(&format!("10000000-0000-0000-0000-00000000000{number}")).expect("a user id")
}

fn scopes() -> Vec<GameScope> {
    let mut scopes = Vec::new();
    for archived in [Archived::Hidden, Archived::Included] {
        for restricted_for in [
            None,
            Some(user(1)),
            Some(user(2)),
            Some(user(3)),
            Some(user(4)),
        ] {
            scopes.push(GameScope {
                archived,
                restricted_for,
            });
        }
    }
    scopes
}

/// Tags, platforms and companies for every scope, then text, kind and the
/// yes-or-no filters.
fn requests() -> Vec<(GameScope, GameFilter)> {
    use GameCompanyRole::{Developer, Publisher};
    let company = |number: u8, roles: &[GameCompanyRole]| {
        let id = format!("a0000000-0000-0000-0000-00000000000{number}");
        Some(CompanyFilter {
            company: CompanyId::parse(&id).expect("a company id"),
            roles: roles.to_vec(),
        })
    };
    let mut requests = Vec::new();
    for scope in scopes() {
        for tags in [
            None,
            Some(vec![]),
            Some(vec![tag(1)]),
            Some(vec![tag(9), tag(2), tag(1)]),
        ] {
            for platforms in [None, Some(vec![]), Some(vec![1]), Some(vec![3, 9, 3])] {
                for company in [
                    None,
                    company(1, &[]),
                    company(1, &[Developer]),
                    company(1, &[Publisher]),
                    company(1, &[Developer, Publisher]),
                    company(9, &[Developer, Publisher]),
                ] {
                    requests.push((
                        scope,
                        GameFilter {
                            tags: tags.clone(),
                            platforms: platforms.clone(),
                            company,
                            ..GameFilter::default()
                        },
                    ));
                }
            }
        }
    }
    let texts = [
        None,
        Some(""),
        Some("ALPHA"),
        Some("%"),
        Some("_"),
        Some("\\"),
        Some("öl"),
        Some("ÄRGER Ü"),
        Some("'s \"quoted\"; --"),
        Some("' OR true --"),
    ];
    for archived in [Archived::Hidden, Archived::Included] {
        for text in texts {
            for kind in [None, Some(GameKind::Game), Some(GameKind::Dependency)] {
                for flags in 0..16_u8 {
                    requests.push((
                        GameScope {
                            archived,
                            ..EVERYTHING
                        },
                        GameFilter {
                            kind,
                            name_contains: text.map(str::to_owned),
                            only_featured: flags & 1 != 0,
                            without_description: flags & 2 != 0,
                            without_carousel: flags & 4 != 0,
                            without_versions: flags & 8 != 0,
                            ..GameFilter::default()
                        },
                    ));
                }
            }
        }
    }
    requests
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn combined_filters_match_the_model() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, include_str!("../fixtures/model/game-list.sql")).await;
    let model = Model::load(&test).await;
    let reader: &dyn LibraryReader = &test.db;
    let orders: Vec<_> = [GameSort::Released, GameSort::Added, GameSort::Name]
        .into_iter()
        .flat_map(|sort| {
            [SortDirection::Ascending, SortDirection::Descending].map(|direction| (sort, direction))
        })
        .collect();
    let windows = [(0, 50), (0, 2), (1, 3), (2, 1), (0, 0), (40, 5)];

    let mut discriminating = BTreeSet::new();
    for (index, (scope, filter)) in requests().into_iter().enumerate() {
        // Each request takes the next order and, more slowly, the next window.
        let (sort, direction) = orders[index % orders.len()];
        let (skip, take) = windows[index / orders.len() % windows.len()];
        let expected = model.list(scope, &filter, sort, direction);
        let page = reader
            .games(scope, &filter, sort, direction, ListWindow::new(skip, take))
            .await
            .expect("the list reads");
        let request =
            format!("{scope:?} {filter:?} {sort:?} {direction:?} skip {skip} take {take}");
        assert_eq!(page.total, expected.len() as u64, "{request}");
        let window: Vec<_> = expected
            .iter()
            .copied()
            .skip(skip as usize)
            .take(take as usize)
            .collect();
        let ids: Vec<_> = page.games.iter().map(|game| game.id).collect();
        assert_eq!(ids, window, "{request}");
        for (name, scope, filter) in relaxed(scope, &filter) {
            if model.list(scope, &filter, sort, direction) != expected && !expected.is_empty() {
                discriminating.insert(name);
            }
        }
    }
    // A filter that the query ignored would have changed at least one of the
    // lists above that are not empty.
    assert_eq!(
        discriminating.len(),
        relaxed(EVERYTHING, &GameFilter::default()).len()
    );
}

/// A list, a single game and the page of a game must agree on what an account may see.
#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn every_way_shows_an_account_the_same_games() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, include_str!("../fixtures/model/game-list.sql")).await;
    test.run(
        "INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility)
        SELECT md5('cover ' || id)::uuid, sha256(id::text::bytea), 9, 'image/png', 'game_image', 'users'
        FROM games",
    )
    .await;
    test.run("UPDATE games SET cover_object_id = md5('cover ' || id)::uuid")
        .await;
    let covers: Vec<(String, String)> =
        rows(&test, "SELECT id::text, cover_object_id::text FROM games").await;
    let covers: BTreeMap<_, _> = covers.into_iter().collect();
    let store = FileObjectStore::new(test.db.clone(), Path::new("unused"));
    let model = Model::load(&test).await;
    let anything = GameFilter::default();
    let (mut banned, mut allowed) = (0, 0);
    for number in 1..=4 {
        for role in [Role::User, Role::Admin] {
            let viewer = Viewer::new(user(number), role);
            let scope = viewer.scope();
            for game in &model.games {
                let visible = model.contains(game, scope, &anything);
                let cover = ObjectId::parse(&covers[&game.id.to_string()]).expect("an object id");
                let picture = store.find(cover, Some(viewer)).await;
                let picture = picture.expect("look the cover up").expect("the cover");
                assert_eq!(picture.in_visible_game, visible, "{viewer:?} {}", game.name);
                let card = Card {
                    id: game.id,
                    name: game.name.clone(),
                    added_at: game.added * 1_000_000,
                    cover: Some(cover),
                };
                let page = test.db.details(viewer, game.id).await;
                let page = page.expect("read the page").map(|page| {
                    assert_eq!(page.description, game.description);
                    assert_eq!(page.released_at, game.released.map(|day| day * 1_000_000));
                    assert_eq!(page.images.len() as i64, game.carousel);
                    page.card
                });
                assert_eq!(page, visible.then_some(card), "{viewer:?} {}", game.name);
                let details = test.db.game(game.id, scope).await;
                let details = details.expect("read the game");
                assert_eq!(details.is_some(), visible, "{viewer:?} {}", game.name);
                if !game.archived && !model.bans.is_empty() && role == Role::User {
                    *(if visible { &mut allowed } else { &mut banned }) += 1;
                }
            }
            let games = GameFilter {
                kind: Some(GameKind::Game),
                ..GameFilter::default()
            };
            for (order, sort, direction) in [
                (CardOrder::Name, GameSort::Name, SortDirection::Ascending),
                (
                    CardOrder::Newest,
                    GameSort::Added,
                    SortDirection::Descending,
                ),
                (
                    CardOrder::Released,
                    GameSort::Released,
                    SortDirection::Descending,
                ),
            ] {
                let query = CardQuery {
                    name: None,
                    order,
                    window: WHOLE,
                };
                let cards = test.db.cards(viewer, query).await.expect("list the cards");
                let ids: Vec<_> = cards.games.iter().map(|card| card.id).collect();
                assert_eq!(ids, model.list(scope, &games, sort, direction));
                assert_eq!(cards.total, ids.len() as u64);
            }
            let featured = GameFilter {
                only_featured: true,
                ..games
            };
            let newest = (GameSort::Added, SortDirection::Descending);
            let mut wanted = model.list(scope, &featured, newest.0, newest.1);
            wanted.truncate(12);
            let cards = test.db.featured(viewer).await.expect("list the best");
            let ids: Vec<_> = cards.iter().map(|card| card.id).collect();
            assert_eq!(ids, wanted, "{viewer:?}");
        }
    }
    assert!(banned > 0 && allowed > 0, "{banned} {allowed}");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn pages_join_into_the_whole_list_and_carry_complete_games() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, include_str!("../fixtures/model/game-list.sql")).await;
    let model = Model::load(&test).await;
    let filter = GameFilter::default();
    for sort in [GameSort::Released, GameSort::Added, GameSort::Name] {
        for direction in [SortDirection::Ascending, SortDirection::Descending] {
            let mut joined = Vec::new();
            for skip in (0..12).step_by(5) {
                let window = ListWindow::new(skip, 5);
                let page = test
                    .db
                    .games(EVERYTHING, &filter, sort, direction, window)
                    .await
                    .expect("a page");
                assert_eq!(page.total, 12);
                joined.extend(page.games);
            }
            let ids: Vec<_> = joined.iter().map(|game| game.id).collect();
            assert_eq!(ids, model.list(EVERYTHING, &filter, sort, direction));
            for game in joined {
                let single = test
                    .db
                    .game(game.id, unrestricted(Archived::Included))
                    .await
                    .expect("read the game")
                    .expect("a listed game exists");
                assert_eq!(game, single.game);
            }
        }
    }

    let unsearchable = GameFilter {
        name_contains: Some("a\0b".into()),
        ..GameFilter::default()
    };
    assert_eq!(
        test.db
            .games(
                EVERYTHING,
                &unsearchable,
                GameSort::Name,
                SortDirection::Ascending,
                WHOLE
            )
            .await,
        Err(StoreError::InvalidValue)
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_change_halfway_through_does_not_mix_two_states() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, include_str!("../fixtures/model/game-list.sql")).await;
    let filter = GameFilter {
        name_contains: Some("alpha".into()),
        ..GameFilter::default()
    };
    let (sort, direction) = (GameSort::Name, SortDirection::Ascending);
    let read = || test.db.games(EVERYTHING, &filter, sort, direction, WHOLE);
    let before = read().await.expect("the list before the change");
    assert_eq!((before.games.len(), before.total), (6, 6));
    let renamed = before.games.first().expect("a game").id;

    let during = test
        .db
        .games_with_pause(EVERYTHING, &filter, sort, direction, WHOLE, async {
            let mut transaction = begin(&test).await;
            let change = transaction
                .update_game(renamed, &GameFields::named("Something else"))
                .await;
            assert_eq!(change, Ok(Change::Changed));
            transaction.commit().await.expect("commit the change");
        })
        .await
        .expect("the list around the change");
    assert_eq!(during, before);

    let after = read().await.expect("the list after the change");
    assert_eq!((after.games.len(), after.total), (5, 5));
    assert!(after.games.iter().all(|game| game.id != renamed));
}
