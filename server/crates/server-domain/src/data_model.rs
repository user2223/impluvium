// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Closed values used for persisted game, account and device relationships.

macro_rules! stored_values {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            /// The spelling used in the database.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $value),+
                }
            }

            #[cfg(test)]
            const ALL: &'static [Self] = &[$(Self::$variant),+];
        }
    };
}

stored_values! {
    /// The ordered list in which a game image appears.
    GameImageRole { Carousel => "carousel", Library => "library" }
}

stored_values! {
    /// A designated collection. Ordinary collections have no kind.
    CollectionKind { Library => "library" }
}

stored_values! {
    /// A company's relationship to a game.
    GameCompanyRole { Developer => "developer", Publisher => "publisher" }
}

stored_values! {
    /// An organization with its own age rating codes.
    AgeRatingOrganization {
        Esrb => "ESRB",
        Pegi => "PEGI",
        Cero => "CERO",
        Usk => "USK",
        Grac => "GRAC",
        ClassInd => "ClassInd",
        Acb => "ACB",
    }
}

stored_values! {
    /// The kind of installable content.
    GameKind { Game => "game", Emulator => "emulator", Dependency => "dependency" }
}

stored_values! {
    /// Whether a release offers launch options or only setup.
    VersionKind { Game => "game", SetupOnly => "setup_only" }
}

stored_values! {
    /// The verification and publication state of a release.
    VersionStatus { Pending => "pending", Ready => "ready", Failed => "failed", Drifted => "drifted" }
}

stored_values! {
    /// Hash algorithms accepted for stored passwords.
    PasswordHashAlgorithm {
        Argon2id => "argon2id",
        Argon2i => "argon2i",
        Argon2d => "argon2d",
        Bcrypt => "bcrypt",
    }
}

stored_values! {
    /// The audience for a hashed cookie credential.
    SessionKind { Browser => "browser", Store => "store" }
}

stored_values! {
    /// The authentication step reached by a session.
    SessionStage { MfaPending => "mfa_pending", Authenticated => "authenticated" }
}

stored_values! {
    /// The kind encoded in an API token's public prefix.
    ApiTokenKind { Personal => "pat", Service => "svc" }
}

stored_values! {
    /// The operation for which an identity provider flow was opened.
    OidcFlowPurpose { SignIn => "sign_in", Link => "link", Reauth => "reauth" }
}

stored_values! {
    /// The durable outcome of device pairing. Expiry is derived from the deadline.
    PairingState {
        Pending => "pending",
        Approved => "approved",
        Denied => "denied",
        Completed => "completed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASELINE: &str = include_str!("../../../migrations/0001_baseline.sql");

    #[test]
    fn stored_enum_values_match_the_baseline_checks() {
        macro_rules! check_values {
            ($name:ident, $($constraint:literal),+ $(,)?) => {{
                let expected: Vec<_> = $name::ALL.iter().map(|value| value.as_str()).collect();
                $(assert_values($constraint, &expected);)+
            }};
        }

        check_values!(GameImageRole, "game_images_ck_role");
        check_values!(CollectionKind, "collections_ck_kind");
        check_values!(GameCompanyRole, "game_companies_ck_role");
        check_values!(
            AgeRatingOrganization,
            "game_age_ratings_ck_organization",
            "banned_age_ratings_ck_organization",
        );
        check_values!(GameKind, "games_ck_kind");
        check_values!(VersionKind, "versions_ck_kind");
        check_values!(VersionStatus, "versions_ck_status");
        check_values!(PasswordHashAlgorithm, "password_credentials_ck_algorithm");
        check_values!(SessionKind, "sessions_ck_kind");
        check_values!(SessionStage, "sessions_ck_stage");
        check_values!(ApiTokenKind, "api_tokens_ck_kind");
        check_values!(OidcFlowPurpose, "oidc_auth_flows_ck_purpose");
        check_values!(PairingState, "pairing_requests_ck_state");
    }

    fn assert_values(constraint: &str, expected: &[&str]) {
        let declaration = format!("CONSTRAINT {constraint} CHECK (");
        let clause = BASELINE
            .split_once(declaration.as_str())
            .expect("a check constraint for the stored values")
            .1
            .lines()
            .next()
            .expect("the check constraint has a value list");
        let values = clause
            .split_once(" IN (")
            .expect("an explicit list of allowed values")
            .1
            .split_once(')')
            .expect("the list ends before the check closes")
            .0;
        let actual: Vec<_> = values
            .split(',')
            .map(|value| value.trim().trim_matches('\''))
            .collect();
        assert_eq!(actual, expected, "{constraint}");
    }
}
