// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(target_os = "linux")]

use std::{
    fs,
    io::{self, BufRead, BufReader, Read},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{PermissionsExt, symlink},
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

use impluvium_builder::{Locator, Profile};
use impluvium_platform::tree::RealTree;
use impluvium_protocol::{hash::Algorithm, ids, manifest};
use serde_json::{Value, json};

#[path = "support/layer_fixture.rs"]
mod layer_fixture;
#[path = "support/test_root.rs"]
mod test_root;

use layer_fixture::{MIDDLE_DELETE, MIDDLE_SELECT, PATHS, PROVIDERS, layer_roots};
use test_root::TestRoot;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn binary() -> Command {
    // CARGO_BIN_EXE_impluvium-manifest is set by Cargo for integration tests.
    Command::new(env!("CARGO_BIN_EXE_impluvium-manifest"))
}

fn description(layers: Value) -> Value {
    json!({
        "version": 1,
        "game_id": "11111111-1111-1111-1111-111111111111",
        "version_id": "22222222-2222-2222-2222-222222222222",
        "created_at": {"seconds": 123, "nanos": 456},
        "layers": layers,
    })
}

struct Job {
    scratch: TestRoot,
    root: TestRoot,
}

impl Job {
    fn new() -> io::Result<Self> {
        let job = Self {
            scratch: TestRoot::new()?,
            root: TestRoot::new()?,
        };
        fs::create_dir(job.scratch.0.join("locators"))?;
        job.describe(json!([{"root_index": 0}]))?;
        Ok(job)
    }

    fn describe(&self, layers: Value) -> io::Result<()> {
        self.scratch
            .file("input.json", description(layers).to_string().as_bytes())
    }

    fn command(&self, root: &Path, name: &str) -> Command {
        let mut command = binary();
        command
            .arg("--root")
            .arg(root)
            .arg("--input")
            .arg(self.scratch.0.join("input.json"))
            .arg("--out")
            .arg(self.manifest(name))
            .arg("--locator")
            .arg(self.locator(name))
            .args(["--format", "v3"]);
        command
    }

    fn manifest(&self, name: &str) -> PathBuf {
        self.scratch.0.join(format!("{name}.manifest"))
    }

    fn locator(&self, name: &str) -> PathBuf {
        self.scratch
            .0
            .join("locators")
            .join(format!("{name}.locator"))
    }

    fn assert_no_outputs(&self, name: &str) -> io::Result<()> {
        for path in [self.manifest(name), self.locator(name)] {
            assert!(
                matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
            );
        }
        self.assert_no_temps()
    }

    fn assert_no_temps(&self) -> io::Result<()> {
        for parent in [&self.scratch.0, &self.scratch.0.join("locators")] {
            for entry in fs::read_dir(parent)? {
                assert!(!entry?.file_name().as_encoded_bytes().ends_with(b".tmp"));
            }
        }
        Ok(())
    }
}

fn read_events(stdout: &[u8]) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let text = std::str::from_utf8(stdout)?;
    assert!(text.is_empty() || text.ends_with('\n'));
    Ok(text
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?)
}

fn success(output: &Output) -> Result<Value, Box<dyn std::error::Error>> {
    assert!(output.status.success(), "{output:?}");
    let events = read_events(&output.stdout)?;
    let [building, publishing, done] = events.as_slice() else {
        return Err(io::Error::other(format!("unexpected events: {events:?}")).into());
    };
    assert_eq!(building, &json!({"type": "progress", "phase": "building"}));
    assert_eq!(
        publishing,
        &json!({"type": "progress", "phase": "publishing"})
    );
    assert_eq!(done.get("type").and_then(Value::as_str), Some("done"));
    Ok(done.clone())
}

/// A PEM boundary line built at run time, so that secret scanners do not
/// mistake the key fixtures below for committed keys.
fn pem(kind: &str, label: &str) -> String {
    let dashes = "-".repeat(5);
    format!("{dashes}{kind} {label}{dashes}")
}

fn failure(output: &Output, code: i32, reason: &str) -> TestResult {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let events = read_events(&output.stdout)?;
    assert!(
        events
            .iter()
            .all(|event| event.get("type").and_then(Value::as_str) != Some("done"))
    );
    let last = events
        .last()
        .ok_or_else(|| io::Error::other("missing error event"))?;
    assert_eq!(last.get("type").and_then(Value::as_str), Some("error"));
    assert_eq!(last.get("code").and_then(Value::as_str), Some(reason));
    Ok(())
}

