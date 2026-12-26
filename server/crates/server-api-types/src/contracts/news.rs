// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News articles, including only the author and tag relations loaded by the handlers.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::time::Timestamp;

/// An opaque article id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsParams {
    /// The nonempty article id.
    pub id: String,
}

impl NewsParams {
    /// Refuses a missing id before storage access.
    pub fn is_valid(&self) -> bool {
        !self.id.is_empty()
    }
}

/// The part of the list to return. The newest articles come first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsQuery {
    /// Decimal number of articles; defaults to 10, also when zero is supplied, and is at most 50.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub limit: Option<String>,
    /// Decimal number of articles to leave out; defaults to 0.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub skip: Option<String>,
}

impl NewsQuery {
    /// How many articles to leave out and to return. The server may return fewer.
    ///
    /// # Errors
    ///
    /// A supplied value is not an unsigned 32-bit decimal integer.
    pub fn window(&self) -> Result<(u32, u32), std::num::ParseIntError> {
        let skip = super::paging_integer(self.skip.as_deref().unwrap_or("0"))?;
        let limit = super::paging_integer(self.limit.as_deref().unwrap_or("10"))?;
        Ok((skip, if limit == 0 { 10 } else { limit }))
    }
}

/// Only the author's selected public fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NewsAuthor {
    /// Account id.
    pub id: String,
    /// Display name.
    pub display_name: String,
}

/// A news tag, distinct from catalog tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsTag {
    /// Tag id.
    pub id: String,
    /// Unique tag name.
    pub name: String,
}

/// Article scalar columns and the loaded author and tags. Null fields are always present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NewsArticle {
    /// Article id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Short description.
    pub description: String,
    /// Markdown content.
    pub content: String,
    /// Cover object id, or null.
    #[serde(deserialize_with = "super::required_nullable")]
    pub image_object_id: Option<String>,
    /// Publication time as a canonical UTC timestamp.
    pub published_at: Timestamp,
    /// Author foreign key, or null for an unowned system article.
    #[serde(deserialize_with = "super::required_nullable")]
    pub author_id: Option<String>,
    /// Selected author, or null.
    #[serde(deserialize_with = "super::required_nullable")]
    pub author: Option<NewsAuthor>,
    /// Loaded news tags.
    pub tags: Vec<NewsTag>,
}

/// Bare article array, including full content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsList(pub Vec<NewsArticle>);

/// A new article. Its author is the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NewsCreate {
    /// Title.
    pub title: String,
    /// Short description.
    pub description: String,
    /// Markdown content.
    pub content: String,
    /// Tag names; new ones are added.
    pub tags: Vec<String>,
    /// The id of an uploaded picture, or null.
    #[serde(deserialize_with = "super::required_nullable")]
    pub image_object_id: Option<String>,
}

/// An uploaded picture. It is shown once an article names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsImage {
    /// The id for the article.
    pub id: String,
}

/// The inherited deletion answer, even when the article did not exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsDeleted {
    /// Always true after attempting deletion.
    pub success: bool,
}
