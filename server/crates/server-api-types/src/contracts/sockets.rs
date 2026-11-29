// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! JSON payloads and literal text frames of the browser WebSockets.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use ts_rs::TS;

use crate::Tri;
use crate::json::ResponseJsonValue;

/// Text sent when the stream refuses the client's credentials.
#[derive(TS)]
#[ts(type = "\"unauthenticated\"")]
pub struct SocketUnauthenticated;

/// Task stream readiness, authentication failure or subscription outcome.
#[derive(TS)]
#[ts(
    type = "\"connect\" | \"unauthenticated\" | `disconnect/${string}` | `error/${string}/${string}/${string}`"
)]
pub struct TaskServerText;

/// Subscribe to a task by its id.
#[derive(TS)]
#[ts(type = "`connect/${string}`")]
pub struct TaskClientText;

/// A nonnegative RAM byte count that is exact as a JavaScript number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TS)]
#[ts(type = "number")]
pub struct RamBytes(u64);

impl RamBytes {
    /// Largest accepted byte count, equal to JavaScript's maximum safe integer.
    pub const MAX: u64 = (1 << 53) - 1;

    /// Validates an exact integer before serialization.
    pub const fn new(bytes: u64) -> Option<Self> {
        if bytes <= Self::MAX {
            Some(Self(bytes))
        } else {
            None
        }
    }
}

impl Serialize for RamBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.0)
    }
}

impl<'de> Deserialize<'de> for RamBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(u64::deserialize(deserializer)?)
            .ok_or_else(|| de::Error::custom("RAM bytes exceed the safe integer range"))
    }
}

/// System monitor measurements in the inherited numeric wire format.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemData {
    /// Total memory in bytes.
    pub total_ram: RamBytes,
    /// Free memory in bytes.
    pub free_ram: RamBytes,
    /// CPU utilization as a percentage.
    pub cpu_load: f64,
    /// Number of logical cores.
    pub cpu_cores: u32,
}

/// One decoded task log line. The socket carries each line as a JSON string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct TaskLog {
    /// Timestamp text.
    pub time: String,
    /// Message.
    pub msg: String,
    /// Log level.
    pub level: String,
    /// Optional source label.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub prefix: Option<String>,
}

/// A task snapshot or live update.
#[derive(Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TaskMessage {
    /// Task id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Whether the task succeeded.
    pub success: bool,
    /// Task progress.
    pub progress: f64,
    /// Stored JSON in snapshots. Live updates can omit the field.
    #[serde(default, skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub error: Tri<ResponseJsonValue>,
    /// JSON-encoded log lines.
    pub log: Vec<String>,
    /// Whether to replace the accumulated log.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub reset: Option<bool>,
    /// Action strings, including stored values in snapshots.
    pub actions: Vec<String>,
}

redacted_debug!(TaskMessage, shown: [id, name, success, progress, reset], hidden: [error, log, actions]);

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn task_messages_preserve_live_updates_and_historical_json() {
        let mut wire = json!({
            "id": "task",
            "name": "Import",
            "success": false,
            "progress": 0.25,
            "log": [r#"{"time":"now","msg":"Importing","level":"INFO"}"#],
            "actions": ["link:/library"],
        });
        let update: TaskMessage = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(update.error, Tri::Missing);
        let log: TaskLog = serde_json::from_str(&update.log[0]).unwrap();
        assert_eq!(log.msg, "Importing");
        assert_eq!(serde_json::to_value(update).unwrap(), wire);

        wire["error"] = serde_json::Value::Null;
        wire["reset"] = json!(false);
        let snapshot: TaskMessage = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(snapshot.error, Tri::Clear);
        assert_eq!(serde_json::to_value(snapshot).unwrap(), wire);

        wire.as_object_mut().unwrap().remove("reset");
        wire["error"] = json!({"reason": ["failed", 1]});
        wire["actions"] = json!(["stored action"]);
        let snapshot: TaskMessage = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(snapshot).unwrap(), wire);

        for error in [
            (0..33).fold(json!(true), |value, _| json!([value])),
            json!(vec![serde_json::Value::Null; 10_001]),
        ] {
            wire["error"] = error;
            let text = serde_json::to_string(&wire).unwrap();
            let snapshot: TaskMessage = serde_json::from_str(&text).unwrap();
            assert_eq!(serde_json::to_value(snapshot).unwrap(), wire);
        }
    }

    #[test]
    fn system_monitor_accepts_only_safe_integer_byte_counts() {
        let wire = json!({
            "totalRam": 9_007_199_254_740_991_u64,
            "freeRam": 9_007_199_254_740_991_u64,
            "cpuLoad": 27.5,
            "cpuCores": 8,
        });
        let data: SystemData = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(data).unwrap(), wire);
        for key in ["totalRam", "freeRam"] {
            for invalid in [
                json!(-1),
                json!(1.5),
                json!(9_007_199_254_740_992_u64),
                json!(9_007_199_254_740_993_u64),
            ] {
                let mut invalid_wire = wire.clone();
                invalid_wire[key] = invalid.clone();
                assert!(
                    serde_json::from_value::<SystemData>(invalid_wire).is_err(),
                    "{key}: {invalid}"
                );
            }
        }
    }
}
