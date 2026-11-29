// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Browser-side device pairing requests and replies.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::Tri;
use crate::enums::Platform;
use crate::json::ResponseJsonValue;

/// The pending client id, used as a query field to claim the client and as a JSON
/// field to approve it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PairingClientId {
    /// Id of the pending client.
    pub id: String,
}

/// Request to resolve a short pairing code to a pending client id.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PairingCodeQuery {
    /// Pairing code, matched case-insensitively.
    pub code: String,
}

redacted_debug!(PairingCodeQuery, shown: [], hidden: [code]);

/// How approval is delivered to the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum PairingMode {
    /// The browser opens the client through its URI scheme.
    Callback,
    /// The client is listening for approval after showing a short code.
    Code,
}

/// Optional configuration values supplied by the pending client.
#[derive(Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PairingCapabilities {
    /// Peer API configuration.
    #[serde(default, rename = "peerAPI", skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub peer_api: Tri<ResponseJsonValue>,
    /// User status configuration.
    #[serde(default, skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub user_status: Tri<ResponseJsonValue>,
    /// Cloud saves configuration.
    #[serde(default, skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub cloud_saves: Tri<ResponseJsonValue>,
    /// Playtime tracking configuration.
    #[serde(default, skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub track_playtime: Tri<ResponseJsonValue>,
}

redacted_debug!(PairingCapabilities, shown: [], hidden: [peer_api, user_status, cloud_saves, track_playtime]);

/// Metadata of the client claimed by the signed-in user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PairingClient {
    /// Client's display name.
    pub name: String,
    /// Client's platform.
    pub platform: Platform,
    /// Capability configuration keyed by its wire name.
    pub capabilities: PairingCapabilities,
    /// Delivery mode chosen by the client.
    pub mode: PairingMode,
}

/// Callback approval. Both fields carry the short-lived handshake credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PairingCallback {
    /// Client URI containing the pending id and handshake token.
    pub redirect: String,
    /// Pending id and handshake token, separated by a slash.
    pub token: String,
}

redacted_debug!(PairingCallback, shown: [], hidden: [redirect, token]);

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pairing_metadata_preserves_capability_names_and_presence() {
        let metadata = json!({
            "name": "Desktop client",
            "platform": "macOS",
            "mode": "code",
            "capabilities": {
                "peerAPI": {},
                "cloudSaves": { "enabled": true },
                "trackPlaytime": {}
            },
        });
        let client: PairingClient = serde_json::from_value(metadata.clone()).unwrap();
        assert_eq!(serde_json::to_value(client).unwrap(), metadata);

        let values = json!({"peerAPI": [1, "enabled"], "userStatus": null, "cloudSaves": true});
        let capabilities: PairingCapabilities = serde_json::from_value(values.clone()).unwrap();
        assert_eq!(capabilities.user_status, Tri::Clear);
        assert_eq!(capabilities.track_playtime, Tri::Missing);
        assert_eq!(serde_json::to_value(capabilities).unwrap(), values);

        let deep = (0..33).fold(json!(true), |value, _| json!([value]));
        let large = vec![serde_json::Value::Null; 10_001];
        let values = json!({"peerAPI": deep, "trackPlaytime": large});
        let wire = serde_json::to_string(&values).unwrap();
        let capabilities: PairingCapabilities = serde_json::from_str(&wire).unwrap();
        assert_eq!(serde_json::to_value(capabilities).unwrap(), values);
    }
}
