// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the server shows of itself: its name, its logo and its address.

use super::StoreError;
use super::accounts::Actor;
use super::objects::ObjectError;
use crate::credential::BoxFuture;
use crate::record_id::ObjectId;

/// The settings that are not only for administrators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceSettings {
    pub name: String,
    pub logo: Option<ObjectId>,
    pub show_game_panel_text_decoration: bool,
}

/// The name and the logo of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appearance {
    pub name: String,
    /// `None` shows the logo of the product.
    pub logo: Option<ObjectId>,
}

pub trait InstanceStore: Send + Sync {
    fn settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>>;

    /// Sets the name and the logo together. `false` without any change if the
    /// logo was not uploaded as one. A logo that is not used any more goes with
    /// the next cleanup of the objects.
    fn set_appearance<'a>(
        &'a self,
        appearance: &'a Appearance,
    ) -> BoxFuture<'a, Result<bool, StoreError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceError {
    InvalidName,
    /// Nothing was uploaded as a logo under this id.
    UnknownLogo,
    /// Perhaps only the answer got lost.
    Unavailable,
}

pub trait Instance: Send + Sync {
    /// The address under which browsers must open the server.
    fn external_address(&self) -> &str;

    fn settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>>;

    fn set_appearance(
        &self,
        appearance: Appearance,
        by: Actor,
    ) -> BoxFuture<'_, Result<(), AppearanceError>>;

    /// Keeps a picture that can become the logo. Only administrators see it
    /// before [`set_appearance`](Self::set_appearance) names it.
    fn upload_logo(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>>;
}

/// A server without a database, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoInstance;

impl Instance for NoInstance {
    fn external_address(&self) -> &str {
        ""
    }

    fn settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn set_appearance(
        &self,
        _: Appearance,
        _: Actor,
    ) -> BoxFuture<'_, Result<(), AppearanceError>> {
        Box::pin(async { Err(AppearanceError::Unavailable) })
    }

    fn upload_logo(&self, _: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        Box::pin(async { Err(StoreError::Unavailable.into()) })
    }
}