#[test]
fn version_lists_the_package_version_and_supported_formats() -> TestResult {
    let output = binary().arg("--version").output()?;
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout)?,
        format!(
            "impluvium-manifest {} (formats: v3)\n",
            env!("CARGO_PKG_VERSION")
        )
    );
    Ok(())
}

#[test]
fn workers_produce_identical_bytes_and_report_the_payload_digest() -> TestResult {
    let job = Job::new()?;
    job.root.file("one", b"one")?;
    job.root.file("two", b"two")?;
    job.root.file("empty", b"")?;
    job.root
        .file("large", &vec![7; 2 * impluvium_protocol::fastcdc::MAX + 37])?;
    let mut reference = None;
    for (name, workers) in [("serial", "1"), ("parallel", "4")] {
        let output = job
            .command(&job.root.0, name)
            .args(["--concurrency", workers, "--progress", "ndjson"])
            .output()?;
        let done = success(&output)?;
        let payload = fs::read(job.manifest(name))?;
        let id = ids::manifest_id(&payload);
        assert_eq!(done["sha256"], hex::encode(id));
        let bytes = fs::read(job.locator(name))?;
        let locator = Locator::decode(bytes.as_slice(), &id)?;
        let (model, _) = manifest::decode_payload(&payload, Profile::Base)
            .map_err(|diagnostic| format!("manifest decode failed: {diagnostic:?}"))?;
        assert_eq!(model.created_at.seconds, 123);
        assert_eq!(model.created_at.nanos, 456);
        assert_eq!(
            done["summary"],
            json!({
                "fileCount": 4,
                "totalSize": model.total_size,
                "chunkCount": locator.chunks().len(),
            })
        );
        if let Some((manifest, locator)) = &reference {
            assert_eq!(manifest, &payload);
            assert_eq!(locator, &bytes);
        }
        reference = Some((payload, bytes));
    }
    job.assert_no_temps()?;
    Ok(())
}

#[test]
fn layers_produce_a_complete_tree_with_a_locator_for_every_root() -> TestResult {
    let job = Job::new()?;
    let [base, middle, newest] = layer_roots()?;
    job.describe(json!([
        {"root_index": 0},
        {"root_index": 1, "select": MIDDLE_SELECT, "delete": MIDDLE_DELETE},
        {"root_index": 2}
    ]))?;
    let output = job
        .command(&base.0, "layered")
        .arg("--layer")
        .arg(&middle.0)
        .arg("--layer")
        .arg(&newest.0)
        .output()?;
    success(&output)?;
    let payload = fs::read(job.manifest("layered"))?;
    let (model, _) = manifest::decode_payload(&payload, Profile::Base)
        .map_err(|diagnostic| format!("manifest decode failed: {diagnostic:?}"))?;
    assert!(
        model
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .eq(PATHS.iter().copied())
    );
    let roots = [&base.0, &middle.0, &newest.0];
    for root in roots {
        let bytes = root.as_os_str().as_bytes();
        assert!(!payload.windows(bytes.len()).any(|part| part == bytes));
    }
    let trees = roots
        .iter()
        .map(|root| RealTree::open(root))
        .collect::<Result<Vec<_>, _>>()?;
    let held = trees.iter().collect::<Vec<_>>();
    let bytes = fs::read(job.locator("layered"))?;
    let locator = Locator::decode(bytes.as_slice(), &ids::manifest_id(&payload))?;
    assert_eq!(locator.root_count(), 3);
    assert_eq!(locator.chunks().len(), model.chunks.len());
    assert!(
        locator
            .sources()
            .iter()
            .map(|source| (source.path.as_str(), source.root_index))
            .eq(PROVIDERS.iter().copied())
    );
    assert_eq!(
        locator
            .resolve(&held, &Algorithm::Sha256.digest(b"new"))?
            .as_slice(),
        b"new"
    );
    for chunk in locator.chunks() {
        assert_eq!(
            Algorithm::Sha256.digest(&locator.resolve(&held, &chunk.id)?),
            chunk.id
        );
    }
    Ok(())
}

