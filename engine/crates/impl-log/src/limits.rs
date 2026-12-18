// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::fmt;

pub const MAX_INPUT_BYTES: usize = 16 * 1024;
pub const MAX_DEPTH: usize = 32;
pub const MAX_STRING_BYTES: usize = 8 * 1024;
pub const MAX_BACKTRACE_BYTES: usize = 16 * 1024;
pub const MAX_ENTRY_BYTES: usize = 32 * 1024;

pub(crate) struct BoundedText {
    text: String,
    remaining: usize,
    overflow: bool,
}

impl BoundedText {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            remaining: limit,
            overflow: false,
        }
    }

    pub(crate) fn finish(self, result: fmt::Result) -> Option<String> {
        (result.is_ok() && !self.overflow).then_some(self.text)
    }
}

impl fmt::Write for BoundedText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.overflow || text.len() > self.remaining {
            self.overflow = true;
            return Err(fmt::Error);
        }
        self.remaining -= text.len();
        self.text.push_str(text);
        Ok(())
    }
}
