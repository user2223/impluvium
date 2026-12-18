// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![forbid(unsafe_code)]

mod cpu;

use impluvium_client::response::{self, Binding, HeadDecision, Header, Outcome};
use impluvium_protocol::{
    decode::{self, Diagnostic, InputLimit},
    envelope,
    keys::{Content, KeyInput, TrustedKeySet},
    limits::{MANIFEST_BYTES, MessageKind},
    manifest::{Manifest, Profile},
    proto::impluvium::signed::v1::KeyRole,
};
use serde_json::{Value, json};
use std::{
    env,
    fs::File,
    io::{self, Read, Seek, Write},
    path::Path,
    time::{Duration, Instant},
};

// Exercise the actual download body collector and acceptance boundary without
// a network or a second copy of the received envelope.
fn verify(
    file: &mut File,
    trusted: &TrustedKeySet<Content>,
    requested_id: &[u8; 32],
) -> io::Result<Result<Manifest, Diagnostic>> {
    let headers = [Header {
        name: "content-type",
        value: "application/octet-stream",
    }];
    let binding = Binding::manifest();
    let head_bytes = b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\r\n";
    let mut reader = match response::head(&binding, head_bytes.len() as u64, 200, &headers) {
        Ok(HeadDecision::Body(reader)) => reader,
        Err(diagnostic) => return Ok(Err(diagnostic)),
        _ => return Err(io::Error::other("unexpected manifest head decision")),
    };
    let mut block = vec![0; 64 * 1024];
    loop {
        let capacity = block.len().min(reader.remaining().max(1));
        let read = file.read(&mut block[..capacity])?;
        if read == 0 {
            break;
        }
        if let Err(diagnostic) = reader.push(&block[..read]) {
            return Ok(Err(diagnostic));
        }
    }
    match reader.finish() {
        Ok(Outcome::Success(body)) => Ok(body
            .manifest(trusted, requested_id, Profile::Base)
            .map(|(manifest, _warnings)| manifest)),
        Err(diagnostic) => Ok(Err(diagnostic)),
        _ => Err(io::Error::other("unexpected manifest body outcome")),
    }
}

fn hex_32(text: &str) -> io::Result<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(io::Error::other("expected 32 bytes in hexadecimal"));
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&text[2 * index..2 * index + 2], 16).map_err(io::Error::other)?;
    }
    Ok(bytes)
}

fn signal(expected: &str) -> io::Result<()> {
    let mut command = String::new();
    io::stdin().read_line(&mut command)?;
    if command != expected {
        return Err(io::Error::other("unexpected benchmark command"));
    }
    Ok(())
}

fn diagnostic_json(diagnostic: &Diagnostic) -> Value {
    json!({
        "reason": format!("{:?}", diagnostic.reason),
        "field": diagnostic.field,
    })
}

fn wire_precheck(
    file: &mut File,
    trusted: &TrustedKeySet<Content>,
    mode: &str,
) -> io::Result<Option<Diagnostic>> {
    let kind = match mode {
        "-" => return Ok(None),
        "envelope" => MessageKind::Envelope,
        "manifest" => MessageKind::Manifest,
        _ => return Err(io::Error::other("invalid wire precheck mode")),
    };
    let cap = envelope::MANIFEST.max_envelope();
    let length = file.metadata()?.len();
    if length > cap as u64 {
        return Err(io::Error::other(
            "wire precheck fixture exceeds envelope cap",
        ));
    }
    let mut bytes = vec![0; length as usize];
    file.rewind()?;
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(io::Error::other("wire precheck fixture grew"));
    }
    if kind == MessageKind::Envelope {
        return Ok(
            decode::scan_binary(kind, &bytes, InputLimit::envelope(envelope::MANIFEST)).err(),
        );
    }
    let authenticated =
        envelope::authenticate(&bytes, envelope::MANIFEST, trusted).map_err(|error| {
            io::Error::other(format!("wire precheck authentication failed: {error:?}"))
        })?;
    Ok(decode::scan_binary(
        kind,
        authenticated.payload(),
        InputLimit::payload(MANIFEST_BYTES),
    )
    .err())
}

#[derive(PartialEq, Eq)]
enum Verdict {
    Accepted {
        entries: usize,
        chunks: usize,
        references: usize,
    },
    Rejected(Diagnostic),
}

