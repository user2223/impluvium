// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Operation notices, latest progress and terminal outcomes for JSON Lines.

use impluvium_platform::error::ErrorKind;
use serde::Serialize;

use crate::{
    Error, Result,
    state::{Counter, RelativePath},
};

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Notice {
    Phase {
        phase: String,
    },
    Warning {
        code: String,
        message: String,
    },
    Stalled {
        phase: String,
    },
    Retrying {
        attempt: Counter,
        code: String,
    },
    ConflictKept {
        path: RelativePath,
        rest_path: RelativePath,
    },
    LocallyModified {
        path: RelativePath,
    },
    DiskFull,
    AuthRequired,
    SteamPending,
    SetupStep {
        id: String,
        status: String,
    },
    RunStarted {
        run_id: String,
    },
    RunExited {
        run_id: String,
        exit_code: Option<i32>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Progress {
    pub phase: String,
    pub network_bytes: Counter,
    pub written_bytes: Counter,
    pub verified_bytes: Counter,
    pub network_total: Option<Counter>,
    pub write_total: Option<Counter>,
    pub verify_total: Option<Counter>,
    pub files_done: Counter,
    pub files_total: Option<Counter>,
    pub bytes_per_second: Option<Counter>,
}

impl Progress {
    pub fn json_line(&self) -> Result<String> {
        #[derive(Serialize)]
        struct Body<'a> {
            r#type: &'static str,
            #[serde(flatten)]
            progress: &'a Progress,
        }
        json_line(Body {
            r#type: "progress",
            progress: self,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Event {
    Notice(Notice),
    Result(Outcome),
}

impl Event {
    pub fn json_line(&self) -> Result<String> {
        #[derive(Serialize)]
        struct Terminal<'a> {
            r#type: &'static str,
            #[serde(flatten)]
            outcome: &'a Outcome,
        }
        match self {
            Self::Notice(notice) => json_line(notice),
            Self::Result(outcome) => json_line(Terminal {
                r#type: "result",
                outcome,
            }),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Outcome {
    ok: bool,
    code: &'static str,
    message: String,
    resumable: bool,
    retryable: bool,
    hint: Option<&'static str>,
}

impl Outcome {
    pub fn success() -> Self {
        Self {
            ok: true,
            code: "ok",
            message: String::new(),
            resumable: false,
            retryable: false,
            hint: None,
        }
    }

    pub fn failure(error: &Error, resumable: bool) -> Self {
        let hint = match error {
            Error::Cancelled | Error::ChangeDeferred | Error::ChangeInterrupted => Some("resume"),
            Error::BlockingQueueFull => Some("retry"),
            _ if error.is_platform(ErrorKind::Busy) => Some("retry"),
            _ if error.is_platform(ErrorKind::DiskFull) => Some("free_space"),
            _ if error.is_platform(ErrorKind::Interrupted) => Some("retry"),
            _ => None,
        };
        Self {
            ok: false,
            code: error.code(),
            message: error.to_string(),
            resumable,
            retryable: hint.is_some(),
            hint,
        }
    }

    pub fn auth_required() -> Self {
        Self {
            ok: false,
            code: "auth_required",
            message: String::from("Authentication is required"),
            resumable: false,
            retryable: true,
            hint: Some("authenticate"),
        }
    }

    pub fn steam_pending() -> Self {
        Self {
            ok: false,
            code: "steam_pending",
            message: String::from("Steam action is pending"),
            resumable: true,
            retryable: true,
            hint: Some("complete_external_action"),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn is_ok(&self) -> bool {
        self.ok
    }

    pub fn resumable(&self) -> bool {
        self.resumable
    }

    pub fn cli_exit_code(&self) -> u8 {
        match self.code {
            "ok" => 0,
            "steam_pending" => 3,
            "auth_required" => 4,
            "busy" => 75,
            "cancelled" | "change_interrupted" | "change_deferred" => 5,
            _ if self.resumable => 5,
            _ => 1,
        }
    }
}

fn json_line(body: impl Serialize) -> Result<String> {
    #[derive(Serialize)]
    struct Line<T> {
        v: u32,
        #[serde(flatten)]
        body: T,
    }
    let mut json = serde_json::to_string(&Line { v: VERSION, body })
        .map_err(|_| Error::InvalidMetadata("cannot encode event"))?;
    json.push('\n');
    Ok(json)
}
