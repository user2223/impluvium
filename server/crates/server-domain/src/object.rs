// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Object purposes and the byte policies enforced at publication.

use core::num::NonZeroU64;

const MIB: u64 = 1024 * 1024;
const IMAGE_BYTES: u64 = 10 * MIB;
const SCREENSHOT_BYTES: u64 = 32 * MIB;
const SAVE_REVISION_BYTES: u64 = 32 * MIB;
// This is the protocol manifest payload limit. A signed envelope has a separate budget.
const MANIFEST_PAYLOAD_BYTES: u64 = 536_870_912;

/// The generation of the active bytes and their metadata.
pub type ObjectGeneration = NonZeroU64;

/// The generation assigned on first publication.
pub const INITIAL_OBJECT_GENERATION: ObjectGeneration = NonZeroU64::MIN;

stored_values! {
    /// The audience of an object, subject to the associated resource's access policy.
    ObjectVisibility { Public => "public", Users => "users", Owner => "owner" }
}

stored_values! {
    /// The resource for which the object's bytes were published.
    ObjectPurpose {
        Avatar => "avatar",
        CompanyImage => "company_image",
        GameImage => "game_image",
        ArticleImage => "article_image",
        ServerLogo => "server_logo",
        Screenshot => "screenshot",
        SaveRevision => "save_revision",
        Manifest => "manifest",
    }
}

/// The format established by inspecting the bytes or generating a protocol document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectFormat {
    Jpeg,
    Png,
    Webp,
    OpaqueSave,
    ManifestV3Payload,
}

impl ObjectFormat {
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::OpaqueSave => "application/octet-stream",
            Self::ManifestV3Payload => "application/vnd.impluvium.manifest.v3+protobuf",
        }
    }
}

impl ObjectPurpose {
    /// Inclusive limit on actual bytes. Callers must also reject empty objects.
    /// Request and application limits may further restrict uploads.
    pub const fn max_bytes(self) -> u64 {
        match self {
            Self::Avatar
            | Self::CompanyImage
            | Self::GameImage
            | Self::ArticleImage
            | Self::ServerLogo => IMAGE_BYTES,
            Self::Screenshot => SCREENSHOT_BYTES,
            Self::SaveRevision => SAVE_REVISION_BYTES,
            Self::Manifest => MANIFEST_PAYLOAD_BYTES,
        }
    }

    /// Checks the byte count observed while consuming the stream.
    pub const fn allows_size(self, bytes: u64) -> bool {
        bytes > 0 && bytes <= self.max_bytes()
    }

    /// Checks the format after inspection. A request's declared MIME type is untrusted.
    pub const fn allows_format(self, format: ObjectFormat) -> bool {
        match self {
            Self::Avatar
            | Self::CompanyImage
            | Self::GameImage
            | Self::ArticleImage
            | Self::ServerLogo
            | Self::Screenshot => {
                matches!(
                    format,
                    ObjectFormat::Jpeg | ObjectFormat::Png | ObjectFormat::Webp
                )
            }
            Self::SaveRevision => matches!(format, ObjectFormat::OpaqueSave),
            Self::Manifest => matches!(format, ObjectFormat::ManifestV3Payload),
        }
    }

    /// An eligible replacement still requires current permission for every use of the object.
    pub const fn allows_replacement(self) -> bool {
        match self {
            Self::Avatar
            | Self::CompanyImage
            | Self::GameImage
            | Self::ArticleImage
            | Self::ServerLogo => true,
            Self::Screenshot | Self::SaveRevision | Self::Manifest => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_raster_screenshot_is_immutable() {
        assert!(ObjectPurpose::Screenshot.allows_format(ObjectFormat::Png));
        assert!(!ObjectPurpose::Screenshot.allows_replacement());
        assert!(ObjectPurpose::GameImage.allows_replacement());
    }

    #[test]
    fn saves_and_manifests_have_distinct_format_and_size_rules() {
        let save = ObjectPurpose::SaveRevision;
        let manifest = ObjectPurpose::Manifest;
        assert!(save.allows_format(ObjectFormat::OpaqueSave));
        assert!(!save.allows_format(ObjectFormat::Png));
        assert!(manifest.allows_format(ObjectFormat::ManifestV3Payload));
        assert!(!manifest.allows_format(ObjectFormat::OpaqueSave));
        assert!(!save.allows_replacement() && !manifest.allows_replacement());
        assert!(!save.allows_size(0));
        assert!(save.allows_size(32 * MIB));
        assert!(!save.allows_size(32 * MIB + 1));
        assert!(manifest.allows_size(536_870_912));
        assert!(!manifest.allows_size(536_870_913));
    }
}
