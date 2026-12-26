// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/news`: writing and deleting articles. Like the logo, the picture of an article is
//! uploaded first, and the article then names it.

use std::sync::Arc;

use server_api_types::contracts::news::{NewsArticle, NewsCreate, NewsDeleted, NewsImage};
use server_api_types::contracts::object::BinaryUpload;
use server_api_types::{ErrorCode, FieldError};
use server_domain::object::ObjectPurpose;
use server_domain::ports::news::{ArticleField, ArticleText, News, PublishError};
use server_domain::record_id::{ArticleId, ObjectId};

use super::admin_auth::actor;
use super::admin_settings::refused_picture;
use super::news::shown;
use super::{LARGE_JSON_BODY_LIMIT, admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    BinaryBody, ClientAddress, Context, Id, JsonBody, JsonReply, NoCookies, NoHeaders, Nothing,
    PathInput, bind,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    PostAdminNews {
        state: Arc<dyn News>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<NewsCreate>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<NewsArticle>,
        method: Method::Post,
        path: "/api/v1/admin/news",
        policy: admin_system("news:create"),
        limits: limits(LARGE_JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminNewsImage {
        state: Arc<dyn News>,
        params: Nothing,
        query: Nothing,
        body: BinaryBody,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewsImage>,
        method: Method::Post,
        path: "/api/v1/admin/news/image",
        policy: admin_system("news:create"),
        limits: limits(ObjectPurpose::ArticleImage.max_bytes()),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminNewsId {
        state: Arc<dyn News>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<NewsDeleted>,
        method: Method::Delete,
        path: "/api/v1/admin/news/{id}",
        policy: admin_system("news:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

fn refused(field: ArticleField, code: &str) -> HttpError {
    let field = match field {
        ArticleField::Title => "title",
        ArticleField::Description => "description",
        ArticleField::Content => "content",
        ArticleField::Tags => "tags",
        ArticleField::Image => "imageObjectId",
    };
    let field = FieldError::new(field, code);
    HttpError::with_fields(ErrorCode::InvalidRequestBody, vec![field])
}

async fn publish(
    context: Context<PostAdminNews>,
    (): (),
    (): (),
    body: NewsCreate,
) -> Result<JsonReply<NewsArticle>, HttpError> {
    let image = body
        .image_object_id
        .map(|id| ObjectId::parse(&id).ok_or_else(|| refused(ArticleField::Image, "invalid")))
        .transpose()?;
    let text = ArticleText {
        title: body.title,
        description: body.description,
        content: body.content,
        tags: body.tags,
        image,
    };
    let by = actor(context.principal.principal(), context.headers);
    match context.state.publish(text, by).await {
        Ok(article) => Ok(JsonReply(shown(article))),
        Err(error) => Err(match error {
            PublishError::Invalid(field) => refused(field, "invalid"),
            PublishError::OwnPicture(field) => refused(field, "own_picture"),
            PublishError::Unavailable => HttpError::new(ErrorCode::NotReady),
        }),
    }
}

async fn upload_picture(
    context: Context<PostAdminNewsImage>,
    (): (),
    (): (),
    body: BinaryUpload,
) -> Result<JsonReply<NewsImage>, HttpError> {
    let picture = context.state.upload_picture(body.bytes).await;
    picture
        .map(|id| JsonReply(NewsImage { id: id.to_string() }))
        .map_err(refused_picture)
}

async fn delete(
    context: Context<DeleteAdminNewsId>,
    id: String,
    (): (),
    (): (),
) -> Result<JsonReply<NewsDeleted>, HttpError> {
    // What no article can be called is as good as deleted.
    if let Some(id) = ArticleId::parse(&id) {
        let by = actor(context.principal.principal(), context.headers);
        let deleted = context.state.delete(id, by).await;
        deleted.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    }
    Ok(JsonReply(NewsDeleted { success: true }))
}

pub(super) fn routes(news: &Arc<dyn News>) -> Vec<Route> {
    vec![
        bind::<PostAdminNews>(Arc::clone(news), publish).expect("the route is valid"),
        bind::<PostAdminNewsImage>(Arc::clone(news), upload_picture).expect("the route is valid"),
        bind::<DeleteAdminNewsId>(Arc::clone(news), delete).expect("the route is valid"),
    ]
}
