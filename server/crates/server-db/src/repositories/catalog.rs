// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as the people see them who play them.

use server_domain::credential::BoxFuture;
use server_domain::data_model::GameKind;
use server_domain::ports::StoreError;
use server_domain::ports::catalog::{
    Card, CardDetails, CardOrder, CardQuery, Cards, Catalog, Viewer,
};
use server_domain::ports::library::{GameFilter, GameSort, ListWindow, SortDirection};
use server_domain::record_id::GameId;

use super::{failure, games};
use crate::pool::Database;

/// The number of recommended games that are shown at once.
const FEATURED: ListWindow = ListWindow::new(0, 12);

pub(super) const fn sorted(order: CardOrder) -> (GameSort, SortDirection) {
    match order {
        CardOrder::Name => (GameSort::Name, SortDirection::Ascending),
        CardOrder::Newest => (GameSort::Added, SortDirection::Descending),
        CardOrder::Released => (GameSort::Released, SortDirection::Descending),
    }
}

impl Database {
    /// Emulators and the like are not among the games that people see.
    async fn shown(
        &self,
        viewer: Viewer,
        filter: GameFilter,
        order: CardOrder,
        window: ListWindow,
    ) -> Result<Cards, StoreError> {
        let filter = GameFilter {
            kind: Some(GameKind::Game),
            ..filter
        };
        let (sort, direction) = sorted(order);
        let mut snapshot = self.snapshot().await?;
        let scope = viewer.scope();
        let cards = games::cards(&mut snapshot, scope, &filter, sort, direction, window).await?;
        snapshot.commit().await.map_err(failure)?;
        Ok(cards)
    }
}

impl Catalog for Database {
    fn cards(&self, viewer: Viewer, query: CardQuery) -> BoxFuture<'_, Result<Cards, StoreError>> {
        let filter = GameFilter {
            name_contains: query.name,
            ..GameFilter::default()
        };
        Box::pin(self.shown(viewer, filter, query.order, query.window))
    }

    fn featured(&self, viewer: Viewer) -> BoxFuture<'_, Result<Vec<Card>, StoreError>> {
        let filter = GameFilter {
            only_featured: true,
            ..GameFilter::default()
        };
        Box::pin(async move {
            let cards = self.shown(viewer, filter, CardOrder::Newest, FEATURED);
            Ok(cards.await?.games)
        })
    }

    fn details(
        &self,
        viewer: Viewer,
        id: GameId,
    ) -> BoxFuture<'_, Result<Option<CardDetails>, StoreError>> {
        Box::pin(async move {
            let mut connection = self.pool().acquire().await.map_err(failure)?;
            games::read_card(&mut connection, id, viewer.scope()).await
        })
    }
}
