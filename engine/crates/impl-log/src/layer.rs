// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::fmt::{self, Write as _};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Number, Value};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
use tracing_subscriber::registry::{LookupSpan, Scope, SpanRef};

use crate::bridge::is_bridge_event;
use crate::limits::BoundedText;
use crate::redact::{clean, clean_label};
use crate::safe::is_projected_field;
use crate::{
    MAX_BACKTRACE_BYTES, MAX_DEPTH, MAX_ENTRY_BYTES, MAX_STRING_BYTES, REDACTED, is_sensitive_key,
    scrub,
};

/// Encoding of each line delivered to the sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Text,
    Json,
}

/// Redacts fields and span updates before rendering. The sink receives one
/// complete UTF-8 entry, including its final newline, per invocation. Calls
/// from different threads can overlap.
pub struct RedactLayer<F> {
    format: Format,
    sink: F,
}

impl<F> RedactLayer<F> {
    pub fn new(format: Format, sink: F) -> Self {
        Self { format, sink }
    }
}

/// Constructs a registry subscriber with a single redacting output layer.
pub fn subscriber(
    format: Format,
    sink: impl Fn(&str) + Send + Sync + 'static,
) -> impl Subscriber + Send + Sync {
    tracing_subscriber::registry().with(RedactLayer::new(format, sink))
}

#[derive(Default)]
struct Fields {
    values: Map<String, Value>,
    bytes: usize,
    // An event with omitted fields uses the oversized-entry marker. A span
    // uses the retained fields and keeps accepting replacements.
    overflow: bool,
}

impl Fields {
    fn insert(&mut self, field: &Field, value: impl FnOnce(usize) -> Value) {
        let name = field.name();
        let limit = if name == "backtrace" {
            MAX_BACKTRACE_BYTES
        } else {
            MAX_STRING_BYTES
        };
        let key = clean_label(name);
        let value = if is_sensitive_key(name) {
            REDACTED.into()
        } else {
            value(limit)
        };
        self.store(key.into_owned(), value);
    }

    fn remove(&mut self, key: &str) {
        if let Some(value) = self.values.remove(key) {
            self.bytes -= field_cost(key, &value);
        }
    }

    fn store(&mut self, key: String, mut value: Value) {
        self.remove(&key);
        if self.bytes + field_cost(&key, &value) > MAX_ENTRY_BYTES {
            self.overflow = true;
            value = REDACTED.into();
        }
        let bytes = field_cost(&key, &value);
        if self.bytes + bytes <= MAX_ENTRY_BYTES {
            self.bytes += bytes;
            self.values.insert(key, value);
        }
    }
}

fn field_cost(key: &str, value: &Value) -> usize {
    key.len() + 1 + value.as_str().map_or(32, str::len)
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.insert(field, |limit| {
            if value.len() <= limit && is_projected_field(value) {
                value.into()
            } else {
                clean(value, limit).into_owned().into()
            }
        });
    }

    fn record_debug(&mut self, field: &Field, _value: &dyn fmt::Debug) {
        // The visitor cannot inspect the size of type-erased Debug, Display,
        // error, or formatting arguments. String fields take the typed path.
        self.insert(field, |_| REDACTED.into());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.insert(field, |_| value.into());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.insert(field, |_| value.into());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.insert(field, |_| value.into());
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.insert(field, |_| {
            Number::from_u128(value).map_or_else(|| value.to_string().into(), Value::Number)
        });
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.insert(field, |_| {
            Number::from_i128(value).map_or_else(|| value.to_string().into(), Value::Number)
        });
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.insert(field, |_| value.into());
    }
}

pub(crate) fn record_span<'a, S: LookupSpan<'a>>(
    span: &SpanRef<'a, S>,
    capture: impl FnOnce(&mut dyn Visit),
) {
    let mut updates = Fields::default();
    // Capture can reenter the subscriber. Take the extension lock only to
    // merge the redacted updates.
    capture(&mut updates);
    if let Some(fields) = span.extensions_mut().get_mut::<Fields>() {
        // Release all replaced values before charging the new batch.
        for key in updates.values.keys() {
            fields.remove(key);
        }
        for (key, value) in updates.values {
            fields.store(key, value);
        }
    }
}

fn write_spans<S>(out: &mut BoundedText, scope: Option<Scope<'_, S>>) -> fmt::Result
where
    S: for<'a> LookupSpan<'a>,
{
    out.write_char('[')?;
    // Scope walks from leaf to root. Keep the nearest spans and emit them
    // root first, without gathering an unbounded ancestry.
    let spans: Vec<_> = scope.into_iter().flatten().take(MAX_DEPTH).collect();
    for (index, span) in spans.into_iter().rev().enumerate() {
        if index != 0 {
            out.write_char(',')?;
        }
        let name: Value = scrub(span.name()).into_owned().into();
        write!(out, "{{\"name\":{name},\"fields\":")?;
        let fields = span
            .extensions()
            .get::<Fields>()
            .map(|fields| fields.values.clone())
            .unwrap_or_default();
        write!(out, "{}", Value::Object(fields))?;
        out.write_char('}')?;
    }
    out.write_char(']')
}

pub(crate) fn render_entry(
    format: Format,
    render: impl FnOnce(&mut BoundedText) -> fmt::Result,
) -> String {
    let mut out = BoundedText::new(MAX_ENTRY_BYTES);
    let result = render(&mut out).and_then(|()| out.write_char('\n'));
    out.finish(result).unwrap_or_else(|| {
        match format {
            Format::Text => "[REDACTED] oversized log entry\n",
            Format::Json => "{\"message\":\"[REDACTED] oversized log entry\"}\n",
        }
        .to_owned()
    })
}

impl<S, F> Layer<S> for RedactLayer<F>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    F: Fn(&str) + Send + Sync + 'static,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            let mut fields = Fields::default();
            attributes.record(&mut fields);
            let _ = span.extensions_mut().replace(fields);
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            record_span(&span, |updates| values.record(updates));
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let metadata_target = event.metadata().target();
        let target = if is_bridge_event(event.metadata()) {
            fields.values.remove("log.target")
        } else {
            None
        }
        .unwrap_or_else(|| scrub(metadata_target).into_owned().into());
        let level = event.metadata().level().as_str();
        let thread = std::thread::current();
        let thread: Value = scrub(thread.name().unwrap_or("unnamed"))
            .into_owned()
            .into();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let line = render_entry(self.format, |out| {
            if fields.overflow {
                return Err(fmt::Error);
            }
            let message = fields.values.remove("message").unwrap_or(Value::Null);
            let fields = Value::Object(fields.values);
            match self.format {
                Format::Text => write!(
                    out,
                    "{timestamp} {level} target={target} thread={thread} \
                     message={message} fields={fields} spans="
                )?,
                Format::Json => write!(
                    out,
                    "{{\"ts_unix_ms\":{timestamp},\"level\":\"{level}\",\"target\":{target},\
                     \"thread\":{thread},\"message\":{message},\"fields\":{fields},\"spans\":"
                )?,
            }
            write_spans(out, ctx.event_scope(event))?;
            if self.format == Format::Json {
                out.write_char('}')?;
            }
            Ok(())
        });
        (self.sink)(&line);
    }
}
