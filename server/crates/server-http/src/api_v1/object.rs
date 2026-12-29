// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET` and `HEAD /api/v1/object/{id}`: the pictures of the server.
//!
//! The logo that the server shows is for everybody, because the sign-in page has it. Another logo,
//! perhaps one that is not saved yet, is for whoever sets it. The picture of an article is for
//! callers with `object:read`. The picture of a game is for those of them who may see a game that
//! has it, and for whoever edits games. Nothing else is available here: saves and manifests have
//! their own ways.
//!
//! A missing right looks like a missing object. The right is also checked before a 304, so that a
//! browser cannot show its copy after the session has ended. That is why the answer is
//! `private, no-cache`: the bytes of an object never change, but who may see them does.
//!
//! The file is opened only for its bytes: a page of the store asks again for every picture on it,
//! and nearly all of the answers are a 304. A picture is sent in parts, so that a slow connection
//! holds no more than one of them in memory. Everybody who loads the logo shares one copy, so
//! strangers cannot keep files open with it.

use std::sync::Arc;

use axum::body::Bytes;
use axum::http::HeaderValue;
use server_api_types::ErrorCode;
use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::policy::Right;
use server_domain::ports::StoreError;
use server_domain::ports::catalog::Viewer;
use server_domain::ports::instance::Instance;
use server_domain::ports::library::ObjectMetadata;
use server_domain::ports::objects::{FoundObject, ObjectContent, ObjectError, ObjectStore};
use server_domain::principal::Principal;
use server_domain::record_id::ObjectId;
use tokio::sync::Mutex;

use super::{limits, public};
use crate::error::HttpError;
use crate::registry::typed::{
    ConditionalHeaders, Context, Id, NoCookies, Nothing, ObjectHeaders, ObjectReply, PathInput,
    bind,
};
use crate::registry::{Csrf, Method, Route};

struct Pictures {
    objects: Arc<dyn ObjectStore>,
    instance: Arc<dyn Instance>,
    /// The logo that was read last.
    logo: Mutex<Option<(ObjectId, Bytes)>>,
}

impl Pictures {
    /// Whether the server shows this as its logo right now.
    async fn is_logo(&self, object: &ObjectMetadata) -> Result<bool, StoreError> {
        let kind = (object.purpose, object.visibility);
        if kind != (ObjectPurpose::ServerLogo, ObjectVisibility::Public) {
            return Ok(false);
        }
        Ok(self.instance.settings().await?.logo == Some(object.id))
    }

    async fn read_logo(&self, content: Box<dyn ObjectContent>) -> Result<Bytes, ObjectError> {
        let id = content.metadata().id;
        let mut logo = self.logo.lock().await;
        if let Some((known, bytes)) = &*logo
            && *known == id
        {
            return Ok(bytes.clone());
        }
        let bytes = read(content).await?;
        *logo = Some((id, bytes.clone()));
        Ok(bytes)
    }
}

crate::endpoint! {
    GetObjectId {
        state: Arc<Pictures>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ConditionalHeaders,
        cookies: NoCookies,
        reply: ObjectReply,
        method: Method::Get,
        path: "/api/v1/object/{id}",
        policy: public(
            "the sign-in page shows the logo; the handler checks the right for every other picture",
        ),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

fn may_see(found: &FoundObject, principal: &Principal) -> bool {
    let has = |right| {
        let right = Right::new(right).expect("the right is valid");
        principal.rights().contains(right)
    };
    let object = &found.metadata;
    match (object.purpose, object.visibility) {
        (ObjectPurpose::ServerLogo, ObjectVisibility::Public) => has("settings:update"),
        (ObjectPurpose::ArticleImage, ObjectVisibility::Public | ObjectVisibility::Users) => {
            has("object:read")
        }
        (ObjectPurpose::GameImage, ObjectVisibility::Public | ObjectVisibility::Users) => {
            found.in_visible_game && has("object:read") || has("game:update")
        }
        _ => false,
    }
}

fn is_known(header: Option<&HeaderValue>, etag: &str) -> bool {
    header
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .map(str::trim)
                .any(|known| known == "*" || known.strip_prefix("W/").unwrap_or(known) == etag)
        })
}

async fn read(mut content: Box<dyn ObjectContent>) -> Result<Bytes, ObjectError> {
    let size = usize::try_from(content.metadata().size).map_err(|_| ObjectError::Storage)?;
    let mut bytes = Vec::with_capacity(size);
    while let Some(part) = content.next().await? {
        bytes.extend_from_slice(&part);
    }
    Ok(bytes.into())
}

async fn get_object(
    context: Context<GetObjectId>,
    id: String,
    (): (),
    (): (),
) -> Result<ObjectReply, HttpError> {
    let missing = || HttpError::new(ErrorCode::NotFound);
    let not_ready = |_: ObjectError| HttpError::new(ErrorCode::NotReady);
    let pictures = context.state;
    let principal = context.principal.principal();
    let id = ObjectId::parse(&id).ok_or_else(missing)?;
    let found = pictures.objects.find(id, Viewer::of(principal)).await;
    let found = found.map_err(|error| not_ready(error.into()))?;
    let found = found.ok_or_else(missing)?;
    let object = &found.metadata;
    let is_logo = pictures.is_logo(object).await;
    let is_logo = is_logo.map_err(|error| not_ready(error.into()))?;
    if !is_logo && !may_see(&found, principal) {
        return Err(missing());
    }
    let digest: String = object
        .sha256
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let etag = format!("\"{digest}\"");
    let value = |text: &str| {
        HeaderValue::from_str(text).map_err(|_| HttpError::new(ErrorCode::InternalError))
    };
    let headers = ObjectHeaders {
        content_type: value(&object.media_type)?,
        etag: value(&etag)?,
        cache_control: HeaderValue::from_static("private, no-cache"),
    };
    let content_length = object.size;
    if is_known(context.headers.if_none_match.as_ref(), &etag) {
        return Ok(ObjectReply::NotModified {
            content_length,
            headers,
        });
    }
    if let Some(request) = context.headers.head {
        return Ok(ObjectReply::Head {
            request,
            content_length,
            headers,
        });
    }
    let content = match pictures.objects.open(id).await {
        // The nightly cleanup reports a lost file.
        Ok(None) | Err(ObjectError::Storage) => return Err(missing()),
        Ok(Some(content)) => content,
        Err(error) => return Err(not_ready(error)),
    };
    if !is_logo {
        return Ok(ObjectReply::Streamed(content, headers));
    }
    let bytes = pictures.read_logo(content).await;
    Ok(ObjectReply::Downloaded(bytes.map_err(not_ready)?, headers))
}

pub(super) fn routes(objects: &Arc<dyn ObjectStore>, instance: &Arc<dyn Instance>) -> Vec<Route> {
    let pictures = Pictures {
        objects: Arc::clone(objects),
        instance: Arc::clone(instance),
        logo: Mutex::default(),
    };
    vec![bind::<GetObjectId>(Arc::new(pictures), get_object).expect("the route is valid")]
}
