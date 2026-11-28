// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Request extractors that fail with the web error shape.
//!
//! They wrap the framework extractors and replace their rejection by an
//! [`HttpError`] with a fixed code. The rejection text of the framework is
//! dropped because it can quote the input.

use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request};
use axum::http::request::Parts;
use axum::response::IntoResponse;
use serde::de::{DeserializeOwned, IntoDeserializer, Visitor, value};
use serde::{Deserializer, forward_to_deserialize_any};
use server_api_types::ErrorCode;

use crate::error::HttpError;

/// A JSON request body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiJson<T>(pub T);

impl<T, S> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        match axum::Json::<T>::from_request(request, state).await {
            Ok(axum::Json(value)) => Ok(Self(value)),
            Err(rejection) => {
                let code = match rejection.into_response().status().as_u16() {
                    413 => ErrorCode::PayloadTooLarge,
                    415 => ErrorCode::UnsupportedMediaType,
                    400 | 422 => ErrorCode::InvalidJsonBody,
                    500..=599 => ErrorCode::InternalError,
                    _ => ErrorCode::BadRequest,
                };
                Err(HttpError::new(code))
            }
        }
    }
}

/// The query string, deserialised into `T`. Scalar fields reject duplicate
/// keys; sequence fields accept repeated keys, preserving order. A single empty
/// value represents an empty sequence; empty members of longer sequences remain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiQuery<T>(pub T);

impl<T, S> FromRequestParts<S> for ApiQuery<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(pairs) = Query::<Vec<(String, String)>>::from_request_parts(parts, state)
            .await
            .map_err(|_| HttpError::new(ErrorCode::InvalidQuery))?;
        deserialize_pairs(pairs)
            .map(Self)
            .map_err(|_| HttpError::new(ErrorCode::InvalidQuery))
    }
}

fn deserialize_pairs<T: DeserializeOwned>(pairs: Vec<(String, String)>) -> Result<T, value::Error> {
    let mut grouped = std::collections::BTreeMap::<String, Vec<String>>::new();
    for (name, value) in pairs {
        grouped.entry(name).or_default().push(value);
    }
    T::deserialize(value::MapDeserializer::<_, value::Error>::new(
        grouped
            .into_iter()
            .map(|(name, values)| (name, QueryValues(values))),
    ))
}

/// Decodes bounded URL-encoded bytes without URI parsing or lossy UTF-8 conversion.
pub(crate) fn decode_form<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, HttpError> {
    fn component(bytes: &[u8]) -> Result<String, HttpError> {
        fn hex(byte: u8) -> Option<u8> {
            match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            }
        }

        let mut decoded = Vec::with_capacity(bytes.len());
        let mut remaining = bytes;
        while let Some((&byte, rest)) = remaining.split_first() {
            remaining = rest;
            decoded.push(match byte {
                b'+' => b' ',
                b'%' => match remaining {
                    [high, low, rest @ ..] => match (hex(*high), hex(*low)) {
                        (Some(high), Some(low)) => {
                            remaining = rest;
                            (high << 4) | low
                        }
                        _ => b'%',
                    },
                    _ => b'%',
                },
                byte => byte,
            });
        }
        String::from_utf8(decoded).map_err(|_| HttpError::new(ErrorCode::BadRequest))
    }

    let mut pairs = Vec::new();
    for field in bytes
        .split(|byte| *byte == b'&')
        .filter(|field| !field.is_empty())
    {
        let separator = field.iter().position(|byte| *byte == b'=');
        let (name, value) = match separator {
            Some(index) => (&field[..index], &field[index + 1..]),
            None => (field, &[][..]),
        };
        pairs.push((component(name)?, component(value)?));
    }
    deserialize_pairs(pairs).map_err(|_| HttpError::new(ErrorCode::BadRequest))
}

/// The path parameters, deserialised into `T`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiPath<T>(pub T);

impl<T, S> FromRequestParts<S> for ApiPath<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Path::<T>::from_request_parts(parts, state)
            .await
            .map(|Path(value)| Self(value))
            .map_err(|rejection| {
                // A missing parameter, a wrong parameter count or a type that
                // cannot come from a path means the route and its handler
                // disagree, which is a server fault; the framework answers
                // those with a 5xx status. Parse failures are the client's.
                let code = if rejection.into_response().status().is_server_error() {
                    ErrorCode::InternalError
                } else {
                    ErrorCode::InvalidPathParam
                };
                HttpError::new(code)
            })
    }
}

// A query value can be read as one scalar or as a sequence of repeated keys.
// A scalar field still rejects duplicate keys; a sequence accepts a singleton.
struct QueryValues(Vec<String>);

impl QueryValues {
    fn scalar(mut self) -> Result<String, value::Error> {
        if self.0.len() != 1 {
            return Err(serde::de::Error::custom("duplicate scalar query field"));
        }
        Ok(self.0.remove(0))
    }
}

impl<'de> IntoDeserializer<'de, value::Error> for QueryValues {
    type Deserializer = Self;
    fn into_deserializer(self) -> Self {
        self
    }
}

macro_rules! query_number {
    ($($method:ident => $visit:ident: $ty:ty),* $(,)?) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            let parsed = self.scalar()?.parse::<$ty>().map_err(serde::de::Error::custom)?;
            visitor.$visit(parsed)
        })*
    };
}

impl<'de> Deserializer<'de> for QueryValues {
    type Error = value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_string(self.scalar()?)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_some(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        // An empty repeated-key field represents no filter. Empty members of a
        // longer sequence remain values, and commas are never split.
        let values = if self.0.len() == 1 && self.0[0].is_empty() {
            Vec::new()
        } else {
            self.0
        };
        visitor.visit_seq(value::SeqDeserializer::new(values.into_iter()))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        value::StringDeserializer::<value::Error>::new(self.scalar()?)
            .deserialize_enum(name, variants, visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    query_number! {
        deserialize_bool => visit_bool: bool,
        deserialize_i8 => visit_i8: i8, deserialize_i16 => visit_i16: i16,
        deserialize_i32 => visit_i32: i32, deserialize_i64 => visit_i64: i64,
        deserialize_i128 => visit_i128: i128, deserialize_u8 => visit_u8: u8,
        deserialize_u16 => visit_u16: u16, deserialize_u32 => visit_u32: u32,
        deserialize_u64 => visit_u64: u64, deserialize_u128 => visit_u128: u128,
        deserialize_f32 => visit_f32: f32, deserialize_f64 => visit_f64: f64,
    }

    forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct tuple tuple_struct map
        struct identifier
    }
}
