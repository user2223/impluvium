// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{ffi::OsString, fmt, path::PathBuf};

use impluvium_platform::{
    error::Error as TreeError,
    tree::{EntryKind, EntryName, Tree},
};
use impluvium_protocol::{
    decode::Diagnostic,
    manifest::Profile,
    path::{self, WindowsPaths, WindowsVariant},
};

use crate::{
    input::{InputEntry, InputKind},
    snapshot::{Snapshot, source_changed},
};

pub const MAX_REPORTED_REJECTIONS: usize = 64;

/// A blocked source inventory with a bounded sample of the rejections.
#[derive(Debug, Default)]
pub struct InventoryError {
    rejections: Vec<Rejection>,
    omitted: usize,
}

impl InventoryError {
    pub(crate) fn single(path: impl Into<PathBuf>, reason: RejectionReason) -> Self {
        let mut report = Self::default();
        report.push(path, reason);
        report
    }

    pub fn rejections(&self) -> &[Rejection] {
        &self.rejections
    }

    pub fn omitted(&self) -> usize {
        self.omitted
    }

    fn push(&mut self, path: impl Into<PathBuf>, reason: RejectionReason) {
        if self.rejections.len() < MAX_REPORTED_REJECTIONS {
            self.rejections.push(Rejection {
                path: path.into(),
                reason,
            });
        } else {
            self.omitted += 1;
        }
    }
}

impl fmt::Display for InventoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("source inventory blocked")?;
        for rejection in &self.rejections {
            write!(formatter, "\n{:?}: {}", rejection.path, rejection.reason)?;
        }
        if self.omitted > 0 {
            write!(formatter, "\n{} additional rejections", self.omitted)?;
        }
        Ok(())
    }
}

impl std::error::Error for InventoryError {}

