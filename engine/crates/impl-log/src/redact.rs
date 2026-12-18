// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::safe::{JsonKeys, json_depth_exceeded, render_json};
use crate::{MAX_INPUT_BYTES, MAX_STRING_BYTES};

pub const REDACTED: &str = "[REDACTED]";

const SECRET_WORDS: &[&str] = &[
    "apikey",
    "authorization",
    "bearer",
    "cookie",
    "cookies",
    "credential",
    "credentials",
    "jwt",
    "passwd",
    "password",
    "passwords",
    "pwd",
    "secret",
    "secrets",
    "ticket",
    "tickets",
    "token",
    "tokens",
];
const SECRET_PAIRS: &[(&str, &str)] = &[
    ("access", "key"),
    ("api", "key"),
    ("device", "key"),
    ("private", "key"),
    ("session", "id"),
    ("session", "key"),
];
const METADATA_SUFFIXES: &[&str] = &[
    "age", "count", "expires", "expiry", "kind", "len", "length", "limit", "max", "min", "size",
    "ttl", "type",
];

fn decoded_chars(input: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut rest = input;
    std::iter::from_fn(move || {
        let start = input.len() - rest.len();
        let c = rest.chars().next()?;
        rest = rest.get(c.len_utf8()..)?;
        let escape = match c {
            '%' => Some((rest, 2)),
            '\\' => {
                rest = rest.trim_start_matches('\\');
                rest.strip_prefix('u').map(|hex| (hex, 4))
            }
            _ => None,
        };
        if let Some((hex, width)) = escape
            && let Some(digits) = hex.get(..width)
            && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
            && let Ok(code) = u32::from_str_radix(digits, 16)
            && let Some(value) = char::from_u32(code)
        {
            rest = hex.get(width..)?;
            return Some((start, value));
        }
        Some((start, c))
    })
}

fn key_words(key: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut lower = false;
    for c in decoded_chars(key).map(|(_, c)| c) {
        if (!c.is_alphanumeric() || (lower && c.is_uppercase())) && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
        lower = c.is_lowercase();
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Returns whether a field name denotes a secret.
pub fn is_sensitive_key(key: &str) -> bool {
    if key.len() > MAX_INPUT_BYTES {
        return true;
    }
    let words = key_words(key);
    if words.len() > 1
        && words
            .last()
            .is_some_and(|word| METADATA_SUFFIXES.contains(&word.as_str()))
    {
        return false;
    }
    words
        .iter()
        .any(|word| SECRET_WORDS.contains(&word.as_str()))
        || words
            .iter()
            .zip(words.iter().skip(1))
            .any(|(a, b)| SECRET_PAIRS.contains(&(a.as_str(), b.as_str())))
}

static MARKERS: LazyLock<Option<(Regex, Regex)>> = LazyLock::new(|| {
    let words = SECRET_WORDS.join("|");
    let pairs = SECRET_PAIRS
        .iter()
        .map(|(first, second)| format!(r"{first}[^\p{{Alphabetic}}\p{{Number}}]*{second}"))
        .collect::<Vec<_>>()
        .join("|");
    let secret = Regex::new(&format!("(?i:{words}|{pairs})")).ok()?;
    let url = Regex::new(r"[A-Za-z][A-Za-z0-9+.-]*:(?:\\*/|%2[fF]){2}([^/?#]*@)").ok()?;
    Some((secret, url))
});

fn first_marker(input: &str, secret: &Regex, url: &Regex) -> Option<usize> {
    let word = secret.find(input).map(|hit| hit.start());
    let userinfo = url.captures(input).and_then(|hit| hit.get(1));
    word.into_iter()
        .chain(userinfo.map(|hit| hit.start()))
        .min()
}

pub(crate) fn marker_start(input: &str) -> Option<usize> {
    let Some((secret, url)) = &*MARKERS else {
        return Some(0);
    };
    let raw = first_marker(input, secret, url);
    if raw == Some(0) || !input.contains(['%', '\\']) {
        return raw;
    }
    // Map decoded bytes back to the original spelling so the cutoff cannot
    // retain a partial escape.
    let mut text = String::new();
    let mut offsets = Vec::new();
    for (offset, c) in decoded_chars(input) {
        text.push(c);
        offsets.resize(text.len(), offset);
    }
    let decoded = first_marker(&text, secret, url).and_then(|hit| offsets.get(hit).copied());
    raw.into_iter().chain(decoded).min()
}

pub(crate) fn redact_tail(input: &str, cutoff: usize, limit: usize) -> String {
    let end = input.floor_char_boundary(cutoff.min(limit.saturating_sub(REDACTED.len())));
    let mut output = input.get(..end).unwrap_or_default().to_owned();
    output.push_str(REDACTED);
    output
}

pub(crate) fn clean_text(input: &str, limit: usize) -> Cow<'_, str> {
    if let Some(cutoff) = marker_start(input) {
        Cow::Owned(redact_tail(input, cutoff, limit))
    } else {
        let end = input.floor_char_boundary(input.len().min(limit));
        Cow::Borrowed(input.get(..end).unwrap_or_default())
    }
}

// Instrumentation and header names are schema labels. Preserve ordinary
// labels so callers can still identify redacted fields by name.
pub(crate) fn clean_label(name: &str) -> Cow<'_, str> {
    if name.len() <= MAX_STRING_BYTES
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        Cow::Borrowed(name)
    } else {
        scrub(name)
    }
}

pub(crate) fn clean(input: &str, limit: usize) -> Cow<'_, str> {
    if input.len() > MAX_INPUT_BYTES {
        return Cow::Borrowed(REDACTED);
    }
    if input.trim_ascii_start().starts_with(['{', '[', '"']) {
        if json_depth_exceeded(input) {
            return Cow::Borrowed(REDACTED);
        }
        if let Ok(value) = serde_json::from_str::<Value>(input) {
            return render_json(&value, limit, JsonKeys::FreeText)
                .map_or(Cow::Borrowed(REDACTED), Cow::Owned);
        }
    }
    clean_text(input, limit)
}

/// Redacts recognizable credentials and bounds the result in UTF-8 bytes.
pub fn scrub(input: &str) -> Cow<'_, str> {
    clean(input, MAX_STRING_BYTES)
}
