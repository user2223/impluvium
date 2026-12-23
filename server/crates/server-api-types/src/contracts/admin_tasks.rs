// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Task overview projections; errors can contain sensitive diagnostic data.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::enums::TaskGroup;
use crate::json::JsonValue;
use crate::time::Timestamp;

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
    /// The ids of the tasks that wait or run.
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
    /// Confirms that `cleanup:objects` may move any number of objects to the trash, once.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub ignore_limit: Option<bool>,
}

/// A task started manually; import operations instead answer with taskId.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminTaskStarted {
    /// The task id.
    pub id: String,
}

/// Where a task stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum AdminTaskState {
    /// It has not begun yet.
    Waiting,
    /// It runs, or runs again after the next start of the server.
    Running,
    /// It has ended well.
    Succeeded,
    /// It has ended with an error.
    Failed,
}

/// Why a task failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminTaskError {
    /// A fixed word, such as `cleanup_held_back`.
    pub code: String,
    /// What happened, in a few words.
    pub title: String,
    /// What it means and what to do.
    pub description: String,
}

/// A line of the log of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminTaskLine {
    /// The number of the line. The first one is 1.
    pub line: u32,
    /// When it was written.
    pub time: Timestamp,
    /// `info`, `warn` or `error`.
    pub level: String,
    /// The text.
    pub message: String,
}

/// `GET /api/v1/admin/task/:id`: a task with a part of its log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminTaskDetail {
    /// Task id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// What the task does.
    pub task_group: TaskGroup,
    /// Where it stands.
    pub state: AdminTaskState,
    /// In percent.
    pub progress: u8,
    /// Present when it failed.
    #[serde(deserialize_with = "super::required_nullable")]
    pub error: Option<AdminTaskError>,
    /// At most 500 lines after the one that the query names.
    pub log: Vec<AdminTaskLine>,
    /// There are further lines.
    pub more: bool,
}

/// Which part of the log to answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminTaskQuery {
    /// Decimal number of the last line that the caller has; defaults to 0.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub after: Option<String>,
}