#[test]
fn occupied_locator_rejects_rebuild_with_the_same_manifest_id() -> TestResult {
    let job = Job::new()?;
    job.root.file("source", b"file bytes")?;
    let source = fs::File::open(job.root.0.join("source"))?;
    source.set_modified(UNIX_EPOCH + Duration::from_secs(1_000))?;
    success(&job.command(&job.root.0, "old").output()?)?;
    let previous_manifest = fs::read(job.manifest("old"))?;
    let previous = fs::read(job.locator("old"))?;
    fs::write(job.locator("next"), &previous)?;
    source.set_modified(UNIX_EPOCH + Duration::from_secs(2_000))?;
    let output = job.command(&job.root.0, "next").output()?;
    failure(&output, 1, "output_failed")?;
    assert!(
        matches!(fs::symlink_metadata(job.manifest("next")), Err(error) if error.kind() == io::ErrorKind::NotFound)
    );
    assert_eq!(fs::read(job.locator("next"))?, previous);
    job.assert_no_temps()?;
    success(&job.command(&job.root.0, "retry").output()?)?;
    let retry = fs::read(job.manifest("retry"))?;
    assert_eq!(retry, previous_manifest);
    let _ = Locator::decode(previous.as_slice(), &ids::manifest_id(&retry))?;
    assert_ne!(fs::read(job.locator("retry"))?, previous);
    Ok(())
}

#[test]
fn missing_root_description_and_selection_are_missing_inputs() -> TestResult {
    let job = Job::new()?;
    failure(
        &job.command(&job.scratch.0.join("absent"), "out").output()?,
        3,
        "missing_input",
    )?;
    job.describe(json!([{"root_index": 0, "select": ["absent"]}]))?;
    failure(
        &job.command(&job.root.0, "out").output()?,
        3,
        "missing_input",
    )?;
    fs::remove_file(job.scratch.0.join("input.json"))?;
    failure(
        &job.command(&job.root.0, "out").output()?,
        3,
        "missing_input",
    )?;
    job.assert_no_outputs("out")?;
    Ok(())
}

#[test]
fn bad_options_have_a_usage_exit_code() -> TestResult {
    let job = Job::new()?;
    for flags in [
        ["--concurrency", "0"],
        ["--concurrency", "33"],
        ["--progress", "plain"],
        ["--format", "v2"],
        ["--unknown", "value"],
    ] {
        failure(
            &job.command(&job.root.0, "out").args(flags).output()?,
            2,
            "invalid_options",
        )?;
    }
    failure(
        &binary().args(["--format", "v2"]).output()?,
        2,
        "invalid_options",
    )?;
    job.assert_no_outputs("out")?;
    Ok(())
}

#[test]
fn input_description_checks_its_version_root_order_and_members() -> TestResult {
    let job = Job::new()?;
    let mut unsupported = description(json!([{"root_index": 0}]));
    unsupported["version"] = json!(2);
    for invalid in [
        description(json!([{"root_index": 1}])),
        description(json!([{"root_index": 0, "source": "unexpected"}])),
        unsupported,
    ] {
        job.scratch
            .file("input.json", invalid.to_string().as_bytes())?;
        failure(
            &job.command(&job.root.0, "out").output()?,
            2,
            "invalid_description",
        )?;
    }
    let duplicate = description(json!([{"root_index": 0}])).to_string();
    let duplicate = duplicate.replacen("\"root_index\":0", "\"root_index\":1,\"root_index\":0", 1);
    job.scratch.file("input.json", duplicate.as_bytes())?;
    failure(
        &job.command(&job.root.0, "out").output()?,
        2,
        "invalid_description",
    )?;
    job.assert_no_outputs("out")?;
    Ok(())
}

#[test]
fn closed_stdout_exits_with_broken_pipe() -> TestResult {
    let job = Job::new()?;
    let (reader, writer) = io::pipe()?;
    drop(reader);
    let status = job
        .command(&job.root.0, "out")
        .stdout(Stdio::from(writer))
        .status()?;
    assert_eq!(status.code(), Some(4));
    job.assert_no_outputs("out")?;
    Ok(())
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn job_with_slow_source() -> io::Result<Job> {
    let job = Job::new()?;
    // The sparse file keeps hashing in flight without allocating its contents.
    fs::File::create(job.root.0.join("large"))?.set_len(8 * 1024 * 1024 * 1024)?;
    Ok(job)
}

fn wait_for_build_progress<R: Read + Send + 'static>(
    source: R,
) -> Result<BufReader<R>, Box<dyn std::error::Error>> {
    let (ready, waiting) = mpsc::sync_channel(1);
    let reader_thread = thread::spawn(move || {
        let mut reader = BufReader::new(source);
        let mut first = String::new();
        let result = reader.read_line(&mut first).map(|_| (first, reader));
        let _ = ready.send(result);
    });
    drop(reader_thread);
    let (first, reader) = waiting.recv_timeout(Duration::from_secs(5))??;
    assert_eq!(
        serde_json::from_str::<Value>(&first)?,
        json!({"type": "progress", "phase": "building"})
    );
    Ok(reader)
}

