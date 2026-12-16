// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    env, fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use impluvium_engine::{
    Result,
    state::{Store, library::Library},
};
use impluvium_platform::{
    linux::{Directory, LockGuard, LockMode, RealTree},
    tree::Tree,
};

pub type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

pub struct TestRoot(pub PathBuf);

impl TestRoot {
    pub fn new() -> std::result::Result<Self, Box<dyn std::error::Error>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base =
            env::var_os("IMPLUVIUM_ENGINE_TEST_ROOT").map_or_else(env::temp_dir, PathBuf::from);
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = base.join(format!(
            "impluvium-engine-{}-{now}-{sequence}",
            std::process::id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        Ok(Self(root))
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Native {
    pub tree: RealTree,
    pub control: Directory,
    control_path: PathBuf,
}

impl Native {
    pub fn open(root: &Path) -> Result<Self> {
        let tree = RealTree::open(root)?;
        let control = tree.open_control_dir(tree.root())?;
        let control_path = root.join(".impluvium");
        Ok(Self {
            tree,
            control,
            control_path,
        })
    }

    pub fn store(&self) -> Store<'_, RealTree> {
        Store::new(&self.tree)
    }

    pub fn library(&self) -> Library<'_, RealTree, RealTree> {
        Library::new(self.store(), &self.control, &self.tree)
    }

    pub fn hold_library_lock(&self) -> Result<LockGuard> {
        Ok(self.tree.try_library_lock(LockMode::Exclusive)?)
    }

    pub fn read_raw(&self, name: &str) -> io::Result<Vec<u8>> {
        fs::read(self.control_path.join(name))
    }

    pub fn write_raw(&self, name: &str, data: &[u8]) -> io::Result<()> {
        fs::write(self.control_path.join(name), data)
    }
}