impl Verdict {
    fn from_result(result: &Result<Manifest, Diagnostic>) -> Self {
        match result {
            Ok(manifest) => Self::Accepted {
                entries: manifest.entries.len(),
                chunks: manifest.chunks.len(),
                references: manifest
                    .entries
                    .iter()
                    .map(|entry| entry.chunk_indexes.len())
                    .sum(),
            },
            Err(diagnostic) => Self::Rejected(*diagnostic),
        }
    }

    fn json(&self) -> Value {
        match self {
            Self::Accepted {
                entries,
                chunks,
                references,
            } => json!({ "entries": entries, "chunks": chunks, "references": references }),
            Self::Rejected(diagnostic) => diagnostic_json(diagnostic),
        }
    }
}

struct Batch {
    max_elapsed: Duration,
    iterations: usize,
    runs: Vec<(Verdict, usize)>,
    last: Result<Manifest, Diagnostic>,
}

fn verify_batch(
    file: &mut File,
    trusted: &TrustedKeySet<Content>,
    requested_id: &[u8; 32],
    minimum: Duration,
) -> io::Result<Batch> {
    let batch_start = Instant::now();
    let mut max_elapsed = Duration::ZERO;
    let mut iterations = 0;
    let mut runs = Vec::new();
    let last = loop {
        let start = Instant::now();
        let result = verify(file, trusted, requested_id)?;
        max_elapsed = max_elapsed.max(start.elapsed());
        let verdict = Verdict::from_result(&result);
        if let Some((previous, count)) = runs.last_mut()
            && *previous == verdict
        {
            *count += 1;
        } else {
            runs.push((verdict, 1));
        }
        iterations += 1;
        if batch_start.elapsed() >= minimum {
            break result;
        }
        std::mem::drop(result);
        file.rewind()?;
    };
    Ok(Batch {
        max_elapsed,
        iterations,
        runs,
        last,
    })
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [
        fixture,
        public_key,
        requested_id,
        batch_ms,
        sample_ms,
        precheck,
    ] = args.as_slice()
    else {
        return Err(io::Error::other(
            "usage: product-manifest-verifier ENVELOPE PUBLIC_KEY REQUESTED_ID BATCH_MS SAMPLE_MS PRECHECK",
        ));
    };
    let minimum = Duration::from_millis(batch_ms.parse().map_err(io::Error::other)?);
    let interval = Duration::from_millis(sample_ms.parse().map_err(io::Error::other)?);
    if interval.is_zero() {
        return Err(io::Error::other("CPU sample interval must be positive"));
    }
    let public_key = hex_32(public_key)?;
    let requested_id = hex_32(requested_id)?;
    let trusted = TrustedKeySet::new(&[KeyInput {
        public_key: &public_key,
        role: KeyRole::Content,
        ticket_status: None,
    }])
    .map_err(|error| io::Error::other(format!("invalid benchmark trust: {error:?}")))?;
    let mut fixture = File::open(Path::new(fixture))?;

    let mut stdout = io::stdout();
    writeln!(stdout, "ready")?;
    stdout.flush()?;
    signal("start\n")?;
    let (batch, cpu) = cpu::observe(interval, || {
        verify_batch(&mut fixture, &trusted, &requested_id, minimum)
    })?;
    writeln!(stdout, "finished")?;
    stdout.flush()?;
    // Hold the final model until the parent has sampled peak RSS.
    signal("report\n")?;
    std::mem::drop(batch.last);
    let precheck = wire_precheck(&mut fixture, &trusted, precheck)?;
    let elapsed_ns = u64::try_from(batch.max_elapsed.as_nanos()).map_err(io::Error::other)?;
    let outcomes: Vec<_> = batch
        .runs
        .iter()
        .map(|(verdict, count)| json!({ "outcome": verdict.json(), "count": count }))
        .collect();
    writeln!(
        stdout,
        "{}",
        json!({
            "elapsedNs": elapsed_ns,
            "batchElapsedNs": cpu.elapsed_ns(),
            "iterations": batch.iterations,
            "debugAssertions": cfg!(debug_assertions),
            "outcomes": outcomes,
            "precheck": precheck.as_ref().map(diagnostic_json),
            "cpu": cpu.json(),
        })
    )?;
    stdout.flush()?;

    Ok(())
}
