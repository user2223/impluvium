// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Inventory and durable copying for the DATA paths registered by a format.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Component, Path};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{BackupError, DATA_MARKER_FILE, Deadline, INSTANCE_KEY_FILE, files, io_error};
use crate::start_guard::compatibility::hex;

/// File-system operations at the durability boundary of a set.
pub(super) trait BackupFilesystem: Sync {
    fn create_file(&self, path: &Path) -> io::Result<File> {
        #[cfg(test)]
        files::test_hook::before_write()?;
        files::create_new_private(path)
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        files::create_private_dir(path)
    }

    fn set_modified(&self, file: &File, modified: SystemTime) -> io::Result<()> {
        file.set_modified(modified)
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }

    fn sync_file(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }

    fn seal_file(&self, path: &Path) -> io::Result<()> {
        files::restrict_file(path)?;
        self.sync_file(&File::open(path)?)
    }

    fn link(&self, target: &Path, path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, path)
        }
        #[cfg(not(unix))]
        {
            let _ = (target, path);
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    fn sync_dir(&self, path: &Path) -> io::Result<()> {
        files::sync_dir(path)
    }

    fn rename(&self, source: &Path, target: &Path) -> io::Result<()> {
        fs::rename(source, target)
    }
}

pub(super) struct LocalFilesystem;
impl BackupFilesystem for LocalFilesystem {}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub name: String,
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mtime_ns: Option<i128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    File,
    Directory,
    Symlink,
}

impl Entry {
    fn new(path: &Path, kind: Kind) -> Self {
        Self {
            name: path_text(path),
            kind,
            size: None,
            mtime_ns: None,
            sha256: None,
            target: None,
        }
    }
}

/// Encode the raw Linux path bytes without losing non-UTF-8 names or confusing them with escapes.
fn path_text(path: &Path) -> String {
    let mut text = String::new();
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'/') {
            text.push(char::from(byte));
        } else {
            write!(text, "%{byte:02X}").expect("writing to a String succeeds");
        }
    }
    text
}

#[derive(Eq, PartialEq)]
struct Stat {
    size: u64,
    modified: SystemTime,
}

impl Stat {
    fn read(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?,
        })
    }

    fn mtime_ns(&self) -> i128 {
        // A SystemTime duration holds u64 seconds, which fits in i128 nanoseconds.
        match self.modified.duration_since(UNIX_EPOCH) {
            Ok(time) => time.as_nanos() as i128,
            Err(error) => -(error.duration().as_nanos() as i128),
        }
    }
}

fn metadata(path: &Path) -> Result<Metadata, BackupError> {
    fs::symlink_metadata(path).map_err(io_error("inspect a backup file or directory"))
}

pub(super) fn require_regular(path: &Path) -> Result<(), BackupError> {
    if metadata(path)?.is_file() {
        Ok(())
    } else {
        Err(BackupError::InvalidSet("a required file is not regular"))
    }
}

/// Hash one regular file, optionally writing a new copy. Both source stat reads use the
/// same open handle. The set inventory later reads the copy back after it has been synced.
pub(super) fn regular(
    path: &Path,
    name: &Path,
    copy: Option<(&dyn BackupFilesystem, &Path)>,
    deadline: &Deadline,
) -> Result<Entry, BackupError> {
    require_regular(path)?;
    let mut source = File::open(path).map_err(io_error("open a backup file"))?;
    let before = Stat::read(&source).map_err(io_error("read file metadata before copying"))?;
    let mut target = copy
        .map(|(fs, path)| fs.create_file(path).map(|file| (fs, file)))
        .transpose()
        .map_err(io_error("create a file in the set"))?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = [0; 32 * 1024];
    loop {
        deadline.check()?;
        let read = source
            .read(&mut buffer)
            .map_err(io_error("read a backup file"))?;
        if read == 0 {
            break;
        }
        let bytes = &buffer[..read];
        hash.update(bytes);
        size += read as u64;
        if let Some((fs, file)) = &mut target {
            fs.write(file, bytes)
                .map_err(io_error("copy a backup file"))?;
        }
    }
    let after = Stat::read(&source).map_err(io_error("read file metadata after copying"))?;
    if before != after || size != before.size {
        return Err(BackupError::StatMismatch);
    }
    if let Some((fs, target)) = target {
        fs.set_modified(&target, before.modified)
            .map_err(io_error("set the copy modification time"))?;
        fs.sync_file(&target)
            .map_err(io_error("flush the file copy"))?;
    }

    let mut entry = Entry::new(name, Kind::File);
    entry.size = Some(before.size);
    entry.mtime_ns = Some(before.mtime_ns());
    entry.sha256 = Some(hex(&hash.finalize()));
    Ok(entry)
}