fn cancel_within_deadline(child: &mut Child, signal: &str, code: i32) -> TestResult {
    let start = Instant::now();
    let status = Command::new("bash")
        .args([
            "-c",
            "kill \"$1\" \"$2\"",
            "kill",
            signal,
            &child.id().to_string(),
        ])
        .status()?;
    assert!(status.success());
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "builder did not stop"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(status.code(), Some(code));
    Ok(())
}

#[test]
fn sigterm_and_sigint_cancel_within_five_seconds() -> TestResult {
    let job = job_with_slow_source()?;
    for (signal, code) in [("-TERM", 143), ("-INT", 130)] {
        let mut child = Running(
            job.command(&job.root.0, "out")
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let stdout = child
            .0
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        let reader = wait_for_build_progress(stdout)?;
        cancel_within_deadline(&mut child.0, signal, code)?;
        let lines = reader.lines().collect::<io::Result<Vec<_>>>()?;
        let [last] = lines.as_slice() else {
            panic!("unexpected events after cancellation: {lines:?}");
        };
        let last: Value = serde_json::from_str(last)?;
        assert_eq!(last["type"], "error");
        assert_eq!(last["code"], "cancelled");
        job.assert_no_outputs("out")?;
    }
    Ok(())
}

#[test]
fn sigterm_exits_with_a_full_blocking_stdout_pipe() -> TestResult {
    let job = job_with_slow_source()?;
    let (reader, writer) = io::pipe()?;
    let mut child = Running(
        job.command(&job.root.0, "out")
            .stdout(Stdio::from(writer.as_fd().try_clone_to_owned()?))
            .spawn()?,
    );
    let reader = wait_for_build_progress(reader)?;
    // Fill the same pipe description and leave it in blocking mode. Keep the
    // read end open without draining it until the builder's exit is observed.
    let fill_pipe = r#"
import os

os.set_blocking(1, False)
try:
    for size in (4096, 1):
        while True:
            try:
                os.write(1, bytes(size))
            except BlockingIOError:
                break
finally:
    os.set_blocking(1, True)
"#;
    let status = Command::new("python3")
        .args(["-I", "-c", fill_pipe])
        .stdout(Stdio::from(writer))
        .status()?;
    assert!(status.success());
    cancel_within_deadline(&mut child.0, "-TERM", 143)?;
    drop(reader);
    job.assert_no_outputs("out")?;
    Ok(())
}

#[test]
fn archive_and_regular_file_roots_are_rejected() -> TestResult {
    let job = Job::new()?;
    job.scratch
        .file("source.zip", b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0")?;
    job.scratch.file("regular", b"regular file")?;
    symlink(&job.root.0, job.scratch.0.join("root-link"))?;
    for name in ["source.zip", "regular", "root-link"] {
        let output = job.command(&job.scratch.0.join(name), "out").output()?;
        failure(&output, 5, "invalid_root")?;
    }
    let output = job
        .command(&job.root.0, "out")
        .arg("--layer")
        .arg(job.scratch.0.join("source.zip"))
        .output()?;
    failure(&output, 5, "invalid_root")?;
    job.assert_no_outputs("out")?;
    Ok(())
}

#[test]
fn ordinary_32_byte_payload_is_included_in_the_manifest() -> TestResult {
    let job = Job::new()?;
    let bytes = [7; 32];
    job.root.file("payload.bin", &bytes)?;
    fs::set_permissions(
        job.root.0.join("payload.bin"),
        fs::Permissions::from_mode(0o600),
    )?;

    success(&job.command(&job.root.0, "out").output()?)?;
    let payload = fs::read(job.manifest("out"))?;
    let (model, _) = manifest::decode_payload(&payload, Profile::Base)
        .map_err(|diagnostic| format!("manifest decode failed: {diagnostic:?}"))?;
    let [entry] = model.entries.as_slice() else {
        return Err(io::Error::other("expected exactly one manifest entry").into());
    };
    assert_eq!(entry.path, "payload.bin");
    assert_eq!(entry.size, 32);
    assert_eq!(
        entry.hash.as_slice(),
        Algorithm::Sha256.digest(&bytes).as_slice()
    );
    Ok(())
}

#[test]
fn malformed_pem_headers_remain_ordinary_payloads() -> TestResult {
    let job = Job::new()?;
    let bytes = format!("{}\nabc", pem("BEGIN", "\0PRIVATE KEY"));
    assert_eq!(bytes.len(), 32);
    job.root.file("payload.bin", bytes.as_bytes())?;
    let leading_space = format!(" {}\n", pem("BEGIN", "PRIVATE KEY"));
    job.root.file("leading-space", leading_space.as_bytes())?;
    let double_space = format!("{}\n", pem("BEGIN", "RSA  PRIVATE KEY"));
    job.root.file("double-space", double_space.as_bytes())?;
    let lowercase = format!("{}\n", pem("BEGIN", "Rsa PRIVATE KEY"));
    job.root.file("lowercase", lowercase.as_bytes())?;

    let header = pem("BEGIN", "PRIVATE KEY");
    let header = header.as_bytes();
    let mut clipped = vec![b'x'; 64 * 1024 - header.len() - 1];
    clipped.push(b'\n');
    clipped.extend_from_slice(header);
    clipped.extend_from_slice(b"trailing text\n");
    job.root.file("clipped-line", &clipped)?;

    let done = success(&job.command(&job.root.0, "out").output()?)?;
    assert_eq!(done["summary"]["fileCount"], 5);
    Ok(())
}

#[test]
fn instance_key_names_are_rejected_case_insensitively() -> TestResult {
    let job = Job::new()?;
    for path in ["instance.key", "nested/InStAnCe.KeY"] {
        job.root.file(path, &[7; 32])?;
        fs::set_permissions(job.root.0.join(path), fs::Permissions::from_mode(0o600))?;
        failure(&job.command(&job.root.0, "out").output()?, 6, "private_key")?;
        job.assert_no_outputs("out")?;
        fs::remove_file(job.root.0.join(path))?;
    }
    Ok(())
}

#[test]
fn pem_private_keys_are_rejected_within_the_scan_limit() -> TestResult {
    let job = Job::new()?;
    job.root.file("ordinary", b"selected")?;
    job.describe(json!([{"root_index": 0, "select": ["ordinary"]}]))?;
    let body = "MC4CAQAwBQYDK2VwBCIEIAcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcH";
    for label in [
        "PRIVATE KEY",
        "ENCRYPTED PRIVATE KEY",
        "RSA PRIVATE KEY",
        "EC PRIVATE KEY",
        "OPENSSH PRIVATE KEY",
    ] {
        let mut bytes = vec![b'x'; 48 * 1024];
        let block = format!("\n{}\n{body}\n{}\n", pem("BEGIN", label), pem("END", label));
        bytes.extend_from_slice(block.as_bytes());
        job.root.file("unselected.pem", &bytes)?;
        failure(&job.command(&job.root.0, "out").output()?, 6, "private_key")?;
        job.assert_no_outputs("out")?;
    }

    let mut bytes = vec![b'x'; 64 * 1024 - 1];
    let block = format!(
        "\n{}\nfixture\n{}\n",
        pem("BEGIN", "PRIVATE KEY"),
        pem("END", "PRIVATE KEY")
    );
    bytes.extend_from_slice(block.as_bytes());
    job.root.file("unselected.pem", &bytes)?;
    success(&job.command(&job.root.0, "out").output()?)?;
    Ok(())
}

#[test]
fn pem_private_keys_are_rejected_after_cr_lf_and_crlf_preambles() -> TestResult {
    let job = Job::new()?;
    let body = "MC4CAQAwBQYDK2VwBCIEIAcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcH";
    let begin = pem("BEGIN", "PRIVATE KEY");
    let end = pem("END", "PRIVATE KEY");
    for separator in ["\r", "\n", "\r\n"] {
        let contents = ["preamble", begin.as_str(), body, end.as_str()].join(separator);
        job.root.file("secret.pem", contents.as_bytes())?;
        failure(&job.command(&job.root.0, "out").output()?, 6, "private_key")?;
        job.assert_no_outputs("out")?;
    }
    Ok(())
}

#[test]
fn ed25519_pkcs8_der_requires_the_exact_header_and_length() -> TestResult {
    let job = Job::new()?;
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend([7; 32]);
    job.root.file("secret.der", &der)?;
    failure(&job.command(&job.root.0, "out").output()?, 6, "private_key")?;
    job.assert_no_outputs("out")?;
    fs::remove_file(job.root.0.join("secret.der"))?;

    job.root.file("short.der", der.split_at(47).0)?;
    let mut different_header = der.clone();
    different_header.swap(0, 1);
    job.root.file("different.der", &different_header)?;
    der.push(0);
    job.root.file("long.der", &der)?;
    success(&job.command(&job.root.0, "out").output()?)?;
    Ok(())
}
