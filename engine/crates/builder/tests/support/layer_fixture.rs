// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{fs, io, os::unix::fs::symlink};

use impluvium_protocol::fastcdc;

use super::TestRoot;

pub(super) const MIDDLE_SELECT: &[&str] = &["middle/big", "replace", "remove"];
pub(super) const MIDDLE_DELETE: &[&str] = &["remove"];
pub(super) const PATHS: &[&str] = &[
    "base",
    "empty",
    "empty-dir",
    "link",
    "middle/big",
    "newest",
    "newest-copy",
    "remove-sibling",
    "replace",
];
pub(super) const PROVIDERS: &[(&str, u32)] = &[
    ("base", 0),
    ("empty", 2),
    ("middle/big", 1),
    ("newest", 2),
    ("newest-copy", 2),
    ("remove-sibling", 0),
    ("replace", 1),
];

pub(super) fn layer_roots() -> io::Result<[TestRoot; 3]> {
    let base = TestRoot::new()?;
    let middle = TestRoot::new()?;
    let newest = TestRoot::new()?;
    let large: Vec<_> = (0..(2 * fastcdc::MAX + 37))
        .map(|index| (index % 251) as u8)
        .collect();
    base.file("base", b"from the base")?;
    base.file("replace", b"old")?;
    base.file("remove/old", b"removed")?;
    base.file("remove-sibling", b"kept")?;
    middle.file("middle/big", &large)?;
    middle.file("replace", b"new")?;
    middle.file("remove/new", b"also removed")?;
    middle.file("ignored", b"unselected")?;
    newest.file("newest", b"from the newest layer")?;
    newest.file("newest-copy", &large)?;
    newest.file("empty", b"")?;
    fs::create_dir(newest.0.join("empty-dir"))?;
    symlink("replace", newest.0.join("link"))?;
    Ok([base, middle, newest])
}
