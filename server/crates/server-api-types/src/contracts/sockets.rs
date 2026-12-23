// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! JSON payloads and literal text frames of the browser WebSockets.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use ts_rs::TS;

/// Text sent when the stream refuses the client's credentials.
#[derive(TS)]
#[ts(type = "\"unauthenticated\"")]
pub struct SocketUnauthenticated;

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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
