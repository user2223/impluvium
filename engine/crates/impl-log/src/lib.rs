// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Shared logging facade for impluvium.
//!
//! Free text is redacted from a known secret word or URL userinfo to the end of the string.
//! Secrets without such a marker must use the secret types.
//!
//! Record text using typed string fields such as `message = text`. Use `with_field`
//! on `SafeHeaders`, `SafeUrl`, and `SafeJson` to record their exact projections.
//! Render `SafeErrorChain` with `.to_string()` before recording it as a string field.
//! Opaque formatting arguments, Debug values, and errors use a fixed replacement.

#![forbid(unsafe_code)]

mod bridge;
mod layer;
mod limits;
mod redact;
mod safe;

pub use bridge::install_log_bridge;
pub use layer::{Format, RedactLayer, subscriber};
pub use limits::{
    MAX_BACKTRACE_BYTES, MAX_DEPTH, MAX_ENTRY_BYTES, MAX_INPUT_BYTES, MAX_STRING_BYTES,
};
pub use redact::{REDACTED, is_sensitive_key, scrub};
pub use safe::{SafeErrorChain, SafeHeaders, SafeJson, SafeUrl};
pub use secrecy::{ExposeSecret, SecretBox, SecretSlice, SecretString};

mod tests;
