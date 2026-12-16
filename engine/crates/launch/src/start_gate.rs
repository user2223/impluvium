// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! One-shot start release for a pipe-gated Linux child.

use std::process::Command;

use impluvium_platform::{
    error::Error,
    linux::{
        process::{PreparedStub, RunGuard},
        signals::StartSignals,
    },
};

pub use impluvium_platform::linux::process::StartOutcome;
pub use impluvium_platform::linux::signals::{GateState, StartSignal};

/// The start gate and its signal dispositions on the supervisor thread.
pub struct StartGate {
    signals: StartSignals,
}

impl StartGate {
    /// Arm before spawning the waiting stub. Keep this gate through supervision
    /// to consume signals arriving after release.
    pub fn arm() -> Result<Self, Error> {
        Ok(Self {
            signals: StartSignals::install()?,
        })
    }

    pub fn state(&self) -> GateState {
        self.signals.state()
    }

    pub fn spawn_stub(&self, command: Command) -> Result<PreparedStub<'_>, Error> {
        self.signals.spawn_stub(command)
    }

    /// Publish the run record under the held lock, then decide the start once.
    /// Losing to a signal drops the write end so the stub sees EOF.
    pub fn release(
        &self,
        guard: &mut RunGuard,
        stub: &mut PreparedStub<'_>,
    ) -> Result<StartOutcome, Error> {
        stub.release(guard)
    }

    /// Forward one post-release signal unchanged to the recorded main process.
    /// The delivery stays pending if opening the record or sending fails.
    pub fn forward_pending(&self, guard: &RunGuard) -> Result<Option<StartSignal>, Error> {
        self.signals.forward_pending(guard)
    }
}

mod tests;
