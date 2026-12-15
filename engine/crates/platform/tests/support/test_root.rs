// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{env, fs, io, path::PathBuf, process};

pub(super) fn test_root_override() -> Option<PathBuf> {
    env::var_os("IMPLUVIUM_PLATFORM_TEST_ROOT").map(PathBuf::from)
}

pub(super) struct TestRoot(pub(super) PathBuf);

impl TestRoot {
    pub(super) fn new() -> io::Result<Self> {
        let base = test_root_override().unwrap_or_else(env::temp_dir);
        for attempt in 0..100 {
            let path = base.join(format!("impluvium-tree-{}-{attempt}", process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
