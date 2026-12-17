// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    error::Error,
    fmt::{self, Write},
    io,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    thread,
};

use impluvium_builder::{
    BuildError, InputKind, InputScan, LayerError, LayerInput, LayerRules, Profile, VersionMetadata,
    build_layers_checked,
};
use impluvium_platform::{
    error::ErrorKind,
    linux::{RealTree, output::read_control_file},
};
use impluvium_protocol::{decode::Reason, ids};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    options::Options,
    publication,
    report::{CANCEL_POLL, Failure, Reporter, check_cancellation},
};

const INPUT_BYTES: u64 = 32 * 1024 * 1024;
const KEY_PREFIX_BYTES: usize = 64 * 1024;
const ED25519_PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    version: u32,
    game_id: String,
    version_id: String,
    created_at: Timestamp,
    layers: Vec<Rules>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Timestamp {
    seconds: i64,
    nanos: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    root_index: u32,
    select: Option<Vec<String>>,
    #[serde(default)]
    delete: Vec<String>,
}

struct Prepared {
    manifest: Vec<u8>,
    locator: Vec<u8>,
    done: Value,
}

pub(super) fn run(options: Options, reporter: &Reporter) -> Result<(), Failure> {
    reporter.progress("building")?;
    let Options {
        roots,
        input,
        manifest,
        locator,
        workers,
    } = options;
    // The build thread only reads. On termination the main thread can exit
    // without waiting for traversal, hashing or any of their scoped workers.
    let worker = thread::Builder::new()
        .name("manifest-build".into())
        .spawn(move || prepare(&roots, &input, workers))
        .map_err(|error| Failure::new(1, "build_failed", error.to_string()))?;
    while !worker.is_finished() {
        check_cancellation()?;
        thread::sleep(CANCEL_POLL);
    }
    check_cancellation()?;
    let prepared = worker
        .join()
        .map_err(|_| Failure::new(1, "build_failed", "manifest build thread panicked"))??;
    reporter.progress("publishing")?;
    publication::publish(&manifest, &prepared.manifest, &locator, &prepared.locator)?;
    reporter.send(prepared.done)
}

fn prepare(roots: &[PathBuf], input: &Path, workers: NonZeroUsize) -> Result<Prepared, Failure> {
    let bytes = read_control_file(input, INPUT_BYTES).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            Failure::missing("input description does not exist")
        } else {
            Failure::new(2, "invalid_description", error.to_string())
        }
    })?;
    let description: Description = serde_json::from_slice(&bytes)
        .map_err(|error| Failure::new(2, "invalid_description", error.to_string()))?;
    let trees = roots
        .iter()
        .enumerate()
        .map(|(index, root)| open_root(root, index))
        .collect::<Result<Vec<_>, _>>()?;
    let held = trees.iter().collect::<Vec<_>>();
    let input = LayerInput {
        version: description.version,
        layers: description
            .layers
            .into_iter()
            .map(|rules| LayerRules {
                root_index: rules.root_index,
                select: rules.select,
                delete: rules.delete,
            })
            .collect(),
    };
    let mut metadata = VersionMetadata {
        game_id: &description.game_id,
        version_id: &description.version_id,
        created_at: Default::default(),
    };
    metadata.created_at.seconds = description.created_at.seconds;
    metadata.created_at.nanos = description.created_at.nanos;
    let built = build_layers_checked(&held, &input, Profile::Base, metadata, workers, check_keys)
        .map_err(layer_failure)?;

    let id = ids::manifest_id(&built.manifest);
    if built.locator.manifest_id() != &id {
        return Err(Failure::new(
            1,
            "build_failed",
            "manifest and locator IDs differ",
        ));
    }
    let mut sha256 = String::with_capacity(64);
    for byte in id {
        let _ = write!(sha256, "{byte:02x}");
    }
    let total_size: u64 = built
        .locator
        .sources()
        .iter()
        .map(|source| source.size)
        .sum();
    let done = json!({
        "type": "done",
        "sha256": sha256,
        "summary": {
            "fileCount": built.locator.sources().len(),
            "totalSize": total_size,
            "chunkCount": built.locator.chunks().len(),
        }
    });
    Ok(Prepared {
        manifest: built.manifest,
        locator: built.locator.encode(),
        done,
    })
}

fn open_root(path: &Path, index: usize) -> Result<RealTree, Failure> {
    RealTree::open_source(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => {
            Failure::new(3, "missing_input", format!("root {index} does not exist"))
        }
        ErrorKind::NotADirectory => Failure::new(
            5,
            "invalid_root",
            format!("root {index} must be a directory"),
        ),
        _ => Failure::new(
            1,
            "build_failed",
            format!("could not open root {index}: {error}"),
        ),
    })
}

#[derive(Debug)]
struct PrivateKey(String);