#[derive(Debug)]
pub struct Rejection {
    /// Root-relative native path. An empty path denotes the root itself.
    pub path: PathBuf,
    pub reason: RejectionReason,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum RejectionReason {
    NonUtf8Name,
    InvalidPath(Diagnostic),
    NonUtf8LinkTarget,
    UnsafeLink(Diagnostic),
    UnsupportedType,
    SourceChanged,
    ReadFailed,
    Tree(TreeError),
}

impl fmt::Display for RejectionReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonUtf8Name => formatter.write_str("name is not UTF-8"),
            Self::InvalidPath(diagnostic) => {
                write!(formatter, "invalid path ({:?})", diagnostic.reason)
            }
            Self::NonUtf8LinkTarget => formatter.write_str("unsafe link (target is not UTF-8)"),
            Self::UnsafeLink(diagnostic) => {
                write!(formatter, "unsafe link ({:?})", diagnostic.reason)
            }
            Self::UnsupportedType => formatter.write_str("unsupported file type"),
            Self::SourceChanged => formatter.write_str("source changed"),
            Self::ReadFailed => formatter.write_str("file read failed"),
            Self::Tree(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl From<TreeError> for RejectionReason {
    fn from(error: TreeError) -> Self {
        if source_changed(&error) {
            Self::SourceChanged
        } else {
            Self::Tree(error)
        }
    }
}

struct Directory<T: Tree + ?Sized> {
    path: String,
    handle: Option<T::Dir>,
    snapshot: Snapshot,
    entries: T::Entries,
}

pub(crate) fn collect<T: Tree + ?Sized>(
    tree: &T,
    profile: Profile,
) -> Result<(Snapshot, Vec<InputEntry>), InventoryError> {
    let root_snapshot = tree
        .dir_metadata(tree.root())
        .and_then(Snapshot::capture)
        .map_err(|error| InventoryError::single("", error.into()))?;
    let mut report = InventoryError::default();
    let mut entries = walk(tree, root_snapshot, &mut report);
    if !report.rejections.is_empty() {
        return Err(report);
    }
    entries.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    let variant = match profile {
        Profile::Base => return Ok((root_snapshot, entries)),
        Profile::WindowsPublication => WindowsVariant::Publication,
        Profile::WindowsInstallation => WindowsVariant::Installation,
    };
    {
        let mut paths = WindowsPaths::default();
        for entry in &mut entries {
            let symlink = matches!(entry.kind, InputKind::Symlink { .. });
            match paths.check(&entry.path, symlink, variant) {
                Ok(warning) => entry.warning = warning,
                Err(diagnostic) => {
                    let reason = if diagnostic.field == "Entry.type" {
                        RejectionReason::UnsafeLink(diagnostic)
                    } else {
                        RejectionReason::InvalidPath(diagnostic)
                    };
                    report.push(entry.path.as_str(), reason);
                }
            }
        }
    }
    if report.rejections.is_empty() {
        Ok((root_snapshot, entries))
    } else {
        Err(report)
    }
}

fn walk<T: Tree + ?Sized>(
    tree: &T,
    root_snapshot: Snapshot,
    report: &mut InventoryError,
) -> Vec<InputEntry> {
    let root_entries = match open_entries(tree, tree.root(), root_snapshot) {
        Ok(entries) => entries,
        Err(error) => {
            report.push("", error.into());
            return Vec::new();
        }
    };
    let mut directories = vec![Directory::<T> {
        path: String::new(),
        handle: None,
        snapshot: root_snapshot,
        entries: root_entries,
    }];
    let mut entries = Vec::new();
    while let Some(directory) = directories.last_mut() {
        let parent = directory.handle.as_ref().unwrap_or_else(|| tree.root());
        let Some(name) = directory.entries.next() else {
            if let Err(error) = tree
                .dir_metadata(parent)
                .and_then(|current| directory.snapshot.check(current))
            {
                report.push(directory.path.as_str(), error.into());
                break;
            }
            directories.pop();
            continue;
        };
        let name = match name {
            Ok(name) => name,
            Err(error) if source_changed(&error) => {
                report.push(directory.path.as_str(), RejectionReason::SourceChanged);
                break;
            }
            Err(error) => {
                report.push(directory.path.as_str(), error.into());
                continue;
            }
        };
        let path = match entry_path(&directory.path, &name) {
            Ok(path) => path,
            Err(Rejection { path, reason }) => {
                report.push(path, reason);
                continue;
            }
        };
        match inspect(tree, parent, directory.snapshot, &name, &path) {
            Ok(Observed {
                kind,
                snapshot,
                child,
            }) => {
                if let Some((handle, names)) = child {
                    directories.push(Directory::<T> {
                        path: path.clone(),
                        handle: Some(handle),
                        snapshot,
                        entries: names,
                    });
                }
                entries.push(InputEntry {
                    path,
                    kind,
                    snapshot,
                    warning: None,
                });
            }
            Err(RejectionReason::SourceChanged) => {
                report.push(path, RejectionReason::SourceChanged);
                break;
            }
            Err(reason) => report.push(path, reason),
        }
    }
    entries
}

fn open_entries<T: Tree + ?Sized>(
    tree: &T,
    directory: &T::Dir,
    snapshot: Snapshot,
) -> Result<T::Entries, TreeError> {
    let entries = tree.read_dir(directory);
    snapshot.check(tree.dir_metadata(directory)?)?;
    entries
}

fn entry_path(parent: &str, name: &EntryName) -> Result<String, Rejection> {
    let mut path = OsString::from(parent);
    if !parent.is_empty() {
        path.push("/");
    }
    path.push(name.as_os_str());
    validate_path(path)
}

fn validate_path(path: OsString) -> Result<String, Rejection> {
    let path = path.into_string().map_err(|path| Rejection {
        path: path.into(),
        reason: RejectionReason::NonUtf8Name,
    })?;
    if let Err(diagnostic) = path::validate_base(&path, "Entry.path") {
        return Err(Rejection {
            path: path.into(),
            reason: RejectionReason::InvalidPath(diagnostic),
        });
    }
    Ok(path)
}

struct Observed<T: Tree + ?Sized> {
    kind: InputKind,
    snapshot: Snapshot,
    child: Option<(T::Dir, T::Entries)>,
}

fn inspect<T: Tree + ?Sized>(
    tree: &T,
    parent: &T::Dir,
    parent_snapshot: Snapshot,
    name: &EntryName,
    path: &str,
) -> Result<Observed<T>, RejectionReason> {
    let snapshot = Snapshot::capture(tree.entry_metadata(parent, name)?)?;
    let mut child = None;
    let kind = match snapshot.metadata().kind {
        EntryKind::File => InputKind::File,
        EntryKind::Directory => {
            let handle = snapshot.open_directory(tree, parent, name)?;
            parent_snapshot.check(tree.dir_metadata(parent)?)?;
            let names = open_entries(tree, &handle, snapshot);
            parent_snapshot.check(tree.dir_metadata(parent)?)?;
            snapshot.check(tree.entry_metadata(parent, name)?)?;
            let names = names?;
            child = Some((handle, names));
            InputKind::Directory
        }
        EntryKind::Symlink => {
            let target = snapshot
                .read_link(tree, parent, parent_snapshot, name)?
                .into_os_string()
                .into_string()
                .map_err(|_| RejectionReason::NonUtf8LinkTarget)?;
            path::validate_symlink(path, &target).map_err(RejectionReason::UnsafeLink)?;
            InputKind::Symlink { target }
        }
        EntryKind::Other => return Err(RejectionReason::UnsupportedType),
    };
    Ok(Observed {
        kind,
        snapshot,
        child,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use impluvium_protocol::decode::Reason;

    #[test]
    fn protocol_base_path_cases() {
        // The protocol conformance cases include inputs that a directory cannot represent.
        use Reason::*;
        for (path, expected) in [
            ("bin/game".into(), None),
            ("".into(), Some(path_empty)),
            ("/a".into(), Some(path_absolute)),
            ("C:a".into(), Some(path_drive_prefix)),
            ("a//b".into(), Some(path_empty_component)),
            ("a/./b".into(), Some(path_dot_component)),
            ("a/../b".into(), Some(path_dot_component)),
            ("a\\b".into(), Some(path_forbidden_character)),
            ("a\u{80}".into(), Some(path_forbidden_character)),
            ("a".repeat(255), None),
            ("a".repeat(256), Some(path_component_too_long)),
            ("é".repeat(127), None),
            ("é".repeat(128), Some(path_component_too_long)),
        ] {
            match validate_path(OsString::from(path.as_str())) {
                Ok(value) => {
                    assert_eq!(value, path);
                    assert_eq!(expected, None);
                    for variant in [WindowsVariant::Publication, WindowsVariant::Installation] {
                        assert_eq!(
                            WindowsPaths::default().check(&value, false, variant),
                            Ok(None)
                        );
                    }
                }
                Err(rejection) => {
                    assert!(
                        matches!(rejection.reason, RejectionReason::InvalidPath(diagnostic)
                        if Some(diagnostic.reason) == expected)
                    );
                }
            }
        }
    }
}
