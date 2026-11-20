// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Task overview projections; errors can contain sensitive diagnostic data.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::enums::TaskGroup;
use crate::json::JsonValue;

/// Exactly the selected historical columns, without logs, timestamps or task ACLs.
#[derive(Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AdminHistoricalTask {
    /// Task id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Stored action strings, not parsed action objects.
    pub actions: Vec<String>,
    /// Stored bounded JSON, including null.
    pub error: JsonValue,
    /// Whether the task succeeded.
    pub success: bool,
}

redacted_debug!(AdminHistoricalTask, shown: [id, name, success], hidden: [actions, error]);

/// The administrative overview. Historical entries are filtered by the caller's ACLs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminTasks {
    /// Running task ids, as the inherited handler returns them.
    pub running_tasks: Vec<String>,
    /// At most 32 historical records ordered by ended descending.
    pub historical_tasks: Vec<AdminHistoricalTask>,
    /// Daily task groups.
    pub daily_tasks: Vec<TaskGroup>,
    /// Weekly task groups.
    pub weekly_tasks: Vec<TaskGroup>,
    /// Other groups offered for manual execution.
    pub other: Vec<TaskGroup>,
}

/// Starts a registered task group; runtime enum validation replaces Nitro's string lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminTaskStart {
    /// The group to start.
    pub task_group: TaskGroup,
}

/// A task started manually; import operations instead answer with taskId.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminTaskStarted {
    /// The task id.
    pub id: String,
}
