// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Identifiers of stored records. Each record type has its own identifier
//! type, so a game id cannot be passed where a version id is expected.

use core::fmt;

const HYPHENS: [usize; 4] = [8, 13, 18, 23];
const TEXT_LENGTH: usize = 36;

/// Reads the hyphenated form of a UUID, in either letter case.
fn parse_uuid(text: &str) -> Option<u128> {
    if text.len() != TEXT_LENGTH {
        return None;
    }
    let mut value = 0;
    for (index, byte) in text.bytes().enumerate() {
        if HYPHENS.contains(&index) {
            if byte != b'-' {
                return None;
            }
        } else {
            value = (value << 4) | u128::from(char::from(byte).to_digit(16)?);
        }
    }
    Some(value)
}

fn write_uuid(value: u128, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(
        formatter,
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        value >> 96,
        (value >> 80) & 0xffff,
        (value >> 64) & 0xffff,
        (value >> 48) & 0xffff,
        value & 0xffff_ffff_ffff,
    )
}

macro_rules! record_ids {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {
        $(
            $(#[$meta])*
            #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
            pub struct $name(u128);

            impl $name {
                /// Reads the hyphenated UUID text, in either letter case.
                pub fn parse(text: &str) -> Option<Self> {
                    parse_uuid(text).map(Self)
                }
            }

            /// The canonical lowercase text.
            impl fmt::Display for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write_uuid(self.0, formatter)
                }
            }

            impl fmt::Debug for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write!(formatter, "{}({self})", stringify!($name))
                }
            }
        )+
    };
}

record_ids! {
    /// A library source.
    LibrarySourceId,
    /// A game.
    GameId,
    /// A version of a game.
    VersionId,
    /// A stored object.
    ObjectId,
    /// A company.
    CompanyId,
    /// A collection of games of one account.
    CollectionId,
    /// A game tag.
    TagId,
    /// An age rating of a game.
    AgeRatingId,
    /// A user account.
    UserId,
    /// A background job.
    JobId,
    /// An invitation, or a link for a new password.
    InvitationId,
    /// A news article.
    ArticleId,
    /// A tag of news articles.
    NewsTagId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_form_round_trips_in_lower_case() {
        let text = "0123abcd-ef01-4234-8567-89abcdef0000";
        for spelling in [text.to_owned(), text.to_uppercase()] {
            let id = GameId::parse(&spelling).expect("a hyphenated UUID");
            assert_eq!(id.to_string(), text);
        }
        for text in [
            "00000000-0000-0000-0000-000000000000",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
        ] {
            assert_eq!(GameId::parse(text).expect("a UUID").to_string(), text);
        }
    }

    #[test]
    fn other_spellings_are_refused() {
        for text in [
            "",
            "0123abcdef014234856789abcdef0000",
            "0123abcd-ef01-4234-8567-89abcdef000",
            "0123abcd-ef01-4234-8567-89abcdef00000",
            "0123abcdef-01-4234-8567-89abcdef0000",
            "g123abcd-ef01-4234-8567-89abcdef0000",
            "{123abcd-ef01-4234-8567-89abcdef000}",
            "+123abcd-ef01-4234-8567-89abcdef0000",
        ] {
            assert_eq!(GameId::parse(text), None, "{text}");
        }
    }
}