/// Each registered root is a real directory immediately below DATA. No other DATA entries
/// are enumerated, so backup output and external library roots stay outside the walk.
pub(super) fn inventory(
    data: &Path,
    roots: &[&str],
    copy: Option<(&dyn BackupFilesystem, &Path)>,
    deadline: &Deadline,
) -> Result<Vec<Entry>, BackupError> {
    let mut entries = Vec::new();
    for name in [INSTANCE_KEY_FILE, DATA_MARKER_FILE] {
        let copy_path = copy.map(|(fs, dest)| (fs, dest.join(name)));
        entries.push(regular(
            &data.join(name),
            Path::new(name),
            copy_path.as_ref().map(|(fs, path)| (*fs, path.as_path())),
            deadline,
        )?);
    }
    for root in roots {
        let root = Path::new(root);
        if root.file_name() != Some(root.as_os_str())
            || root == Path::new(files::BACKUPS_DIR)
            || !metadata(&data.join(root))?.is_dir()
        {
            return Err(BackupError::InvalidSet("a registered DATA root is invalid"));
        }
        walk(data, root, root, copy, deadline, &mut entries)?;
    }
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn walk(
    data: &Path,
    root: &Path,
    name: &Path,
    copy: Option<(&dyn BackupFilesystem, &Path)>,
    deadline: &Deadline,
    entries: &mut Vec<Entry>,
) -> Result<(), BackupError> {
    deadline.check()?;
    let source = data.join(name);
    let kind = metadata(&source)?.file_type();
    let target = copy.map(|(fs, dest)| (fs, dest.join(name)));
    if kind.is_file() {
        entries.push(regular(
            &source,
            name,
            target.as_ref().map(|(fs, path)| (*fs, path.as_path())),
            deadline,
        )?);
    } else if kind.is_dir() {
        if let Some((fs, path)) = &target {
            fs.create_dir(path)
                .map_err(io_error("create a DATA directory in the set"))?;
        }
        entries.push(Entry::new(name, Kind::Directory));
        for child in fs::read_dir(source).map_err(io_error("list a DATA directory"))? {
            let child = child.map_err(io_error("read a DATA directory entry"))?;
            walk(
                data,
                root,
                &name.join(child.file_name()),
                copy,
                deadline,
                entries,
            )?;
        }
        if let Some((fs, path)) = target {
            fs.sync_dir(&path)
                .map_err(io_error("flush a DATA directory in the set"))?;
        }
    } else if kind.is_symlink() {
        let link = fs::read_link(source).map_err(io_error("read a DATA symlink"))?;
        check_link(root, name, &link)?;
        let mut entry = Entry::new(name, Kind::Symlink);
        entry.sha256 = Some(hex(&Sha256::digest(link.as_os_str().as_encoded_bytes())));
        entry.target = Some(path_text(&link));
        entries.push(entry);
        if let Some((fs, path)) = target {
            fs.link(&link, &path)
                .map_err(io_error("copy a DATA symlink"))?;
        }
    } else {
        return Err(BackupError::InvalidSet(
            "a DATA tree contains an unsupported file type",
        ));
    }
    Ok(())
}

fn check_link(root: &Path, name: &Path, target: &Path) -> Result<(), BackupError> {
    let mut depth = name
        .strip_prefix(root)
        .expect("a path in the root")
        .components()
        .count()
        - 1;
    let mut descended = false;
    for component in target.components() {
        match component {
            Component::Normal(_) => descended = true,
            Component::CurDir => {}
            Component::ParentDir if !descended && depth > 0 => depth -= 1,
            // A parent component after a descent could traverse another symlink.
            _ => {
                return Err(BackupError::InvalidSet(
                    "a DATA symlink is outside the permitted paths",
                ));
            }
        }
    }
    Ok(())
}

/// Verify and seal command output without following any links. The caller has already
/// checked the manifest and inventory, including symlink confinement.
pub(super) fn sync_set(
    filesystem: &dyn BackupFilesystem,
    path: &Path,
    deadline: &Deadline,
) -> Result<(), BackupError> {
    for entry in fs::read_dir(path).map_err(io_error("list the set directory"))? {
        deadline.check()?;
        let child = entry
            .map_err(io_error("read a set directory entry"))?
            .path();
        let metadata = metadata(&child)?;
        let kind = metadata.file_type();
        if kind.is_dir() {
            sync_set(filesystem, &child, deadline)?;
        } else if kind.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.nlink() != 1 {
                    return Err(BackupError::InvalidSet("a set file has another hard link"));
                }
            }
            filesystem
                .seal_file(&child)
                .map_err(io_error("restrict and flush a set file"))?;
        }
    }
    files::restrict_dir(path).map_err(io_error("restrict a set directory"))?;
    filesystem
        .sync_dir(path)
        .map_err(io_error("flush a set directory"))
}

pub(super) fn check_top_level(path: &Path, roots: &[&str]) -> Result<(), BackupError> {
    if !metadata(path)?.is_dir() {
        return Err(BackupError::InvalidSet("the set path is not a directory"));
    }
    let mut allowed: Vec<OsString> = roots
        .iter()
        .copied()
        .chain([
            INSTANCE_KEY_FILE,
            DATA_MARKER_FILE,
            super::DUMP_FILE,
            super::MANIFEST_FILE,
        ])
        .map(OsString::from)
        .collect();
    let mut actual = fs::read_dir(path)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<io::Result<Vec<_>>>()
        })
        .map_err(io_error("read the set contents"))?;
    allowed.sort_unstable();
    actual.sort_unstable();
    if allowed != actual {
        return Err(BackupError::InvalidSet(
            "the set has missing or unexpected entries",
        ));
    }
    Ok(())
}
