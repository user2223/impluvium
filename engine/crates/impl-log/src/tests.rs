// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(test)]

use std::cell::Cell;
use std::error::Error;
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use tracing_subscriber::registry::{LookupSpan as _, Registry};

use crate::layer::{record_span, render_entry};
use crate::safe::checked_projection;
use crate::*;

#[test]
fn secret_types_require_explicit_exposure() {
    let secret = SecretString::from("CANARY-SECRET-TYPE".to_owned());
    assert_eq!(secret.expose_secret(), "CANARY-SECRET-TYPE");
    assert!(!format!("{secret:?}").contains("CANARY"));
}

#[test]
fn secret_keys_are_recognized_by_word() {
    for name in [
        "accessToken",
        "X-Api-Key",
        "device_key",
        "private_key",
        "session_id",
        "clientSecret",
        "Authorization",
        "set-cookie",
        "%74oken",
        r"\u0070assword",
        r"\\\u0070assword",
    ] {
        assert!(is_sensitive_key(name), "{name}");
    }
    for name in [
        "tokenizer",
        "token_count",
        "ticket_type",
        "password_length",
        "retry",
    ] {
        assert!(!is_sensitive_key(name), "{name}");
    }
}

#[test]
fn scanner_keeps_suffix_fields_only_in_parsed_json() {
    for (input, expected) in [
        (
            r#"Cookie: sid="CANARY-COOKIE"; tracking=CANARY-TRACKING"#,
            REDACTED,
        ),
        ("Authorization: Bearer CANARY-AUTH", REDACTED),
        (
            "clientSecret=CANARY-PLAIN token_count=4",
            "client[REDACTED]",
        ),
        ("/lookup?%74oken=CANARY-QUERY&page=2", "/lookup?[REDACTED]"),
        ("Bearer opaque", REDACTED),
        ("%bearer opaque", "%[REDACTED]"),
        (r"prefix \u0074oken=CANARY", "prefix [REDACTED]"),
        ("prefix %61pi%5Fkey=CANARY", "prefix [REDACTED]"),
        (
            "session eyJalpha.bravo.charlie",
            "session eyJalpha.bravo.charlie",
        ),
        (
            "https://CANARY-USER:CANARY-PASS@example.com/item",
            "https://[REDACTED]",
        ),
        (
            r#"{"password":["CANARY-ARRAY",{"label":"x"}],"n":1}"#,
            r#"{"[REDACTED]":"[REDACTED]","n":1}"#,
        ),
        (
            r#"token: View { inner: Some("CANARY-GROUP") } ok=1"#,
            REDACTED,
        ),
        (
            r#"token: View { inner: ["CANARY-MISMATCH") } ok=1"#,
            REDACTED,
        ),
        (r#"token: View { inner: "CANARY-UNCLOSED" ok=1"#, REDACTED),
        ("token=CANARY-PREFIX extra CANARY-AMBIGUOUS", REDACTED),
        (
            r#"token: Some("CANARY-FIRST") {"secret text"} ok=1"#,
            REDACTED,
        ),
        (r#"token: Some("CANARY-FIRST")CANARY-SUFFIX ok=1"#, REDACTED),
        (
            r#"{"password":"[REDACTED]","n":1}"#,
            r#"{"[REDACTED]":"[REDACTED]","n":1}"#,
        ),
        (
            r#"{"\u0070assword":"CANARY","user":"visible"}"#,
            r#"{"[REDACTED]":"[REDACTED]","user":"visible"}"#,
        ),
        ("https://u@CANARY@example.com/", "https://[REDACTED]"),
        (
            r#"{"decoded":"password=CANARY","decoded":"ok","neighbor":"visible"}"#,
            r#"{"decoded":"ok","neighbor":"visible"}"#,
        ),
    ] {
        let actual = scrub(input);
        assert_eq!(actual, expected, "{input}");
        assert_eq!(scrub(&actual), expected);
    }
}

#[test]
fn subscriber_applies_the_earliest_marker_in_both_formats() {
    let raw = r#"{"db\"password":"CANARY"}"#;
    let debug = format!("{raw:?}");
    let debug_redacted = format!("{:?}", r#"{"db\"[REDACTED]"#);
    let too_deep = format!("{}0{}", "[".repeat(129), "]".repeat(129));
    let over_depth_cap = format!(
        "{}0{}",
        "[".repeat(MAX_DEPTH + 1),
        "]".repeat(MAX_DEPTH + 1),
    );
    let cases = [
        (
            "https://alice:CANARY'part@example.com/",
            "https://[REDACTED]",
        ),
        ("https://o'brien:CANARY@example.com/", "https://[REDACTED]"),
        (
            "https://o'brien:secret@CANARY@example.com/",
            "https://[REDACTED]",
        ),
        (
            "https://alice:CANARY,part@example.com/",
            "https://[REDACTED]",
        ),
        (
            "https://last,first:CANARY@example.test/",
            "https://[REDACTED]",
        ),
        (
            r#"{"https://alice:CANARY@example.com/":1}"#,
            r#"{"https://[REDACTED]":"[REDACTED]"}"#,
        ),
        ("password_é=CANARY", REDACTED),
        ("token refresh failed for game 42", REDACTED),
        ("mytokenvalue=abc", "my[REDACTED]"),
        (too_deep.as_str(), REDACTED),
        (over_depth_cap.as_str(), REDACTED),
        ("[malformed", "[malformed"),
        (r#"{"summary":token CANARY"#, r#"{"summary":[REDACTED]"#),
        (
            "note token CANARY https://user@example.com",
            "note [REDACTED]",
        ),
        (r#"password: Some("A") B ok=1"#, REDACTED),
        (r#"password: Some("A") CANARY ok=1"#, REDACTED),
        (r#"password=Some("A") crate::CANARY ok=1"#, REDACTED),
        (
            r#"{"db\"password=x,ok=1":"CANARY"}"#,
            r#"{"db\"[REDACTED]":"[REDACTED]"}"#,
        ),
        (
            r#"{"next":"visible","summary":"prefix TOKEN CANARY"}"#,
            r#"{"next":"visible","summary":"prefix [REDACTED]"}"#,
        ),
        (
            "/lookup?user+token=first,part=CANARY&page=2",
            "/lookup?user+[REDACTED]",
        ),
        (
            "url='https://example.test',password='a@CANARY'",
            "url='https://[REDACTED]",
        ),
        (
            "url=https://example.test,password=a@CANARY",
            "url=https://[REDACTED]",
        ),
        (r#"password: Some("CANARY") ok=1"#, REDACTED),
        (r#"token=Some("first") CANARY"#, REDACTED),
        (r#"token=Some("CANARY"), ok=1"#, REDACTED),
        ("/lookup?token=first,CANARY&page=2", "/lookup?[REDACTED]"),
        ("/lookup?token=CANARY&page=2", "/lookup?[REDACTED]"),
        ("/lookup?token=first&CANARY", "/lookup?[REDACTED]"),
        (raw, r#"{"db\"[REDACTED]":"[REDACTED]"}"#),
        (debug.as_str(), debug_redacted.as_str()),
    ];
    for (input, expected) in cases {
        assert_eq!(scrub(input), expected);
        assert_eq!(scrub(expected), expected);
        for format in [Format::Text, Format::Json] {
            assert_message(format, expected, || tracing::info!(message = input));
        }
    }
}

#[test]
fn escaped_url_separators_are_redacted_after_json_parse_failure() {
    for separator in ["//", r"\/\/", r"\\/\\/", r"/\/", "%2F%2f", r"\/%2F"] {
        let input = format!(r#"[1e9999,"https:{separator}alice:CANARY@example.test/"]"#);
        let expected = format!(r#"[1e9999,"https:{separator}[REDACTED]"#);
        assert!(serde_json::from_str::<Value>(&input).is_err());
        for format in [Format::Text, Format::Json] {
            assert_message(format, &expected, || {
                tracing::info!(message = input.as_str())
            });
        }
    }
}

#[test]
fn scanner_cuts_at_the_marker_across_multiple_escape_levels() {
    for depth in 1..=4 {
        let quote = "\\".repeat((1 << depth) - 1) + "\"";
        let inner = "\\".repeat((2 << depth) - 1) + "\"";
        let input = format!(
            "{{{quote}password{quote}:{quote}prefix \
             {inner}CANARY-ESCAPED{inner} suffix{quote},{quote}ok{quote}:1}}"
        );
        let expected = format!("{{{quote}[REDACTED]");
        assert_eq!(scrub(&input), expected);
        let invalid = format!("{{{quote}password{quote}:{quote}CANARY-UNCLOSED\", ok=1}}");
        assert_eq!(scrub(&invalid), expected);
    }
}

#[test]
fn scanner_size_checks_bytes_before_retaining_a_prefix() {
    for size in [MAX_INPUT_BYTES - 1, MAX_INPUT_BYTES, MAX_INPUT_BYTES + 1] {
        let prefix = "https://CANARY-USER:";
        let suffix = "@example.com/";
        let fill = utf8_bytes(size - prefix.len() - suffix.len());
        let input = format!("{prefix}{fill}{suffix}");
        assert_eq!(input.len(), size);
        let expected = if size > MAX_INPUT_BYTES {
            REDACTED
        } else {
            "https://[REDACTED]"
        };
        assert_eq!(scrub(&input), expected);
    }
}

#[test]
fn scanner_json_depth_has_an_inclusive_limit() {
    for depth in [MAX_DEPTH - 1, MAX_DEPTH, MAX_DEPTH + 1] {
        let input = format!(
            "{}{{\"password\":\"CANARY\",\"user\":\"🦀\"}}{}",
            "[".repeat(depth - 1),
            "]".repeat(depth - 1),
        );
        let expected = if depth > MAX_DEPTH {
            REDACTED.to_owned()
        } else {
            input
                .replace("password", REDACTED)
                .replace("CANARY", REDACTED)
        };
        assert_eq!(scrub(&input), expected);
    }
}

#[test]
fn json_depth_is_checked_before_discarding_duplicate_keys() {
    let distinct = r#"{"x":"visible"}"#;
    let quoted = serde_json::to_string(&format!("escaped \" {}", "[".repeat(MAX_DEPTH))).unwrap();
    let brackets_in_string = format!(r#"{{"x":{quoted}}}"#);
    let at_limit = format!(
        r#"{{"x":{}"CANARY"{},"x":"visible"}}"#,
        "[".repeat(MAX_DEPTH - 1),
        "]".repeat(MAX_DEPTH - 1),
    );
    let over_limit = format!(
        r#"{{"x":{}"CANARY"{},"x":"visible"}}"#,
        "[".repeat(MAX_DEPTH),
        "]".repeat(MAX_DEPTH),
    );
    assert_eq!(
        serde_json::from_str::<Value>(&over_limit).unwrap(),
        json!({"x": "visible"}),
    );
    for (input, free, typed) in [
        (at_limit.as_str(), distinct, distinct),
        (over_limit.as_str(), REDACTED, r#""[REDACTED]""#),
        (
            brackets_in_string.as_str(),
            brackets_in_string.as_str(),
            brackets_in_string.as_str(),
        ),
    ] {
        for format in [Format::Text, Format::Json] {
            assert_message(format, free, || tracing::info!(message = input));
            assert_message(format, typed, || {
                SafeJson::from_text(input).with_field(|text| tracing::info!(message = text));
            });
        }
    }
}

#[test]
fn scanner_output_caps_strings_and_backtraces_at_utf8_boundaries() {
    for limit in [MAX_STRING_BYTES, MAX_BACKTRACE_BYTES] {
        for size in [limit - 1, limit, limit + 1] {
            let input = utf8_bytes(size);
            let result = crate::redact::clean(&input, limit);
            if size > MAX_INPUT_BYTES {
                assert_eq!(result, REDACTED);
            } else {
                assert_eq!(result.len(), size.min(limit));
            }
        }
        let input = format!("{}é", "x".repeat(limit - 1));
        let result = crate::redact::clean(&input, limit);
        if limit == MAX_INPUT_BYTES {
            assert_eq!(result, REDACTED);
        } else {
            assert_eq!(result.len(), limit - 1);
        }
    }
}

#[test]
fn safe_headers_and_urls_remove_private_components() {
    let headers = [
        ("Content-Length", "42"),
        ("Authorization", "CANARY-AUTH"),
        ("Referer", "https://example.com/?CANARY-REF"),
        ("Set-Cookie", "CANARY-COOKIE"),
        ("Content-Type", "application/x-token; charset=utf-8"),
    ];
    let output = format!("{:?}", SafeHeaders::new(&headers));
    assert!(!output.contains("CANARY"));
    assert!(output.contains(r#""Content-Length": "42""#));
    assert!(output.contains(r#""Authorization": "[REDACTED]""#));

    for (input, expected) in [
        (
            "https://user:CANARY@example.com:443/a?CANARY#CANARY",
            "https://example.com:443/a?[REDACTED]",
        ),
        ("//CANARY@host.example/file", "//host.example/file"),
        ("/a?CANARY", "/a?[REDACTED]"),
        ("/a#CANARY", "/a"),
        ("mailto:CANARY@example.com", "[REDACTED-URL]"),
        ("https://CANARY@/path", "[REDACTED-URL]"),
        ("https://user:CANARY", "[REDACTED-URL]"),
        ("//[2001:db8::1]:80/a", "//[2001:db8::1]:80/a"),
    ] {
        assert_eq!(SafeUrl(input).to_string(), expected);
    }
    let huge = utf8_bytes(MAX_INPUT_BYTES + 1);
    assert_eq!(
        SafeHeaders::new(&[("Content-Type", &huge)]).to_string(),
        REDACTED
    );
    assert_eq!(SafeUrl(&huge).to_string(), "[REDACTED-URL]");
}

#[test]
fn safe_json_checks_depth_and_size_on_the_borrowed_tree() {
    for depth in [MAX_DEPTH - 1, MAX_DEPTH, MAX_DEPTH + 1] {
        let mut original = json!({"apiKey": "CANARY-STRUCTURED", "safe": "é"});
        for _ in 1..depth {
            original = Value::Array(vec![original]);
        }
        let output = SafeJson(&original).to_string();
        assert!(!output.contains("CANARY"));
        assert_eq!(output.contains('é'), depth <= MAX_DEPTH);
        assert_eq!(output == format!("{REDACTED:?}"), depth > MAX_DEPTH);
        assert!(original.to_string().contains("CANARY-STRUCTURED"));
    }
    let original = Value::String(utf8_bytes(MAX_INPUT_BYTES + 1));
    assert_eq!(SafeJson(&original).to_string(), format!("{REDACTED:?}"));
}

#[test]
fn safe_json_preserves_schema_keys_and_masks_sensitive_values() {
    let input = json!({"password": "CANARY", "token_count": 4});
    let expected = r#"{"password":"[REDACTED]","token_count":4}"#;
    let nested = json!({
        "description": "url https://alice:CANARY@example.test/",
        "token_count": {"token": "CANARY", "detail": "visible"},
    });
    let nested_expected = concat!(
        r#"{"description":"url https://[REDACTED]","#,
        r#""token_count":{"detail":"visible","token":"[REDACTED]"}}"#,
    );
    for (input, expected) in [(&input, expected), (&nested, nested_expected)] {
        let body = SafeJson(input);
        assert_eq!(body.to_string(), expected);
        for format in [Format::Text, Format::Json] {
            assert_message(format, expected, || {
                body.with_field(|text| tracing::info!(message = text));
            });
        }
    }
}

#[test]
fn safe_headers_and_urls_preserve_public_components_in_both_formats() {
    let headers = [
        ("Content-Type", "application/x-token; charset=utf-8"),
        ("Authorization", "CANARY"),
    ];
    let headers = SafeHeaders::new(&headers);
    let url = SafeUrl("https://user:CANARY@token.example.test/path?q=hidden#CANARY");
    let expected_headers = concat!(
        r#"{"Content-Type": "application/x-token; charset=utf-8", "#,
        r#""Authorization": "[REDACTED]"}"#,
    );
    let expected_url = "https://token.example.test/path?[REDACTED]";
    assert_eq!(headers.to_string(), expected_headers);
    assert_eq!(url.to_string(), expected_url);
    let expected = json!({
        "copied": "https://[REDACTED]",
        "headers": expected_headers,
        "url": expected_url,
    });
    for format in [Format::Text, Format::Json] {
        let line = collect(format, || {
            headers.with_field(|headers| {
                url.with_field(|url| {
                    let copied = url.to_owned();
                    tracing::info!(copied = copied.as_str(), headers, url);
                });
            });
        });
        assert!(!line.contains("CANARY"), "{line}");
        match format {
            Format::Text => {
                let (_, fields) = line.split_once(" fields=").unwrap();
                assert_eq!(
                    fields.strip_suffix(" spans=[]\n").unwrap(),
                    expected.to_string(),
                );
            }
            Format::Json => {
                let line: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(line["fields"], expected);
            }
        }
    }
}

#[test]
fn safe_json_rejects_depth_and_size_before_projection() {
    let mut deep = Value::Null;
    for _ in 0..MAX_DEPTH {
        deep = Value::Array(vec![deep]);
    }
    let calls = Cell::new(0);
    let project = |_: &Value| calls.set(calls.get() + 1);
    for input in [
        json!({"password": deep}),
        json!({"password": "x".repeat(MAX_INPUT_BYTES)}),
    ] {
        assert_eq!(checked_projection(&input, project), None);
        assert_eq!(SafeJson(&input).to_string(), format!("{REDACTED:?}"));
    }
    assert_eq!(calls.get(), 0);
    assert_eq!(checked_projection(&Value::Null, project), Some(()));
    assert_eq!(calls.get(), 1);
}

fn collect_entries(format: Format, emit: impl FnOnce()) -> String {
    let entries = Arc::new(Mutex::new(String::new()));
    let output = Arc::clone(&entries);
    let subscriber = subscriber(format, move |line| output.lock().unwrap().push_str(line));
    tracing::subscriber::with_default(subscriber, emit);
    entries.lock().unwrap().clone()
}

fn collect(format: Format, emit: impl FnOnce()) -> String {
    let text = collect_entries(format, emit);
    assert_eq!(text.lines().count(), 1);
    text
}

fn assert_message(format: Format, expected: &str, emit: impl FnOnce()) {
    let line = collect(format, emit);
    assert!(!line.contains("CANARY"), "{line}");
    match format {
        Format::Text => {
            let (_, message) = line.split_once(" message=").unwrap();
            let message = message.strip_suffix(" fields={} spans=[]\n").unwrap();
            assert_eq!(message, serde_json::to_string(expected).unwrap());
        }
        Format::Json => {
            let line: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(line["message"], expected);
        }
    }
}

#[test]
fn layer_redacts_text_and_json_at_every_capture_site() {
    for format in [Format::Text, Format::Json] {
        let text = std::thread::Builder::new()
            .name("worker password=CANARY-THREAD".into())
            .spawn(move || {
                collect(format, || {
                    let span = tracing::info_span!(
                        "task password=CANARY-SPAN",
                        api_key = "CANARY-SAVED",
                        updated = tracing::field::Empty,
                        session_id = tracing::field::Empty,
                    );
                    span.record("updated", "password=CANARY-LATER");
                    span.record("session_id", 721950_u64);
                    let _entered = span.enter();
                    let error =
                        SafeErrorChain(&["outer", "middle", "password=CANARY-ERROR"]).to_string();
                    let headers = [("Authorization", "CANARY-HEADER")];
                    let body =
                        json!({"api_key": "CANARY-JSON", "nested": "password=CANARY-JSON-TEXT"});
                    SafeHeaders::new(&headers).with_field(|headers| {
                        SafeJson(&body).with_field(|body| {
                            tracing::info!(
                                target: "sync password=CANARY-TARGET",
                                password = "CANARY-FIELD", retry = 4,
                                error, headers, body,
                                message = "password=CANARY-MESSAGE status=ready\nnext",
                            );
                        });
                    });
                })
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(!text.contains("CANARY"), "{text}");
        assert!(!text.contains("721950"), "{text}");
        assert!(!text.contains("status=ready"), "{text}");
        for expected in [
            "outer: middle: [REDACTED]",
            "updated",
            "retry",
            "session_id",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        if format == Format::Json {
            let line: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(line["target"], "sync [REDACTED]");
            assert_eq!(line["thread"], "worker [REDACTED]");
            assert_eq!(line["fields"]["retry"], 4);
            assert_eq!(line["spans"][0]["fields"]["session_id"], REDACTED);
        }
    }
}

struct FormatProbe<'a>(&'a Cell<u32>, &'a str);

impl fmt::Debug for FormatProbe<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.set(self.0.get() + 1);
        out.write_str(self.1)
    }
}

impl fmt::Display for FormatProbe<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, out)
    }
}

#[derive(Debug, Default)]
struct ErrorProbe(Cell<u32>);

impl fmt::Display for ErrorProbe {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.set(self.0.get() + 1);
        out.write_str("CANARY-ERROR-DISPLAY")
    }
}

impl Error for ErrorProbe {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.set(self.0.get() + 1);
        None
    }
}

#[test]
fn sensitive_oversized_and_opaque_values_skip_formatters() {
    let sensitive = Cell::new(0);
    let oversized = Cell::new(0);
    let opaque = Cell::new(0);
    let error = ErrorProbe::default();
    let huge = utf8_bytes(MAX_INPUT_BYTES + 1);
    let text = collect(Format::Json, || {
        let private = FormatProbe(&sensitive, "CANARY-SENSITIVE");
        let large = FormatProbe(&oversized, &huge);
        let small = FormatProbe(&opaque, "CANARY-OPAQUE");
        tracing::info!(
            password = ?private,
            oversized = ?large,
            ordinary = %small,
            direct = huge.as_str(),
            error = &error as &(dyn Error + 'static),
            message = %large,
        );
    });
    let line: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        [
            sensitive.get(),
            oversized.get(),
            opaque.get(),
            error.0.get()
        ],
        [0; 4]
    );
    assert_eq!(line["message"], REDACTED);
    assert_eq!(
        line["fields"],
        json!({
            "password": REDACTED, "oversized": REDACTED, "ordinary": REDACTED,
            "direct": REDACTED, "error": REDACTED,
        })
    );
    assert!(!text.contains("CANARY"));
}

#[test]
fn bridge_routes_log_records_with_their_redacted_target() {
    use tracing_log::log::{self, Level, Record};

    install_log_bridge().unwrap();
    let invoked = Cell::new(0);
    let oversized = utf8_bytes(MAX_INPUT_BYTES + 1);
    let probe = FormatProbe(&invoked, &oversized);
    let text = collect_entries(Format::Json, || {
        log::logger().log(
            &Record::builder()
                .level(Level::Info)
                .target("adapter password=CANARY-LOG-TARGET")
                .args(format_args!("password=CANARY-LOG from=adapter"))
                .build(),
        );
        log::logger().log(
            &Record::builder()
                .level(Level::Info)
                .target("adapter")
                .args(format_args!("{probe}"))
                .build(),
        );
    });
    let mut lines = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let literal = lines.next().unwrap();
    assert_eq!(literal["target"], "adapter [REDACTED]");
    assert_eq!(literal["message"], REDACTED);
    let opaque = lines.next().unwrap();
    assert_eq!(opaque["message"], REDACTED);
    assert_eq!(invoked.get(), 0);
    assert!(lines.next().is_none());
    assert!(!text.contains("CANARY"));
}

#[test]
fn ordinary_event_with_bridge_target_keeps_its_log_target_field() {
    use tracing::{Event, Level, Metadata, callsite::DefaultCallsite, metadata::Kind};

    static CALLSITE: DefaultCallsite = DefaultCallsite::new(&METADATA);
    static METADATA: Metadata<'static> = tracing::metadata! {
        name: "ordinary event",
        target: "impl_log::bridge",
        level: Level::INFO,
        fields: &["log.target", "message"],
        callsite: &CALLSITE,
        kind: Kind::EVENT,
    };
    let text = collect(Format::Json, || {
        CALLSITE.register();
        let fields: [Option<&dyn tracing::field::Value>; 2] =
            [Some(&"ordinary field"), Some(&"ordinary event")];
        Event::dispatch(&METADATA, &METADATA.fields().value_set_all(&fields));
    });
    let line: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(line["target"], "impl_log::bridge");
    assert_eq!(line["fields"]["log.target"], "ordinary field");
}

#[test]
fn wide_integers_keep_their_exact_values() {
    let text = collect(Format::Json, || {
        tracing::info!(
            count = 7_u128,
            signed = -7_i128,
            largest = u128::MAX,
            smallest = i128::MIN,
            session_id = 9_u128,
        );
    });
    let line: Value = serde_json::from_str(&text).unwrap();
    let fields = &line["fields"];
    assert_eq!(fields["count"], 7);
    assert_eq!(fields["signed"], -7);
    assert_eq!(fields["largest"], u128::MAX.to_string());
    assert_eq!(fields["smallest"], i128::MIN.to_string());
    assert_eq!(fields["session_id"], REDACTED);
}

#[test]
fn reentrant_span_recording_and_emission_complete_before_merging() {
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let entries = Arc::new(Mutex::new(Vec::new()));
        let output = Arc::clone(&entries);
        let dispatch = tracing::Dispatch::new(subscriber(Format::Json, move |line| {
            output.lock().unwrap().push(line.to_owned());
        }));
        let registry = dispatch.downcast_ref::<Registry>().unwrap();
        tracing::dispatcher::with_default(&dispatch, || {
            let span = tracing::info_span!(
                "probe",
                outer = tracing::field::Empty,
                inner = tracing::field::Empty,
            );
            let _entered = span.enter();
            let view = registry.span(&span.id().unwrap()).unwrap();
            let field = view.metadata().fields().field("outer").unwrap();
            record_span(&view, |visit| {
                span.record("inner", "set before merge");
                tracing::info!(message = "during capture");
                visit.record_str(&field, "captured");
            });
            tracing::info!(message = "after merge");
        });
        send.send(entries.lock().unwrap().clone()).unwrap();
    });
    let lines = receive
        .recv_timeout(Duration::from_secs(5))
        .expect("span update timed out");
    worker.join().unwrap();
    assert_eq!(lines.len(), 2);
    let during: Value = serde_json::from_str(&lines[0]).unwrap();
    let after: Value = serde_json::from_str(&lines[1]).unwrap();
    assert_eq!(during["message"], "during capture");
    assert_eq!(
        during["spans"][0]["fields"],
        json!({"inner": "set before merge"})
    );
    assert_eq!(after["message"], "after merge");
    assert_eq!(
        after["spans"][0]["fields"],
        json!({"inner": "set before merge", "outer": "captured"})
    );
}

#[test]
fn span_state_recovers_when_large_fields_are_replaced() {
    let text = collect_entries(Format::Json, || {
        let value = "\\".repeat(MAX_STRING_BYTES);
        let span = tracing::info_span!(
            "work",
            a = tracing::field::Empty,
            b = tracing::field::Empty,
            c = tracing::field::Empty,
            d = tracing::field::Empty,
        );
        let _entered = span.enter();
        for field in ["a", "b", "c", "d"] {
            span.record(field, value.as_str());
        }
        tracing::info!(message = "large span");
        for (field, value) in [("a", "one"), ("b", "two"), ("c", "three"), ("d", "four")] {
            span.record(field, value);
        }
        tracing::info!(message = "small span");
    });
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["message"], "[REDACTED] oversized log entry");
    assert_eq!(lines[1]["message"], "small span");
    assert_eq!(
        lines[1]["spans"][0]["fields"],
        json!({"a": "one", "b": "two", "c": "three", "d": "four"})
    );
}

#[test]
fn batched_span_update_frees_replacements_first() {
    let large = "x".repeat(MAX_STRING_BYTES);
    let text = collect(Format::Json, || {
        let value = large.as_str();
        let span = tracing::info_span!(
            "batch",
            a = tracing::field::Empty,
            b = value,
            c = value,
            d = value,
        );
        let _entered = span.enter();
        let fields = span.metadata().unwrap().fields();
        let a = fields.field("a").unwrap();
        let b = fields.field("b").unwrap();
        span.record_all(&fields.value_set(&[
            (&a, Some(&value as &dyn tracing::field::Value)),
            (&b, Some(&"b" as &dyn tracing::field::Value)),
        ]));
        tracing::info!(message = "updated span");
    });
    let line: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(line["message"], "updated span");
    assert_eq!(
        line["spans"][0]["fields"],
        json!({"a": large, "b": "b", "c": large, "d": large})
    );
}

#[test]
fn layer_preserves_the_backtrace_budget_separately() {
    let value = utf8_bytes(MAX_BACKTRACE_BYTES);
    let text = collect(Format::Json, || {
        tracing::info!(detail = value.as_str(), backtrace = value.as_str())
    });
    let line: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        line["fields"]["detail"].as_str().unwrap().len(),
        MAX_STRING_BYTES
    );
    assert_eq!(
        line["fields"]["backtrace"].as_str().unwrap().len(),
        MAX_BACKTRACE_BYTES
    );
}

#[test]
fn json_encoded_backtrace_uses_the_backtrace_budget_in_both_formats() {
    let value = utf8_bytes(MAX_BACKTRACE_BYTES - 2);
    let encoded = serde_json::to_string(&value).unwrap();
    assert_eq!(encoded.len(), MAX_BACKTRACE_BYTES);
    let expected = json!({"backtrace": encoded});
    for format in [Format::Text, Format::Json] {
        let line = collect(format, || tracing::info!(backtrace = encoded.as_str()));
        match format {
            Format::Text => {
                let (_, fields) = line.split_once(" fields=").unwrap();
                let fields = fields.strip_suffix(" spans=[]\n").unwrap();
                assert_eq!(fields, expected.to_string());
            }
            Format::Json => {
                let line: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(line["fields"], expected);
            }
        }
    }
}

#[test]
fn entry_cap_counts_the_final_newline_and_preserves_utf8() {
    for size in [MAX_ENTRY_BYTES - 1, MAX_ENTRY_BYTES, MAX_ENTRY_BYTES + 1] {
        let body = utf8_bytes(size - 1);
        let entry = render_entry(Format::Text, |out| out.write_str(&body));
        assert!(entry.ends_with('\n'));
        if size <= MAX_ENTRY_BYTES {
            assert_eq!(entry.len(), size);
            assert!(entry.starts_with('é'));
        } else {
            assert_eq!(entry, "[REDACTED] oversized log entry\n");
        }
    }
    let value = "é".repeat(MAX_STRING_BYTES / 2);
    let entry = collect(Format::Json, || {
        tracing::info!(
            a = value.as_str(),
            b = value.as_str(),
            c = value.as_str(),
            d = value.as_str(),
        )
    });
    assert_eq!(
        serde_json::from_str::<Value>(&entry).unwrap()["message"],
        "[REDACTED] oversized log entry"
    );
}

fn utf8_bytes(bytes: usize) -> String {
    "é".repeat(bytes / 2) + if bytes.is_multiple_of(2) { "" } else { "x" }
}
