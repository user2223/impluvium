// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Object purposes and the byte policies enforced at publication.

const MIB: u64 = 1024 * 1024;
const IMAGE_BYTES: u64 = 10 * MIB;
const SCREENSHOT_BYTES: u64 = 32 * MIB;
const SAVE_REVISION_BYTES: u64 = 32 * MIB;
// This is the protocol manifest payload limit. A signed envelope has a separate budget.
const MANIFEST_PAYLOAD_BYTES: u64 = 536_870_912;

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
    /// How many leading bytes [`of_image`](Self::of_image) needs.
    pub const SIGNATURE_BYTES: usize = 12;

    /// Recognizes an image by its first bytes.
    pub fn of_image(start: &[u8]) -> Option<Self> {
        if start.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Self::Jpeg)
        } else if start.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if start.starts_with(b"RIFF") && start.get(8..12) == Some(b"WEBP") {
            Some(Self::Webp)
        } else {
            None
        }
    }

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

    /// The format of an object with this purpose that starts with these bytes.
    /// Saves are opaque, and manifests come only from the server itself.
    pub fn format_of(self, start: &[u8]) -> Option<ObjectFormat> {
        match self {
            Self::SaveRevision => Some(ObjectFormat::OpaqueSave),
            Self::Manifest => Some(ObjectFormat::ManifestV3Payload),
            _ => ObjectFormat::of_image(start),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_bytes_decide_the_format_of_an_image() {
        let webp = b"RIFF\x00\x01\x00\x00WEBPVP8 ";
        let cases: [(&[u8], Option<ObjectFormat>); 7] = [
            (b"\xff\xd8\xff\xe0", Some(ObjectFormat::Jpeg)),
            (b"\x89PNG\r\n\x1a\n\0\0\0\r", Some(ObjectFormat::Png)),
            (webp, Some(ObjectFormat::Webp)),
            (&webp[..11], None),
            (b"RIFF\x00\x01\x00\x00WAVEfmt ", None),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\">", None),
            (b"", None),
        ];
        for (start, format) in cases {
            assert_eq!(ObjectPurpose::Screenshot.format_of(start), format);
            assert_eq!(ObjectPurpose::Avatar.format_of(start), format);
        }
        assert_eq!(
            ObjectPurpose::SaveRevision.format_of(webp),
            Some(ObjectFormat::OpaqueSave)
        );
    }

    #[test]
    fn saves_and_manifests_have_distinct_format_and_size_rules() {
        let save = ObjectPurpose::SaveRevision;
        let manifest = ObjectPurpose::Manifest;
        assert!(save.allows_format(ObjectFormat::OpaqueSave));
        assert!(!save.allows_format(ObjectFormat::Png));
        assert!(manifest.allows_format(ObjectFormat::ManifestV3Payload));
        assert!(!manifest.allows_format(ObjectFormat::OpaqueSave));
        assert!(!save.allows_size(0));
        assert!(save.allows_size(32 * MIB));
        assert!(!save.allows_size(32 * MIB + 1));
        assert!(manifest.allows_size(536_870_912));
        assert!(!manifest.allows_size(536_870_913));
    }
}
