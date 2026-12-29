// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as the people see them who play them.

use super::library::{Archived, GameScope, ListWindow};
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::principal::{Principal, Role};
use crate::record_id::{GameId, ObjectId, UserId};

/// The account that looks. Everything that shows games to people asks for one,
/// so no way can forget what is hidden from them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewer {
    account: UserId,
    role: Role,
}

impl Viewer {
    pub const fn new(account: UserId, role: Role) -> Self {
        Self { account, role }
    }

    /// `None` for access without an account of its own: nobody knows what such
    /// a caller may see.
    pub fn of(principal: &Principal) -> Option<Self> {
        match principal {
            Principal::Session(session) => session
                .account()
                .map(|account| Self::new(account, session.role())),
            _ => None,
        }
    }

    pub const fn account(self) -> UserId {
        self.account
    }

    /// What this account may see at all: no removed games, and no games that
    /// one of its groups bans. Bans do not apply to administrators.
    pub const fn scope(self) -> GameScope {
        GameScope {
            archived: Archived::Hidden,
            restricted_for: match self.role {
                Role::Admin => None,
                Role::User => Some(self.account),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardOrder {
    Name,
    /// The game that was added last comes first.
    Newest,
    /// The game that was released last comes first. Games without that day are
    /// at the end.
    Released,
}

/// Which part of a list of games to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardQuery {
    /// Text in the name, in any letter case.
    pub name: Option<String>,
    pub order: CardOrder,
    pub window: ListWindow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: GameId,
    pub name: String,
    pub added_at: UnixMicros,
    pub cover: Option<ObjectId>,
}

/// What the page of one game shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardDetails {
    pub card: Card,
    pub short_description: String,
    /// Markdown.
    pub description: String,
    pub released_at: Option<UnixMicros>,
    pub banner: Option<ObjectId>,
    /// In the order in which they are shown.
    pub images: Vec<ObjectId>,
}

/// One part of the list and the size of all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cards {
    pub games: Vec<Card>,
    pub total: u64,
}

pub trait Catalog: Send + Sync {
    /// The games of the server. Emulators and the like are not among them.
    fn cards(&self, viewer: Viewer, query: CardQuery) -> BoxFuture<'_, Result<Cards, StoreError>>;

    /// The first games that administrators recommend, the last one added first.
    fn featured(&self, viewer: Viewer) -> BoxFuture<'_, Result<Vec<Card>, StoreError>>;

    /// `None` also for a game that this account may not see.
    fn details(
        &self,
        viewer: Viewer,
        id: GameId,
    ) -> BoxFuture<'_, Result<Option<CardDetails>, StoreError>>;
}

/// A server without games, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCatalog;

impl Catalog for NoCatalog {
    fn cards(&self, _: Viewer, _: CardQuery) -> BoxFuture<'_, Result<Cards, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn featured(&self, _: Viewer) -> BoxFuture<'_, Result<Vec<Card>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn details(
        &self,
        _: Viewer,
        _: GameId,
    ) -> BoxFuture<'_, Result<Option<CardDetails>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::role_rights;
    use crate::principal::{Device, Session, SessionClass, SessionStage, Token, TokenKind};

    #[test]
    fn bans_apply_to_everybody_but_administrators() {
        let account = UserId::parse("10000000-0000-0000-0000-000000000001").expect("a user id");
        for (role, restricted_for) in [(Role::User, Some(account)), (Role::Admin, None)] {
            let viewer = Viewer::new(account, role);
            assert_eq!(viewer.account(), account);
            assert_eq!(
                viewer.scope(),
                GameScope {
                    archived: Archived::Hidden,
                    restricted_for,
                }
            );
        }
    }

    #[test]
    fn access_without_an_account_sees_nothing() {
        let rights = role_rights(Role::Admin);
        let session = Session::synthetic(
            Role::Admin,
            SessionStage::Authenticated,
            SessionClass::Browser,
            0,
        );
        for principal in [
            Principal::Anonymous,
            Principal::Session(session),
            Principal::Token(Token::new(TokenKind::Personal, &rights, &rights)),
            Principal::Token(Token::new(TokenKind::Service, &rights, &rights)),
            Principal::Device(Device::new(&rights, &rights)),
        ] {
            assert_eq!(Viewer::of(&principal), None, "{principal:?}");
        }
    }
}
