// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as the people see them who play them.

use server_domain::credential::BoxFuture;
use server_domain::data_model::GameKind;
use server_domain::ports::StoreError;
use server_domain::ports::catalog::{Card, CardOrder, CardQuery, Cards, Catalog, Viewer};
use server_domain::ports::library::{
    Game, GameFilter, GameList, GameSort, LibraryReader, SortDirection,
};
use server_domain::record_id::GameId;

use super::{failure, games};
use crate::pool::Database;

fn card(game: Game) -> Card {
    Card {
        id: game.id,
        name: game.fields.name,
        added_at: game.created_at,
    }
}

pub(super) fn cards(list: GameList) -> Cards {
    Cards {
        games: list.games.into_iter().map(card).collect(),
        total: list.total,
    }
}

pub(super) const fn sorted(order: CardOrder) -> (GameSort, SortDirection) {
    match order {
        CardOrder::Name => (GameSort::Name, SortDirection::Ascending),
        CardOrder::Newest => (GameSort::Added, SortDirection::Descending),
    }
}

impl Catalog for Database {
    fn cards(&self, viewer: Viewer, query: CardQuery) -> BoxFuture<'_, Result<Cards, StoreError>> {
        Box::pin(async move {
            let filter = GameFilter {
                kind: Some(GameKind::Game),
                name_contains: query.name,
                ..GameFilter::default()
            };
            let (sort, direction) = sorted(query.order);
            let list = self.games(viewer.scope(), &filter, sort, direction, query.window);
            list.await.map(cards)
        })
    }

    fn card(&self, viewer: Viewer, id: GameId) -> BoxFuture<'_, Result<Option<Card>, StoreError>> {
        Box::pin(async move {
            let mut connection = self.pool().acquire().await.map_err(failure)?;
            games::read_card(&mut connection, id, viewer.scope()).await
        })
    }
}
