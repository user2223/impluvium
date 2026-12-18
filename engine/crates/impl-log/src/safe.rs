// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::cell::RefCell;
use std::fmt::{self, Write as _};
use std::net::Ipv6Addr;

use serde_json::Value;

use crate::limits::BoundedText;
use crate::redact::{clean_label, clean_text, marker_start, redact_tail};
use crate::{MAX_DEPTH, MAX_INPUT_BYTES, MAX_STRING_BYTES, REDACTED, is_sensitive_key, scrub};

thread_local! {
    static PROJECTED_FIELDS: RefCell<Vec<(*const u8, usize)>> = const { RefCell::new(Vec::new()) };
}

fn with_projected_field<R>(text: String, emit: impl FnOnce(&str) -> R) -> R {
    struct Scope;

    impl Drop for Scope {
        fn drop(&mut self) {
            PROJECTED_FIELDS.with(|fields| {
                fields.borrow_mut().pop();
            });
        }
    }

    // Only the live wrapper output may skip the free-text pass. A copied
    // string, even with identical contents, is still an ordinary field.
    PROJECTED_FIELDS.with(|fields| fields.borrow_mut().push((text.as_ptr(), text.len())));
    let _scope = Scope;
    emit(&text)
}

pub(crate) fn is_projected_field(text: &str) -> bool {
    PROJECTED_FIELDS.with(|fields| fields.borrow().contains(&(text.as_ptr(), text.len())))
}

fn spend(budget: &mut usize, bytes: usize) -> Option<()> {
    *budget = budget.checked_sub(bytes)?;
    Some(())
}

/// An error chain supplied as an outer summary followed by cause summaries.
/// Each summary is already available as text, so the full chain can be checked
/// before concatenating it for the scanner.
pub struct SafeErrorChain<'a>(pub &'a [&'a str]);

impl fmt::Display for SafeErrorChain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((first, causes)) = self.0.split_first() else {
            return Ok(());
        };
        let within_budget = || {
            let mut budget = MAX_INPUT_BYTES;
            spend(&mut budget, first.len())?;
            for cause in causes {
                spend(&mut budget, 2)?;
                spend(&mut budget, cause.len())?;
            }
            Some(())
        };
        if self.0.len() > MAX_DEPTH || within_budget().is_none() {
            return f.write_str(REDACTED);
        }
        f.write_str(&scrub(&self.0.join(": ")))
    }
}

const HEADERS_WITH_PUBLIC_VALUES: &[&str] = &[
    "accept",
    "accept-encoding",
    "accept-language",
    "cache-control",
    "connection",
    "content-length",
    "content-type",
    "host",
    "upgrade",
    "x-request-id",
];

/// A borrowed list of headers. Only values on the allowlist are rendered.
/// Callers must supply public values for allowlisted headers.
pub struct SafeHeaders<'a>(&'a [(&'a str, &'a str)]);

impl<'a> SafeHeaders<'a> {
    pub fn new(headers: &'a [(&'a str, &'a str)]) -> Self {
        Self(headers)
    }

    /// Supplies a rendered wrapper to a tracing field for the duration of `emit`.
    pub fn with_field<R>(&self, emit: impl FnOnce(&str) -> R) -> R {
        with_projected_field(self.to_string(), emit)
    }
}

impl fmt::Debug for SafeHeaders<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let allowed = |name: &str| {
            HEADERS_WITH_PUBLIC_VALUES
                .iter()
                .any(|header| name.eq_ignore_ascii_case(header))
        };
        let within_budget = || {
            let mut budget = MAX_INPUT_BYTES;
            for &(name, value) in self.0 {
                spend(&mut budget, 4)?;
                spend(&mut budget, name.len())?;
                if allowed(name) {
                    spend(&mut budget, value.len())?;
                }
            }
            Some(())
        };
        if within_budget().is_none() {
            return f.write_str(REDACTED);
        }

        let mut output = BoundedText::new(MAX_STRING_BYTES);
        let result = (|| {
            output.write_char('{')?;
            for (index, &(name, value)) in self.0.iter().enumerate() {
                if index != 0 {
                    output.write_str(", ")?;
                }
                let value = if allowed(name) { value } else { REDACTED };
                let name = Value::String(clean_label(name).into_owned());
                let value = Value::String(value.to_owned());
                write!(output, "{name}: {value}")?;
            }
            output.write_char('}')
        })();
        f.write_str(output.finish(result).as_deref().unwrap_or(REDACTED))
    }
}

impl fmt::Display for SafeHeaders<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// A URL with userinfo, query values and the fragment removed.
/// Callers must supply URLs whose path segments are safe to log.
pub struct SafeUrl<'a>(pub &'a str);

fn valid_host(host: &str) -> bool {
    let port = if let Some(address) = host.strip_prefix('[') {
        let Some((address, port)) = address.split_once(']') else {
            return false;
        };
        if address.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        port
    } else {
        let name = host.split(':').next().unwrap_or_default();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            return false;
        }
        host.get(name.len()..).unwrap_or_default()
    };
    port.is_empty()
        || port.strip_prefix(':').is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

