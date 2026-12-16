// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{fmt, str::FromStr};

use impluvium_platform::tree::{EntryName, ObjectId};
use impluvium_protocol::{hash::Algorithm, path};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, de::DeserializeOwned};

use crate::{Error, Result};

pub(crate) const FORMAT: u32 = 1;

#[derive(Deserialize)]
struct Version {
    format: u32,
}

pub(crate) fn version(bytes: &[u8]) -> Result<()> {
    let Version { format } = decode(bytes)?;
    if format != FORMAT {
        return Err(Error::UnsupportedFormat(format));
    }
    Ok(())
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| Error::InvalidMetadata("invalid JSON record"))
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| Error::InvalidMetadata("cannot encode JSON record"))
}

pub(crate) fn parse_decimal<T: FromStr>(value: &str) -> Option<T> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

macro_rules! decimal_type {
    ($name:ident, $integer:ty) => {
        #[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
        pub struct $name(pub $integer);

        impl Serialize for $name {
            fn serialize<S: Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                serializer.collect_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                parse_decimal(&value).map(Self).ok_or_else(|| {
                    de::Error::custom("expected a canonical unsigned decimal string")
                })
            }
        }
    };
}

decimal_type!(Counter, u64);
decimal_type!(ObjectNumber, u128);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectIdentity {
    pub volume: Counter,
    pub object: ObjectNumber,
}

impl From<ObjectId> for ObjectIdentity {
    fn from(id: ObjectId) -> Self {
        Self {
            volume: Counter(id.volume),
            object: ObjectNumber(id.object),
        }
    }
}

impl From<ObjectIdentity> for ObjectId {
    fn from(id: ObjectIdentity) -> Self {
        Self {
            volume: id.volume.0,
            object: id.object.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Digest(pub [u8; 32]);

impl Digest {
    pub fn sha256(bytes: &[u8]) -> Self {
        Self(Algorithm::Sha256.digest(bytes))
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let mut bytes = [0; 32];
        if value.len() != bytes.len() * 2
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(de::Error::custom(
                "expected 64 lowercase hexadecimal digits",
            ));
        }
        for (byte, digits) in bytes.iter_mut().zip(value.as_bytes().as_chunks::<2>().0) {
            let pair = std::str::from_utf8(digits).map_err(de::Error::custom)?;
            *byte = u8::from_str_radix(pair, 16).map_err(de::Error::custom)?;
        }
        Ok(Self(bytes))
    }
}

/// A portable metadata key. Its canonical spelling also serves as a path component.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Identifier(String);

impl Identifier {
    pub fn new(value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(Error::InvalidMetadata("invalid identifier"));
        }
        path::validate_windows_component(&value, "")?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn entry_name(&self) -> Result<EntryName> {
        Ok(EntryName::new(self.as_str())?)
    }
}

impl TryFrom<String> for Identifier {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl From<Identifier> for String {
    fn from(value: Identifier) -> Self {
        value.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RelativePath(String);

impl RelativePath {
    pub fn new(value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        path::validate_base(&value, "")?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn digest(&self) -> Digest {
        Digest::sha256(self.0.as_bytes())
    }
}

impl TryFrom<String> for RelativePath {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl From<RelativePath> for String {
    fn from(value: RelativePath) -> Self {
        value.0
    }
}
