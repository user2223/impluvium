// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News articles, including only the author and tag relations loaded by the handlers.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::admin_game::AdminUploadFile;
use crate::enums::SortOrder;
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

/// Shared public and administration list query. Tags are repeated query values, not CSV.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsQuery {
    /// Decimal item limit; defaults to 10, including when zero is supplied.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub limit: Option<String>,
    /// Decimal offset; defaults to 0.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub skip: Option<String>,
    /// Publication order; defaults to descending.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub order: Option<SortOrder>,
    /// Match any named tag; an empty array equals absence.
    #[serde(
        default,
        skip_serializing_if = "no_tags",
        deserialize_with = "nonempty_tags"
    )]
    #[ts(optional)]
    pub tags: Option<Vec<String>>,
    /// Full-text search of title, description and content.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub search: Option<String>,
}

fn no_tags(tags: &Option<Vec<String>>) -> bool {
    tags.as_ref().is_none_or(Vec::is_empty)
}

fn nonempty_tags<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let tags = Vec::<String>::deserialize(deserializer)?;
    Ok((!tags.is_empty()).then_some(tags))
}

impl NewsQuery {
    /// Parses ASCII decimal paging without the inherited parseInt truncation or negative take.
    /// Keeps the inherited zero-limit fallback and adds no page cap.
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

/// Multipart descriptor, never JSON. Text parts use the last value of each named field.
/// File names are arbitrary; use the first file with a nonempty filename, ignore later files.
/// No cover is required. Total multipart bytes, including framing, are limited to 32 MiB.
#[derive(Debug, Clone, PartialEq, Eq, TS)]
pub struct NewsCreateForm {
    /// Required title, including an empty string.
    pub title: String,
    /// Required short description, including an empty string.
    pub description: String,
    /// Required Markdown content, including an empty string.
    pub content: String,
    /// JSON-encoded array of tag names; omitted means the text "[]".
    #[ts(optional)]
    pub tags: Option<String>,
    /// File parts in wire order.
    pub files: Vec<AdminUploadFile>,
}

/// The inherited deletion answer, even when the article did not exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct NewsDeleted {
    /// Always true after attempting deletion.
    pub success: bool,
}
