// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    fmt, io,
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

use impluvium_platform::linux::termination::{self, PollingStdout};
use serde_json::{Value, json};

pub(super) const CANCEL_POLL: Duration = Duration::from_millis(20);
const CANCEL_REPORT_BUDGET: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub(super) struct Failure {
    code: u8,
    reason: &'static str,
    message: String,
}

impl Failure {
    pub fn new(code: u8, reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            reason,
            message: message.into(),
        }
    }

    pub fn options(message: &'static str) -> Self {
        Self::new(2, "invalid_options", message)
    }

    pub fn missing(message: &'static str) -> Self {
        Self::new(3, "missing_input", message)
    }

    pub fn output(error: impl fmt::Display) -> Self {
        Self::new(1, "output_failed", error.to_string())
    }

    pub fn cancellation() -> Option<Self> {
        termination::exit_code().map(|code| Self::new(code, "cancelled", "build cancelled"))
    }

    fn stdout(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::BrokenPipe {
            Self::new(4, "broken_pipe", "stdout reader closed")
        } else {
            Self::new(1, "stdout_failed", error.to_string())
        }
    }

    pub fn with_cleanup_error(self, error: impl fmt::Display) -> Self {
        let message = format!("{}. Output cleanup failed ({error})", self.message);
        Self { message, ..self }
    }

    fn event(&self) -> Value {
        let message: String = self.message.chars().take(512).collect();
        json!({"type": "error", "code": self.reason, "message": message})
    }
}

pub(super) fn check_cancellation() -> Result<(), Failure> {
    Failure::cancellation().map_or(Ok(()), Err)
}

struct WriteRequest {
    line: String,
    cancel_by: Option<Instant>,
    completion: Sender<Result<(), Failure>>,
}

pub(super) struct Reporter(Sender<WriteRequest>);

impl Reporter {
    pub fn open() -> io::Result<Self> {
        let (send, receive) = mpsc::channel::<WriteRequest>();
        // A shared writer can fill stdout after poll reports readiness. Keep
        // the potentially blocking write on a thread cancellation never joins.
        let writer = thread::Builder::new()
            .name("manifest-stdout".into())
            .spawn(move || {
                let stdout = PollingStdout::open();
                for request in receive {
                    let result = write_line(&stdout, request.line.as_bytes(), request.cancel_by);
                    let _ = request.completion.send(result);
                }
            })?;
        drop(writer);
        Ok(Self(send))
    }

    pub fn progress(&self, phase: &'static str) -> Result<(), Failure> {
        self.send(json!({"type": "progress", "phase": phase}))
    }

    pub fn send(&self, event: Value) -> Result<(), Failure> {
        self.send_line(event.to_string(), None)
    }

    pub fn version(&self, line: String) -> Result<(), Failure> {
        self.send_line(line, None)
    }

    fn send_line(&self, mut line: String, cancel_by: Option<Instant>) -> Result<(), Failure> {
        let _ = stdout_timeout(cancel_by)?;
        line.push('\n');
        let (completion, result) = mpsc::channel();
        let writer_stopped = || Failure::stdout(io::Error::other("stdout writer stopped"));
        self.0
            .send(WriteRequest {
                line,
                cancel_by,
                completion,
            })
            .map_err(|_| writer_stopped())?;
        loop {
            match result.recv_timeout(stdout_timeout(cancel_by)?) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(writer_stopped()),
            }
        }
    }

    pub fn finish_error(&self, error: Failure) -> u8 {
        if let Some(cancelled) = Failure::cancellation() {
            let event = if error.reason == "cancelled" {
                error
            } else {
                cancelled
            };
            let cancel_by = Instant::now() + CANCEL_REPORT_BUDGET;
            let _ = self.send_line(event.event().to_string(), Some(cancel_by));
            return event.code;
        }
        if error.code == 4 || error.reason == "stdout_failed" {
            return error.code;
        }
        match self.send(error.event()) {
            Ok(()) => error.code,
            Err(failure) if failure.reason == "cancelled" => self.finish_error(failure),
            Err(failure) => failure.code,
        }
    }
}

fn stdout_timeout(cancel_by: Option<Instant>) -> Result<Duration, Failure> {
    if let Some(deadline) = cancel_by {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .min(termination::remaining());
        if remaining.is_zero() {
            return Err(Failure::stdout(io::ErrorKind::TimedOut.into()));
        }
        return Ok(remaining.min(CANCEL_POLL));
    }
    check_cancellation()?;
    Ok(CANCEL_POLL)
}

fn write_line(
    stdout: &PollingStdout,
    mut remaining: &[u8],
    cancel_by: Option<Instant>,
) -> Result<(), Failure> {
    while !remaining.is_empty() {
        match stdout.wait_writable(stdout_timeout(cancel_by)?) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(Failure::stdout(error)),
        }
        let _ = stdout_timeout(cancel_by)?;
        match stdout.write(remaining) {
            Ok(0) => return Err(Failure::stdout(io::ErrorKind::WriteZero.into())),
            Ok(written) => remaining = remaining.split_at(written).1,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(Failure::stdout(error)),
        }
    }
    Ok(())
}
