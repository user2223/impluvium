// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use tracing::{
    Event, Level, Metadata,
    callsite::{Callsite as _, DefaultCallsite},
    field::Value,
    metadata::Kind,
};
use tracing_log::{AsTrace as _, log};

use crate::{MAX_INPUT_BYTES, REDACTED};

const BRIDGE_TARGET: &str = "impl_log::bridge";

macro_rules! bridge_callsite {
    ($name:ident, $level:expr) => {
        static $name: DefaultCallsite = {
            static METADATA: Metadata<'static> = tracing::metadata! {
                name: "log record",
                target: BRIDGE_TARGET,
                level: $level,
                fields: &["message", "log.target", "log.module_path", "log.file", "log.line"],
                callsite: &$name,
                kind: Kind::EVENT,
            };
            DefaultCallsite::new(&METADATA)
        };
    };
}

bridge_callsite!(ERROR, Level::ERROR);
bridge_callsite!(WARN, Level::WARN);
bridge_callsite!(INFO, Level::INFO);
bridge_callsite!(DEBUG, Level::DEBUG);
bridge_callsite!(TRACE, Level::TRACE);

fn callsite(level: Level) -> &'static DefaultCallsite {
    match level {
        Level::ERROR => &ERROR,
        Level::WARN => &WARN,
        Level::INFO => &INFO,
        Level::DEBUG => &DEBUG,
        Level::TRACE => &TRACE,
    }
}

pub(crate) fn is_bridge_event(metadata: &'static Metadata<'static>) -> bool {
    std::ptr::eq(metadata, callsite(*metadata.level()).metadata())
}

struct Bridge;

impl log::Log for Bridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        tracing::dispatcher::get_default(|dispatch| dispatch.enabled(&metadata.as_trace()))
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = record
            .args()
            .as_str()
            .filter(|text| text.len() <= MAX_INPUT_BYTES)
            .unwrap_or(REDACTED);
        // Dispatch typed fields directly so they reach Visit::record_str.
        // Direct dispatch also avoids logging the event back through this bridge.
        let callsite = callsite(record.level().as_trace());
        callsite.register();
        let metadata = callsite.metadata();
        let target = record.target();
        let module = record.module_path();
        let file = record.file();
        let line = record.line();
        let values: [Option<&dyn Value>; 5] = [
            Some(&message),
            Some(&target),
            Some(&module),
            Some(&file),
            Some(&line),
        ];
        Event::dispatch(metadata, &metadata.fields().value_set_all(&values));
    }

    fn flush(&self) {}
}

/// Installs the bridge that forwards `log` records to the current tracing dispatcher.
#[allow(
    clippy::disallowed_methods,
    reason = "register the facade's log bridge"
)]
pub fn install_log_bridge() -> Result<(), log::SetLoggerError> {
    log::set_logger(&Bridge)?;
    log::set_max_level(log::LevelFilter::Trace);
    Ok(())
}