impl SafeUrl<'_> {
    /// Supplies a rendered wrapper to a tracing field for the duration of `emit`.
    pub fn with_field<R>(&self, emit: impl FnOnce(&str) -> R) -> R {
        with_projected_field(self.to_string(), emit)
    }

    fn parts(&self) -> Option<(&str, &str, bool)> {
        let url = self.0;
        if url.len() > MAX_INPUT_BYTES
            || url
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        {
            return None;
        }
        let base = url.split_once('#').map_or(url, |(base, _)| base);
        let (location, query) = base
            .split_once('?')
            .map_or((base, false), |(path, _)| (path, true));

        let (prefix, authority_path) = if let Some(rest) = location.strip_prefix("//") {
            ("//", rest)
        } else if location.starts_with('/') {
            return Some(("", location, query));
        } else {
            let (scheme, rest) = location.split_once("://")?;
            if !scheme.as_bytes().first()?.is_ascii_alphabetic()
                || !scheme
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            {
                return None;
            }
            (location.get(..scheme.len() + 3)?, rest)
        };

        // Preserve the host and path as a contiguous suffix. The last raw
        // at-sign delimits userinfo, including malformed repeated at-signs.
        let authority = authority_path.split('/').next()?;
        let host = authority.rsplit('@').next()?;
        if !valid_host(host) {
            return None;
        }
        Some((
            prefix,
            authority_path.get(authority.len() - host.len()..)?,
            query,
        ))
    }
}

impl fmt::Display for SafeUrl<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((prefix, location, query)) = self.parts() else {
            return f.write_str("[REDACTED-URL]");
        };
        let mut output = BoundedText::new(MAX_STRING_BYTES);
        let result = write!(
            output,
            "{prefix}{location}{}",
            if query { "?[REDACTED]" } else { "" }
        );
        f.write_str(output.finish(result).as_deref().unwrap_or("[REDACTED-URL]"))
    }
}

impl fmt::Debug for SafeUrl<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

pub(crate) fn json_depth_exceeded(input: &str) -> bool {
    // Measure the source before parsing can discard earlier duplicate keys.
    let mut depth = 0_usize;
    let mut quoted = false;
    let mut escaped = false;
    for byte in input.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return true;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

// Budget the borrowed tree before allocating a printable projection. Charge
// the raw string sizes and structure without invoking any formatter.
fn check_json(value: &Value, depth: usize, budget: &mut usize) -> Option<()> {
    spend(budget, 1)?;
    match value {
        Value::Array(values) => {
            if depth == MAX_DEPTH {
                return None;
            }
            spend(budget, values.len())?;
            for child in values {
                check_json(child, depth + 1, budget)?;
            }
        }
        Value::Object(fields) => {
            if depth == MAX_DEPTH {
                return None;
            }
            spend(budget, fields.len())?;
            for (key, child) in fields {
                spend(budget, key.len())?;
                check_json(child, depth + 1, budget)?;
            }
        }
        Value::String(text) => spend(budget, text.len())?,
        _ => {}
    }
    Some(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JsonKeys {
    FreeText,
    Schema,
}

fn project_json(value: &Value, limit: usize, keys: JsonKeys) -> Value {
    match value {
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|child| project_json(child, limit, keys))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| {
                    if keys == JsonKeys::FreeText
                        && let Some(start) = marker_start(key)
                    {
                        (redact_tail(key, start, limit), REDACTED.into())
                    } else if keys == JsonKeys::Schema && is_sensitive_key(key) {
                        (key.clone(), REDACTED.into())
                    } else {
                        (key.clone(), project_json(value, limit, keys))
                    }
                })
                .collect(),
        ),
        Value::String(text) => clean_text(text, limit).into_owned().into(),
        scalar => scalar.clone(),
    }
}

pub(crate) fn checked_projection<T>(value: &Value, project: impl FnOnce(&Value) -> T) -> Option<T> {
    let mut budget = MAX_INPUT_BYTES;
    // Validate the borrowed tree before the projection can clone or redact any data.
    check_json(value, 0, &mut budget)?;
    Some(project(value))
}

pub(crate) fn render_json(value: &Value, limit: usize, keys: JsonKeys) -> Option<String> {
    let projected = checked_projection(value, |input| project_json(input, limit, keys))?;
    let mut output = BoundedText::new(limit);
    let result = write!(output, "{projected}");
    output.finish(result)
}

/// A bounded, redacted view of JSON with public field names. A value beyond
/// the size or depth budget renders as a JSON string containing `[REDACTED]`.
pub struct SafeJson<'a, T: ?Sized = Value>(pub &'a T);

impl<'a> SafeJson<'a, str> {
    /// Use the original text to check depth before parsing can discard duplicate fields.
    pub fn from_text(input: &'a str) -> Self {
        Self(input)
    }
}

impl<T: ?Sized> SafeJson<'_, T>
where
    Self: fmt::Display,
{
    /// Supplies a rendered wrapper to a tracing field for the duration of `emit`.
    pub fn with_field<R>(&self, emit: impl FnOnce(&str) -> R) -> R {
        with_projected_field(self.to_string(), emit)
    }
}

const REDACTED_JSON: &str = "\"[REDACTED]\"";

impl fmt::Display for SafeJson<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            render_json(self.0, MAX_STRING_BYTES, JsonKeys::Schema)
                .as_deref()
                .unwrap_or(REDACTED_JSON),
        )
    }
}

impl fmt::Display for SafeJson<'_, str> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let input = self.0;
        if input.len() > MAX_INPUT_BYTES || json_depth_exceeded(input) {
            return f.write_str(REDACTED_JSON);
        }
        let Ok(value) = serde_json::from_str::<Value>(input) else {
            return f.write_str(REDACTED_JSON);
        };
        fmt::Display::fmt(&SafeJson(&value), f)
    }
}

impl<T: ?Sized> fmt::Debug for SafeJson<'_, T>
where
    Self: fmt::Display,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
