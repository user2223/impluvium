// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! News articles and their tags.

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::library::ListWindow;
use server_domain::ports::news::{Article, ArticleTag, ArticleText, NewsStore};
use server_domain::record_id::{ArticleId, NewsTagId, UserId};
use sqlx::PgExecutor;

use super::accounts::object;
use super::{failure, stored};
use crate::pool::Database;

/// One article, or a part of all of them.
async fn read(
    executor: impl PgExecutor<'_>,
    id: Option<ArticleId>,
    window: ListWindow,
) -> Result<Vec<Article>, StoreError> {
    let rows = sqlx::query!(
        r#"SELECT a.id::text AS "id!", a.title, a.description, a.content,
            a.image_object_id::text AS "image?",
            (extract(epoch FROM a.published_at) * 1000000)::bigint AS "published_at!",
            a.author_id::text AS "author?", u.display_name AS "author_name?",
            ARRAY(SELECT t.id::text FROM article_tag_links l JOIN news_tags t ON t.id = l.tag_id
                WHERE l.article_id = a.id ORDER BY t.name) AS "tag_ids!",
            ARRAY(SELECT t.name FROM article_tag_links l JOIN news_tags t ON t.id = l.tag_id
                WHERE l.article_id = a.id ORDER BY t.name) AS "tag_names!"
        FROM articles a LEFT JOIN users u ON u.id = a.author_id
        WHERE $1::text IS NULL OR a.id = $1::text::uuid
        ORDER BY a.published_at DESC, a.id
        OFFSET $2 LIMIT $3"#,
        id.map(|id| id.to_string()),
        i64::from(window.skip()),
        i64::from(window.take()),
    )
    .fetch_all(executor)
    .await
    .map_err(failure)?;
    rows.into_iter()
        .map(|row| {
            let author = row
                .author
                .map(|author| stored(UserId::parse(&author)))
                .transpose()?;
            let tags = row.tag_ids.iter().zip(row.tag_names);
            Ok(Article {
                id: stored(ArticleId::parse(&row.id))?,
                title: row.title,
                description: row.description,
                content: row.content,
                tags: tags
                    .map(|(id, name)| {
                        let id = stored(NewsTagId::parse(id))?;
                        Ok(ArticleTag { id, name })
                    })
                    .collect::<Result<_, StoreError>>()?,
                image: object(row.image)?,
                published_at: row.published_at,
                author: author.zip(row.author_name),
            })
        })
        .collect()
}

async fn one(executor: impl PgExecutor<'_>, id: ArticleId) -> Result<Option<Article>, StoreError> {
    let articles = read(executor, Some(id), ListWindow::new(0, 1)).await?;
    Ok(articles.into_iter().next())
}

impl NewsStore for Database {
    fn articles(&self, window: ListWindow) -> BoxFuture<'_, Result<Vec<Article>, StoreError>> {
        Box::pin(read(self.pool(), None, window))
    }

    fn article(&self, id: ArticleId) -> BoxFuture<'_, Result<Option<Article>, StoreError>> {
        Box::pin(one(self.pool(), id))
    }

    fn publish<'a>(
        &'a self,
        text: &'a ArticleText,
    ) -> BoxFuture<'a, Result<Option<Article>, StoreError>> {
        Box::pin(async move {
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            let id = sqlx::query_scalar!(
                r#"INSERT INTO articles (id, title, description, content, image_object_id)
                SELECT gen_random_uuid(), $1, $2, $3, $4::text::uuid
                WHERE $4::text IS NULL OR EXISTS (
                    SELECT 1 FROM stored_objects
                    WHERE id = $4::text::uuid AND purpose = 'article_image'
                )
                RETURNING id::text AS "id!""#,
                text.title,
                text.description,
                text.content,
                text.image.map(|image| image.to_string()),
            )
            .fetch_optional(&mut *connection)
            .await
            .map_err(failure)?;
            let Some(id) = id else {
                return Ok(None);
            };
            // In one order, so that two articles with the same new tags do not
            // wait for each other.
            sqlx::query!(
                "INSERT INTO news_tags (id, name)
                SELECT gen_random_uuid(), name FROM unnest($1::text[]) AS tag (name)
                GROUP BY name ORDER BY name
                ON CONFLICT (name) DO NOTHING",
                text.tags.as_slice(),
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            sqlx::query!(
                "INSERT INTO article_tag_links (article_id, tag_id)
                SELECT $1::text::uuid, id FROM news_tags WHERE name = ANY ($2::text[])",
                id,
                text.tags.as_slice(),
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            let article = one(&mut *connection, stored(ArticleId::parse(&id))?).await?;
            transaction.commit().await?;
            Ok(article)
        })
    }

    fn delete_article(&self, id: ArticleId) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async move {
            let id = id.to_string();
            let mut transaction = self.begin_write().await?;
            let connection = &mut *transaction.transaction;
            sqlx::query!(
                "DELETE FROM article_tag_links WHERE article_id = $1::text::uuid",
                id
            )
            .execute(&mut *connection)
            .await
            .map_err(failure)?;
            let deleted = sqlx::query!("DELETE FROM articles WHERE id = $1::text::uuid", id)
                .execute(&mut *connection)
                .await
                .map_err(failure)?;
            transaction.commit().await?;
            Ok(deleted.rows_affected() == 1)
        })
    }
}
