// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News articles that administrators write for everybody with an account.

use super::accounts::Actor;
use super::library::ListWindow;
use super::objects::ObjectError;
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::record_id::{ArticleId, NewsTagId, ObjectId, UserId};

/// An article as an administrator wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleText {
    pub title: String,
    pub description: String,
    /// Markdown.
    pub content: String,
    pub tags: Vec<String>,
    /// A picture that was uploaded for an article.
    pub image: Option<ObjectId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleTag {
    pub id: NewsTagId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Article {
    pub id: ArticleId,
    pub title: String,
    pub description: String,
    pub content: String,
    /// Ordered by name.
    pub tags: Vec<ArticleTag>,
    pub image: Option<ObjectId>,
    pub published_at: UnixMicros,
    /// The account and its display name. Articles of the server itself have none.
    pub author: Option<(UserId, String)>,
}

pub trait NewsStore: Send + Sync {
    /// The newest articles first, and at the same time in the order of their
    /// ids.
    fn articles(&self, window: ListWindow) -> BoxFuture<'_, Result<Vec<Article>, StoreError>>;

    fn article(&self, id: ArticleId) -> BoxFuture<'_, Result<Option<Article>, StoreError>>;

    /// Adds an article without an author. `None` without any change if the
    /// picture was not uploaded for an article.
    fn publish<'a>(
        &'a self,
        text: &'a ArticleText,
    ) -> BoxFuture<'a, Result<Option<Article>, StoreError>>;

    /// Deletes an article and gives whether there was one. Its picture goes
    /// with the next cleanup of the objects, and its tags stay.
    fn delete_article(&self, id: ArticleId) -> BoxFuture<'_, Result<bool, StoreError>>;
}

/// A part of an article that an administrator writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArticleField {
    Title,
    Description,
    Content,
    Tags,
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishError {
    /// It is empty, too long or not usable.
    Invalid(ArticleField),
    /// The text shows a picture of this server. The cleanup does not see such
    /// a use and would remove the picture.
    OwnPicture(ArticleField),
    /// Perhaps only the answer got lost.
    Unavailable,
}

pub trait News: Send + Sync {
    fn articles(&self, window: ListWindow) -> BoxFuture<'_, Result<Vec<Article>, StoreError>>;

    fn article(&self, id: ArticleId) -> BoxFuture<'_, Result<Option<Article>, StoreError>>;

    fn publish(&self, text: ArticleText, by: Actor)
    -> BoxFuture<'_, Result<Article, PublishError>>;

    /// Deletes an article. Deleting it twice is fine.
    fn delete(&self, id: ArticleId, by: Actor) -> BoxFuture<'_, Result<(), StoreError>>;

    /// Keeps a picture for an article that is about to be published.
    fn upload_picture(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>>;
}

/// A server without articles, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoNews;

impl News for NoNews {
    fn articles(&self, _: ListWindow) -> BoxFuture<'_, Result<Vec<Article>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn article(&self, _: ArticleId) -> BoxFuture<'_, Result<Option<Article>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn publish(&self, _: ArticleText, _: Actor) -> BoxFuture<'_, Result<Article, PublishError>> {
        Box::pin(async { Err(PublishError::Unavailable) })
    }

    fn delete(&self, _: ArticleId, _: Actor) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn upload_picture(&self, _: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        Box::pin(async { Err(StoreError::Unavailable.into()) })
    }
}
