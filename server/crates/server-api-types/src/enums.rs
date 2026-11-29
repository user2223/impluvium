// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! String enums that serde and TypeScript agree on.
//!
//! `api_enums!` declares the Rust enums and their lists of variants from one
//! variant list. serde fixes the wire values (renames included); the
//! TypeScript union is derived from the same attributes, and the export adds a
//! runtime constant array of the wire values for the UI (see
//! [`crate::export`]). Every enum declared in `api_enums!` is in the runtime list.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The wire values and name of an enum, for the runtime constants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeEnum {
    /// The Rust and TypeScript type name.
    pub name: &'static str,
    /// The serde wire values in declaration order.
    pub values: Vec<String>,
    /// The TypeScript union that ts-rs derives for the enum.
    pub ts_union: String,
}

/// Declares the enums and, from the same list, [`runtime_enums`], so no enum can be left out of
/// the runtime list or of the test that compares the TypeScript union with the serde values.
macro_rules! api_enums {
    ($(
        $(#[$meta:meta])*
        $name:ident { $($(#[$variant_meta:meta])* $variant:ident),+ $(,)? }
    )+) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
            pub enum $name {
                $($(#[$variant_meta])* $variant,)+
            }

            impl $name {
                /// Every variant in declaration order.
                pub const ALL: &'static [$name] = &[$($name::$variant),+];
                /// The type name in Rust and TypeScript.
                pub const NAME: &'static str = stringify!($name);

                /// The serde wire value of the variant.
                pub fn wire_value(self) -> String {
                    match serde_json::to_value(self) {
                        Ok(serde_json::Value::String(text)) => text,
                        _ => unreachable!("api enums serialise as strings"),
                    }
                }
            }
        )+

        /// The enums that get a runtime constant array in TypeScript.
        pub fn runtime_enums() -> Vec<RuntimeEnum> {
            let config = ts_rs::Config::new();
            vec![$(RuntimeEnum {
                name: $name::NAME,
                values: $name::ALL.iter().map(|value| value.wire_value()).collect(),
                ts_union: <$name as TS>::inline(&config),
            }),+]
        }
    };
}

api_enums!(
    /// A sign-in method of the server.
    AuthProvider {
        /// A name and a password.
        Simple,
        /// Single sign-on with an identity provider.
        #[serde(rename = "OpenID")]
        OpenId,
    }
    /// A second factor an account can have.
    MfaMethod {
        /// A passkey or security key.
        WebAuthn,
        /// A one-time code from an authenticator app.
        #[serde(rename = "TOTP")]
        Totp,
    }
    /// The supported depot manifest version.
    DepotManifestVersion {
        #[serde(rename = "2")]
        V2,
    }
    /// Registered task groups accepted for manual execution.
    TaskGroup {
        #[serde(rename = "cleanup:invitations")]
        CleanupInvitations,
        #[serde(rename = "cleanup:objects")]
        CleanupObjects,
        #[serde(rename = "cleanup:sessions")]
        CleanupSessions,
        #[serde(rename = "check:update")]
        CheckUpdate,
        #[serde(rename = "import:game")]
        ImportGame,
        #[serde(rename = "import:version")]
        ImportVersion,
        #[serde(rename = "import:check-integrity")]
        ImportCheckIntegrity,
    }
    /// Library provider implementations.
    LibraryBackend {
        Filesystem,
        FlatFilesystem,
    }
    /// A company relationship to a game.
    CompanyAction {
        #[serde(rename = "developed")]
        Developed,
        #[serde(rename = "published")]
        Published,
    }
    /// Where an unimported version is stored.
    UnimportedVersionKind {
        #[serde(rename = "local")]
        Local,
        #[serde(rename = "depot")]
        Depot,
    }
    /// The exact offline status literal.
    LibraryOffline {
        #[serde(rename = "offline")]
        Offline,
    }
    /// The platform a game is built for.
    Platform {
        Windows,
        Linux,
        #[serde(rename = "macOS")]
        MacOs,
    }
    /// The provider of imported metadata.
    MetadataSource {
        Manual,
        GiantBomb,
        Steam,
        #[serde(rename = "PCGamingWiki")]
        PcGamingWiki,
        #[serde(rename = "IGDB")]
        Igdb,
        Metacritic,
        OpenCritic,
    }
    /// The kind of catalog content.
    GameType {
        Game,
        Emulator,
        Dependency,
    }
    /// The organization assigning an age rating.
    AgeRatingOrganization {
        #[serde(rename = "ESRB")]
        Esrb,
        #[serde(rename = "PEGI")]
        Pegi,
        #[serde(rename = "CERO")]
        Cero,
        #[serde(rename = "USK")]
        Usk,
        #[serde(rename = "GRAC")]
        Grac,
        ClassInd,
        #[serde(rename = "ACB")]
        Acb,
    }
    /// The store's sort keys. Default and newest both sort by release date.
    StoreSort {
        #[serde(rename = "default")]
        Default,
        #[serde(rename = "newest")]
        Newest,
        #[serde(rename = "recent")]
        Recent,
        #[serde(rename = "name")]
        Name,
    }
    /// The direction of a store sort.
    SortOrder {
        #[serde(rename = "asc")]
        Asc,
        #[serde(rename = "desc")]
        Desc,
    }
);

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashSet;

    use super::*;

    /// The quoted members of a ts-rs string union such as `"A" | "B"`.
    pub(crate) fn union_members(union: &str) -> HashSet<String> {
        union
            .split('|')
            .map(|part| part.trim().to_owned())
            .collect()
    }

    #[test]
    fn platform_serde_values_are_the_ones_of_the_ui() {
        assert_eq!(
            Platform::ALL
                .iter()
                .map(|p| p.wire_value())
                .collect::<Vec<_>>(),
            ["Windows", "Linux", "macOS"]
        );
        assert_eq!(
            serde_json::from_str::<Platform>(r#""macOS""#).unwrap(),
            Platform::MacOs
        );
        assert!(serde_json::from_str::<Platform>(r#""MacOs""#).is_err());
        assert!(serde_json::from_str::<Platform>(r#""windows""#).is_err());
    }

    #[test]
    fn every_api_enum_has_a_typescript_union_with_its_serde_values() {
        let listed = runtime_enums();
        assert!(!listed.is_empty());
        for entry in listed {
            let expected: HashSet<String> =
                entry.values.iter().map(|v| format!("\"{v}\"")).collect();
            assert_eq!(expected.len(), entry.values.len(), "{}", entry.name);
            assert_eq!(union_members(&entry.ts_union), expected, "{}", entry.name);
        }
    }

    #[test]
    fn runtime_list_matches_the_enum() {
        let listed = runtime_enums();
        assert_eq!(listed.len(), 14);
        assert_eq!(
            listed.iter().map(|entry| entry.name).collect::<Vec<_>>(),
            [
                "AuthProvider",
                "MfaMethod",
                "DepotManifestVersion",
                "TaskGroup",
                "LibraryBackend",
                "CompanyAction",
                "UnimportedVersionKind",
                "LibraryOffline",
                "Platform",
                "MetadataSource",
                "GameType",
                "AgeRatingOrganization",
                "StoreSort",
                "SortOrder",
            ]
        );
        let platform = listed
            .iter()
            .find(|entry| entry.name == "Platform")
            .unwrap();
        assert_eq!(platform.values, ["Windows", "Linux", "macOS"]);
    }
}
