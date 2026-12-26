// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET /api/v1/news` and `GET /api/v1/news/{id}`: the articles for everybody with `news:read`.
//! The store window of the desktop client has no such right and does not show any news.

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::news::{NewsArticle, NewsAuthor, NewsList, NewsQuery, NewsTag};
use server_domain::ports::library::ListWindow;
use server_domain::ports::news::{Article, News};
use server_domain::record_id::ArticleId;

use super::admin_auth::time;
use super::{account_right, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    Context, Id, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, QueryInput, bind,
};
use crate::registry::{Csrf, Method, ParamType, Route};

crate::endpoint! {
    GetNews {
        state: Arc<dyn News>,
        params: Nothing,
        query: QueryInput<NewsQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsList>,
        method: Method::Get,
        path: "/api/v1/news",
        policy: account_right("news:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [scalar("limit", ParamType::String), scalar("skip", ParamType::String)],
    }
}

crate::endpoint! {
    GetNewsId {
        state: Arc<dyn News>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsArticle>,
        method: Method::Get,
        path: "/api/v1/news/{id}",
        policy: account_right("news:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn shown(article: Article) -> NewsArticle {
    let author = article.author.map(|(id, display_name)| NewsAuthor {
        id: id.to_string(),
        display_name,
    });
    NewsArticle {
        id: article.id.to_string(),
        title: article.title,
        description: article.description,
        content: article.content,
        image_object_id: article.image.map(|image| image.to_string()),
        published_at: time(article.published_at),
        author_id: author.as_ref().map(|author| author.id.clone()),
        author,
        tags: article
            .tags
            .into_iter()
            .map(|tag| NewsTag {
                id: tag.id.to_string(),
                name: tag.name,
            })
            .collect(),
    }
}

async fn list(
    context: Context<GetNews>,
    (): (),
    query: NewsQuery,
    (): (),
) -> Result<JsonReply<NewsList>, HttpError> {
    let window = query.window();
    let (skip, take) = window.map_err(|_| HttpError::new(ErrorCode::InvalidQuery))?;
    let articles = context.state.articles(ListWindow::new(skip, take)).await;
    let articles = articles.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(NewsList(
        articles.into_iter().map(shown).collect(),
    )))
}

async fn one(
    context: Context<GetNewsId>,
    id: String,
    (): (),
    (): (),
) -> Result<JsonReply<NewsArticle>, HttpError> {
    let missing = || HttpError::new(ErrorCode::NotFound);
    let id = ArticleId::parse(&id).ok_or_else(missing)?;
    let article = context.state.article(id).await;
    let article = article.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    article
        .map(|article| JsonReply(shown(article)))
        .ok_or_else(missing)
}

pub(super) fn routes(news: &Arc<dyn News>) -> Vec<Route> {
    vec![
        bind::<GetNews>(Arc::clone(news), list).expect("the route is valid"),
        bind::<GetNewsId>(Arc::clone(news), one).expect("the route is valid"),
    ]
}
