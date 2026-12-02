// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use serde_json::{Value, json};
use std::{
    fs, io,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

fn nanos(origin: Instant) -> u64 {
    u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

struct Counters {
    system: String,
    own_before: String,
    own_after: String,
}

struct Snapshot {
    before_ns: u64,
    after_ns: u64,
    counters: Option<Counters>,
}

impl Snapshot {
    fn json(&self) -> Value {
        json!({
            "beforeNs": self.before_ns,
            "afterNs": self.after_ns,
            "counters": self.counters.as_ref().map(|counters| json!({
                "system": counters.system,
                "ownBefore": counters.own_before,
                "ownAfter": counters.own_after,
            })),
        })
    }
}

fn counters() -> io::Result<Counters> {
    // Bracket the system counters so each delta subtracts only worker CPU
    // that is known to fall inside it.
    let own_before = fs::read_to_string("/proc/self/stat")?;
    let system = fs::read_to_string("/proc/stat")?;
    let own_after = fs::read_to_string("/proc/self/stat")?;
    let system = system
        .lines()
        .take_while(|line| line.starts_with("cpu"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Counters {
        system,
        own_before,
        own_after,
    })
}

fn snapshot(origin: Instant) -> Snapshot {
    let before_ns = nanos(origin);
    let counters = counters().ok();
    let after_ns = nanos(origin);
    Snapshot {
        before_ns,
        after_ns,
        counters,
    }
}

pub(super) struct Window {
    start_ns: u64,
    end_ns: u64,
    first: Snapshot,
    checkpoints: Vec<Snapshot>,
    last: Snapshot,
}

impl Window {
    pub(super) fn elapsed_ns(&self) -> u64 {
        self.end_ns - self.start_ns
    }

    pub(super) fn json(&self) -> Value {
        json!({
            "startNs": self.start_ns,
            "endNs": self.end_ns,
            "first": self.first.json(),
            "checkpoints": self.checkpoints.iter().map(Snapshot::json).collect::<Vec<_>>(),
            "last": self.last.json(),
        })
    }
}

pub(super) fn observe<T>(
    interval: Duration,
    verify: impl FnOnce() -> io::Result<T>,
) -> io::Result<(T, Window)> {
    let origin = Instant::now();
    thread::scope(|scope| {
        let (stop, wait) = mpsc::channel::<()>();
        let sampler = scope.spawn(move || {
            let mut checkpoints = Vec::new();
            while let Err(RecvTimeoutError::Timeout) = wait.recv_timeout(interval) {
                checkpoints.push(snapshot(origin));
            }
            checkpoints
        });
        let first = snapshot(origin);
        let start_ns = nanos(origin);
        let result = verify();
        let end_ns = nanos(origin);
        let last = snapshot(origin);
        let _ = stop.send(());
        let checkpoints = sampler
            .join()
            .map_err(|_| io::Error::other("worker CPU sampler failed"))?;
        let window = Window {
            start_ns,
            end_ns,
            first,
            checkpoints,
            last,
        };
        Ok((result?, window))
    })
}
