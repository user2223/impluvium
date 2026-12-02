// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! One fuzz input and its small text file form.
//!
//! A case file is what a finding becomes: a few `key: value` lines that name
//! the target and carry the input as hex. The regression replay reads them.

use impluvium_protocol::limits::MessageKind;

/// The class of bytes a target consumes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    /// Protobuf wire bytes of the message named by the case.
    Binary,
    /// Raw JSON bytes of the message named by the case.
    Json,
    /// A complete signed envelope; `variant` selects the payload type.
    Envelope,
    /// A payload before signing; `variant` selects the payload type.
    Payload,
    /// Text for the path and code parsers.
    Text,
}

impl Input {
    pub const ALL: [Input; 5] = [
        Input::Binary,
        Input::Json,
        Input::Envelope,
        Input::Payload,
        Input::Text,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Input::Binary => "binary",
            Input::Json => "json",
            Input::Envelope => "envelope",
            Input::Payload => "payload",
            Input::Text => "text",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|input| input.name() == name)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Case {
    pub input: Input,
    pub kind: MessageKind,
    /// A small selector whose meaning belongs to the target (limit, payload type, profile).
    pub variant: u8,
    pub payload: Vec<u8>,
}

impl Case {
    pub fn new(input: Input, kind: MessageKind, variant: u8, payload: Vec<u8>) -> Self {
        Self {
            input,
            kind,
            variant,
            payload,
        }
    }

    pub fn to_text(&self, target: &str) -> String {
        format!(
            "# SPDX-License-Identifier: 0BSD\ntarget: {target}\ninput: {}\nkind: {}\nvariant: {}\nhex:{}\n",
            self.input.name(),
            self.kind.name(),
            self.variant,
            if self.payload.is_empty() {
                String::new()
            } else {
                format!(" {}", hex::encode(&self.payload))
            }
        )
    }

    /// Parse a case file; returns the target name and the case.
    pub fn parse(text: &str) -> Result<(String, Case), String> {
        Self::parse_expecting(text).map(|(target, case, _)| (target, case))
    }

    /// Parse a case file with its optional `expect:` line: the decision the
    /// target's subject must give, as `accept` or `reject REASON [FIELD]`.
    pub fn parse_expecting(text: &str) -> Result<(String, Case, Option<String>), String> {
        Self::parse_file(text).map(|file| (file.target, file.case, file.expect))
    }

    /// Parse a whole case file: the case, its expected decision and the budgets
    /// (`max_exec_ms`, `max_rss_mib`) a finding was recorded under.
    pub fn parse_file(text: &str) -> Result<CaseFile, String> {
        let (mut target, mut input, mut kind, mut variant, mut payload) =
            (None, None, None, None, None);
        let mut expect = None;
        let mut limits = Limits::default();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line
                .split_once(':')
                .ok_or_else(|| format!("line without a colon: {line}"))?;
            let value = value.trim();
            match key.trim() {
                "target" => target = Some(value.to_owned()),
                "input" => {
                    input = Some(Input::parse(value).ok_or_else(|| format!("input {value}"))?)
                }
                "kind" => {
                    kind =
                        Some(MessageKind::from_name(value).ok_or_else(|| format!("kind {value}"))?)
                }
                "variant" => {
                    variant = Some(
                        value
                            .parse::<u8>()
                            .map_err(|_| format!("variant {value}"))?,
                    )
                }
                "max_exec_ms" => {
                    limits.max_exec_ms =
                        Some(value.parse().map_err(|_| format!("max_exec_ms {value}"))?)
                }
                "max_rss_mib" => {
                    limits.max_rss_mib =
                        Some(value.parse().map_err(|_| format!("max_rss_mib {value}"))?)
                }
                "expect" => expect = Some(value.split_whitespace().collect::<Vec<_>>().join(" ")),
                "hex" => payload = Some(hex::decode(value).map_err(|e| format!("hex: {e}"))?),
                other => return Err(format!("unknown key {other}")),
            }
        }
        let missing = |name: &str| format!("missing {name}");
        Ok(CaseFile {
            target: target.ok_or_else(|| missing("target"))?,
            case: Case {
                input: input.ok_or_else(|| missing("input"))?,
                kind: kind.ok_or_else(|| missing("kind"))?,
                variant: variant.ok_or_else(|| missing("variant"))?,
                payload: payload.ok_or_else(|| missing("hex"))?,
            },
            expect,
            limits,
        })
    }
}

/// Budgets a finding was recorded under; replay enforces them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Limits {
    pub max_exec_ms: Option<u64>,
    pub max_rss_mib: Option<u64>,
}

/// A parsed case file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaseFile {
    pub target: String,
    pub case: Case,
    pub expect: Option<String>,
    pub limits: Limits,
}

/// A stable 64-bit digest of bytes (FNV-1a) for file names of saved inputs.
pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_files_round_trip() {
        let case = Case::new(Input::Json, MessageKind::Discovery, 3, b"{}".to_vec());
        let text = case.to_text("precheck_json");
        assert_eq!(
            Case::parse(&text),
            Ok(("precheck_json".to_owned(), case.clone()))
        );
        assert!(text.contains("hex: 7b7d"));
    }

    #[test]
    fn empty_payloads_leave_no_trailing_space_and_expectations_are_read() {
        let empty = Case::new(Input::Text, MessageKind::Envelope, 0, Vec::new());
        let text = empty.to_text("text_validators");
        assert!(text.lines().all(|line| line == line.trim_end()));
        assert_eq!(Case::parse(&text).unwrap().1, empty);
        let with = format!("{text}expect:  reject   path_empty Entry.path\n");
        let (_, _, expect) = Case::parse_expecting(&with).unwrap();
        assert_eq!(expect.as_deref(), Some("reject path_empty Entry.path"));
        assert_eq!(Case::parse_expecting(&text).unwrap().2, None);
    }

    #[test]
    fn malformed_case_files_are_named() {
        assert!(Case::parse("target: x\n").unwrap_err().contains("missing"));
        assert!(Case::parse("nonsense\n").is_err());
        assert!(Case::parse("target: x\ninput: binary\nkind: Nope\nvariant: 0\nhex: \n").is_err());
        assert!(
            Case::parse("target: x\ninput: binary\nkind: Envelope\nvariant: 0\nhex: zz\n").is_err()
        );
    }

    #[test]
    fn digest_is_stable() {
        assert_eq!(digest(b""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(digest(b"a"), digest(b"b"));
    }
}