impl fmt::Display for PrivateKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "private signing key at {:?}", self.0)
    }
}

impl Error for PrivateKey {}

fn check_keys(scan: &InputScan<'_, RealTree>) -> Result<(), Box<dyn Error + Send + Sync>> {
    // One byte beyond the scan window shows whether a header that ends at the
    // window boundary is followed by a line end.
    let mut buffer = [0; KEY_PREFIX_BYTES + 1];
    for entry in scan.provisional_entries() {
        if entry.kind() != &InputKind::File {
            continue;
        }
        let name = entry.path().rsplit('/').next().unwrap_or_default();
        if name.eq_ignore_ascii_case("instance.key") {
            return Err(PrivateKey(entry.path().into()).into());
        }
        let read = scan.read_prefix(entry.path(), &mut buffer)?;
        let prefix = buffer.split_at(read).0;
        if is_private_key(prefix, read as u64 == entry.metadata().len) {
            return Err(PrivateKey(entry.path().into()).into());
        }
    }
    Ok(())
}

fn is_private_key(prefix: &[u8], at_eof: bool) -> bool {
    if prefix.len() == 48 && prefix.starts_with(&ED25519_PKCS8_PREFIX) {
        return true;
    }

    let is_line_end = |byte: u8| matches!(byte, b'\r' | b'\n');
    let end = if at_eof {
        prefix.len()
    } else {
        // A prefix can end in the middle of a line. Only inspect complete lines.
        prefix
            .iter()
            .rposition(|&byte| is_line_end(byte))
            .map_or(0, |index| index + 1)
    };
    prefix
        .split_at(end)
        .0
        .split(|&byte| is_line_end(byte))
        .any(is_private_key_header)
}

fn is_private_key_header(line: &[u8]) -> bool {
    const PEM_PRIVATE_KEY: &[u8] = b"PRIVATE KEY";
    const PEM_PRIVATE_KEY_SUFFIX: &[u8] = b" PRIVATE KEY";

    line.strip_prefix(b"-----BEGIN ")
        .and_then(|label| label.strip_suffix(b"-----"))
        .is_some_and(|label| {
            label
                .split(|&byte| byte == b' ')
                .all(|word| !word.is_empty() && word.iter().all(u8::is_ascii_uppercase))
                && (label == PEM_PRIVATE_KEY || label.ends_with(PEM_PRIVATE_KEY_SUFFIX))
        })
}

fn layer_failure(error: LayerError) -> Failure {
    let (code, reason) = match &error {
        LayerError::InputCheck { error, .. } if error.is::<PrivateKey>() => (6, "private_key"),
        LayerError::MissingBase | LayerError::MissingSelection { .. } => (3, "missing_input"),
        LayerError::UnsupportedVersion(_)
        | LayerError::TooManyRoots
        | LayerError::RootOrder { .. }
        | LayerError::RootCountMismatch { .. }
        | LayerError::DuplicatePath { .. }
        | LayerError::InvalidRulePath { .. } => (2, "invalid_description"),
        LayerError::Build(BuildError::InvalidManifest(diagnostic))
            if matches!(
                diagnostic.reason,
                Reason::invalid_uuid | Reason::invalid_timestamp
            ) =>
        {
            (2, "invalid_description")
        }
        _ => (1, "build_failed"),
    };
    Failure::new(code, reason, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{KEY_PREFIX_BYTES, is_private_key};

    /// A PEM begin line built at run time, so that secret scanners do not
    /// mistake these fixtures for committed keys.
    fn begin(label: &str) -> String {
        let dashes = "-".repeat(5);
        format!("{dashes}BEGIN {label}{dashes}")
    }

    fn begin_line(label: &str) -> Vec<u8> {
        format!("{}\n", begin(label)).into_bytes()
    }

    #[test]
    fn private_key_labels_must_end_with_the_private_key_words() {
        assert!(is_private_key(&begin_line("PRIVATE KEY"), true));
        assert!(is_private_key(&begin_line("OPENSSH PRIVATE KEY"), true));
        assert!(!is_private_key(&begin_line("PRIVATE KEYWORDS"), true));
        assert!(!is_private_key(&begin_line("PRIVATE KEY PAIR"), true));
    }

    #[test]
    fn a_header_ending_at_the_scan_boundary_is_detected() {
        let header = begin("PRIVATE KEY");
        let header = header.as_bytes();
        let mut prefix = vec![b'x'; KEY_PREFIX_BYTES - header.len() - 1];
        prefix.push(b'\n');
        prefix.extend_from_slice(header);
        assert_eq!(prefix.len(), KEY_PREFIX_BYTES);
        prefix.push(b'\n');
        assert!(is_private_key(&prefix, false));
        let truncated = prefix.split_at(KEY_PREFIX_BYTES).0;
        assert!(!is_private_key(truncated, false));
    }
}
