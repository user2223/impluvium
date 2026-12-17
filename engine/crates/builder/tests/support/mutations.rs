// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    fs, io,
    num::NonZeroUsize,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, UNIX_EPOCH},
};

use impluvium_builder::{
    BuildError, Inventory, LayerInput, LayerRules, Profile, ReadErrorKind, RejectionReason,
    ResolveError, build_layers, build_manifest,
};
use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{EntryName, Metadata, ObjectId, RealTree, Tree},
};
use impluvium_protocol::{fastcdc, hash::Algorithm};

use super::{TestResult, TestRoot, blocked, blocked_result, has_source_change, manifest_build};

pub(super) enum Mutation {
    MoveDirectory {
        id: ObjectId,
        from: PathBuf,
        to: PathBuf,
    },
    SwapLink {
        source: PathBuf,
        replacement: PathBuf,
        backup: PathBuf,
    },
    ReplaceFileWithSymlink {
        source: PathBuf,
        replacement: PathBuf,
    },
    MoveFile {
        from: PathBuf,
        to: PathBuf,
    },
    MissingModificationTime {
        during_listing: bool,
    },
    ReadOrder {
        reversed: bool,
        max_read: usize,
    },
    ChangeAtFinish {
        source: PathBuf,
        reached_eof: AtomicBool,
    },
}

pub(super) struct TestTree<'a> {
    tree: &'a RealTree,
    mutation: Mutation,
    fired: AtomicBool,
}

impl<'a> TestTree<'a> {
    pub(super) fn new(tree: &'a RealTree, mutation: Mutation) -> Self {
        Self {
            tree,
            mutation,
            fired: AtomicBool::new(false),
        }
    }

    fn first_call(&self) -> bool {
        !self.fired.swap(true, Ordering::Relaxed)
    }
}

impl Tree for TestTree<'_> {
    type Dir = <RealTree as Tree>::Dir;
    type File = <RealTree as Tree>::File;
    type WriteFile = <RealTree as Tree>::WriteFile;
    type Entries = Box<dyn Iterator<Item = Result<EntryName, Error>>>;
    type MoveSource = ();

    fn root(&self) -> &Self::Dir {
        self.tree.root()
    }

    fn open_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::Dir, Error> {
        self.tree.open_dir(parent, name)
    }

    fn create_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.tree.create_dir(parent, name)
    }

    fn read_dir(&self, dir: &Self::Dir) -> Result<Self::Entries, Error> {
        if let Mutation::MoveDirectory { id, from, to } = &self.mutation
            && self.tree.dir_id(dir)? == *id
            && self.first_call()
        {
            fs::rename(from, to)?;
        }
        let mut names = self.tree.read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
        names.sort_unstable_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
        if matches!(&self.mutation, Mutation::ReadOrder { reversed: true, .. }) {
            names.reverse();
        }
        Ok(Box::new(names.into_iter().map(Ok)))
    }

    fn dir_id(&self, dir: &Self::Dir) -> Result<ObjectId, Error> {
        self.tree.dir_id(dir)
    }

    fn dir_metadata(&self, dir: &Self::Dir) -> Result<Metadata, Error> {
        self.tree.dir_metadata(dir)
    }

    fn entry_metadata(&self, parent: &Self::Dir, name: &EntryName) -> Result<Metadata, Error> {
        if let Mutation::MoveFile { from, to } = &self.mutation
            && name.as_os_str() == "donor"
            && self.first_call()
        {
            fs::rename(from, to)?;
        }
        if matches!(&self.mutation, Mutation::MoveDirectory { .. }) {
            assert_ne!(name.as_os_str(), "outside-payload");
        }
        let mut metadata = self.tree.entry_metadata(parent, name)?;
        if matches!(
            &self.mutation,
            Mutation::MissingModificationTime {
                during_listing: true
            }
        ) && name.as_os_str() == "file"
        {
            metadata.modified_ns = None;
        }
        Ok(metadata)
    }

    fn read_link(&self, parent: &Self::Dir, name: &EntryName) -> Result<PathBuf, Error> {
        if let Mutation::SwapLink {
            source,
            replacement,
            backup,
        } = &self.mutation
            && name.as_os_str() == "link"
            && self.first_call()
        {
            fs::rename(source, backup)?;
            fs::rename(replacement, source)?;
            let target = self.tree.read_link(parent, name);
            fs::rename(source, replacement)?;
            fs::rename(backup, source)?;
            return target;
        }
        self.tree.read_link(parent, name)
    }

    fn open_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::File, Error> {
        if let Mutation::ReplaceFileWithSymlink {
            source,
            replacement,
        } = &self.mutation
            && source.file_name() == Some(name.as_os_str())
            && self.first_call()
        {
            fs::rename(replacement, source)?;
        }
        if let Mutation::ChangeAtFinish {
            source,
            reached_eof,
        } = &self.mutation
            && reached_eof.load(Ordering::Relaxed)
            && self.first_call()
        {
            fs::write(source, b"changed and longer")?;
        }
        self.tree.open_file(parent, name)
    }

    fn open_file_for_write(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
    ) -> Result<Self::WriteFile, Error> {
        self.tree.open_file_for_write(parent, name)
    }

    fn create_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::WriteFile, Error> {
        self.tree.create_file(parent, name)
    }

    fn file_metadata(&self, file: &Self::File) -> Result<Metadata, Error> {
        let mut metadata = self.tree.file_metadata(file)?;
        if matches!(&self.mutation, Mutation::MissingModificationTime { .. }) {
            metadata.modified_ns = None;
        }
        Ok(metadata)
    }

    fn read_at(&self, file: &Self::File, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        let buffer = if let Mutation::ReadOrder { max_read, .. } = &self.mutation {
            buffer.split_at_mut(buffer.len().min(*max_read)).0
        } else {
            buffer
        };
        let count = self.tree.read_at(file, offset, buffer)?;
        if count == 0
            && let Mutation::ChangeAtFinish { reached_eof, .. } = &self.mutation
        {
            reached_eof.store(true, Ordering::Relaxed);
        }
        Ok(count)
    }

    fn write_at(&self, file: &Self::WriteFile, offset: u64, data: &[u8]) -> Result<usize, Error> {
        self.tree.write_at(file, offset, data)
    }

    fn set_len(&self, file: &Self::WriteFile, len: u64) -> Result<(), Error> {
        self.tree.set_len(file, len)
    }

    fn set_unix_mode(&self, file: &Self::WriteFile, mode: u32) -> Result<(), Error> {
        self.tree.set_unix_mode(file, mode)
    }

    fn sync_file(&self, file: &Self::WriteFile) -> Result<(), Error> {
        self.tree.sync_file(file)
    }

    fn sync_dir(&self, dir: &Self::Dir) -> Result<(), Error> {
        self.tree.sync_dir(dir)
    }

    fn remove_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.tree.remove_file(parent, name)
    }

    fn remove_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.tree.remove_dir(parent, name)
    }

    fn free_space(&self, dir: &Self::Dir) -> Result<u64, Error> {
        self.tree.free_space(dir)
    }
}

fn set_old_modification_time(path: &Path) -> std::io::Result<()> {
    fs::File::open(path)?.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000))
}

#[test]
fn directory_moved_out_while_listing_blocks_inventory() -> TestResult {
    let root = TestRoot::new()?;
    let outside = TestRoot::new()?;
    root.file("moved/outside-payload", b"payload")?;
    set_old_modification_time(&root.0)?;
    let tree = RealTree::open(&root.0)?;
    let name = EntryName::new("moved")?;
    let destination = outside.0.join("moved");
    let wrapped = TestTree::new(
        &tree,
        Mutation::MoveDirectory {
            id: tree.entry_metadata(tree.root(), &name)?.id,
            from: root.0.join("moved"),
            to: destination.clone(),
        },
    );
    let report = blocked(&wrapped, Profile::Base)?;
    assert!(fs::metadata(destination.join("outside-payload"))?.is_file());
    assert!(has_source_change(&report, "moved"));
    Ok(())
}

#[test]
fn temporary_symlink_swap_blocks_inventory() -> TestResult {
    let root = TestRoot::new()?;
    let outside = TestRoot::new()?;
    let link = root.0.join("link");
    let replacement = outside.0.join("replacement");
    symlink("initial", &link)?;
    symlink("changed", &replacement)?;
    set_old_modification_time(&root.0)?;
    let tree = RealTree::open(&root.0)?;
    let wrapped = TestTree::new(
        &tree,
        Mutation::SwapLink {
            source: link.clone(),
            replacement,
            backup: outside.0.join("backup"),
        },
    );
    let report = blocked(&wrapped, Profile::Base)?;
    assert!(wrapped.fired.load(Ordering::Relaxed));
    assert_eq!(fs::read_link(link)?, Path::new("initial"));
    assert!(has_source_change(&report, "link"));
    Ok(())
}

#[test]
fn file_moved_into_finished_directory_blocks_inventory_at_finish() -> TestResult {
    let root = TestRoot::new()?;
    fs::create_dir(root.0.join("closed"))?;
    root.file("donor/file", b"payload")?;
    set_old_modification_time(&root.0.join("closed"))?;
    let tree = RealTree::open(&root.0)?;
    let destination = root.0.join("closed/file");
    let wrapped = TestTree::new(
        &tree,
        Mutation::MoveFile {
            from: root.0.join("donor/file"),
            to: destination.clone(),
        },
    );
    let scan = Inventory::begin(&wrapped, Profile::Base)?;
    assert!(fs::metadata(destination)?.is_file());
    assert_eq!(scan.provisional_entries().len(), 2);
    let report = blocked_result(scan.finish())?;
    assert!(has_source_change(&report, "closed"));
    Ok(())
}

#[test]
fn missing_modification_time_blocks_inventory_and_reads() -> TestResult {
    let root = TestRoot::new()?;
    root.file("file", b"payload")?;
    let tree = RealTree::open(&root.0)?;
    for during_listing in [true, false] {
        let wrapped = TestTree::new(&tree, Mutation::MissingModificationTime { during_listing });
        let report = blocked(&wrapped, Profile::Base)?;
        assert!(report.rejections().iter().any(|rejection| {
            rejection.path == Path::new("file")
                && matches!(&rejection.reason, RejectionReason::Tree(error)
                    if error.kind() == ErrorKind::NotAvailable)
        }));
        if !during_listing {
            let scan = Inventory::begin(&wrapped, Profile::Base)?;
            let result = scan.read_file("file", &mut [0; 4], |_| Ok(()));
            assert!(
                matches!(result, Err(error) if matches!(&error.kind, ReadErrorKind::Tree(tree)
                if tree.kind() == ErrorKind::NotAvailable))
            );
        }
    }
    Ok(())
}

#[test]
fn traversal_order_worker_count_and_short_reads_preserve_payload_and_ids() -> TestResult {
    let root = TestRoot::new()?;
    let bytes: Vec<_> = (0..(2 * fastcdc::MAX + 37))
        .map(|index| (index % 251) as u8)
        .collect();
    root.file("z/large", &bytes)?;
    root.file("a/large", &bytes)?;
    root.file("a/small", b"small")?;
    root.file("root", b"root")?;
    root.file("z/empty", b"")?;
    let tree = RealTree::open(&root.0)?;
    let forward = TestTree::new(
        &tree,
        Mutation::ReadOrder {
            reversed: false,
            max_read: usize::MAX,
        },
    );
    let backward = TestTree::new(
        &tree,
        Mutation::ReadOrder {
            reversed: true,
            max_read: 8191,
        },
    );
    let forward_payload = build_manifest(
        &forward,
        Profile::Base,
        manifest_build::metadata(),
        NonZeroUsize::MIN,
    )?;
    set_old_modification_time(&root.0.join("z/large"))?;
    let workers = NonZeroUsize::new(4).ok_or_else(|| io::Error::other("missing workers"))?;
    let backward_payload = build_manifest(
        &backward,
        Profile::Base,
        manifest_build::metadata(),
        workers,
    )?;
    assert_eq!(forward_payload, backward_payload);
    let first = manifest_build::decode(&forward_payload)?;
    let second = manifest_build::decode(&backward_payload)?;
    assert!(
        first
            .chunks
            .iter()
            .map(|chunk| &chunk.id)
            .eq(second.chunks.iter().map(|chunk| &chunk.id))
    );
    Ok(())
}

#[test]
fn source_change_during_final_verification_blocks_manifest() -> TestResult {
    let root = TestRoot::new()?;
    root.file("file", b"payload")?;
    let tree = RealTree::open(&root.0)?;
    let wrapped = TestTree::new(
        &tree,
        Mutation::ChangeAtFinish {
            source: root.0.join("file"),
            reached_eof: AtomicBool::new(false),
        },
    );
    let output = build_manifest(
        &wrapped,
        Profile::Base,
        manifest_build::metadata(),
        NonZeroUsize::MIN,
    );
    assert!(wrapped.fired.load(Ordering::Relaxed));
    assert!(
        matches!(output, Err(BuildError::Inventory(report)) if has_source_change(&report, "file"))
    );
    Ok(())
}

#[test]
fn symlink_swap_between_stat_and_open_reports_library_changed() -> TestResult {
    let root = TestRoot::new()?;
    let body = b"payload";
    root.file("file", body)?;
    let tree = RealTree::open(&root.0)?;
    let input = LayerInput {
        version: LayerInput::VERSION,
        layers: vec![LayerRules::all(0)],
    };
    let build = build_layers(
        &[&tree],
        &input,
        Profile::Base,
        manifest_build::metadata(),
        NonZeroUsize::MIN,
    )?;
    let replacement = root.0.join("replacement");
    symlink("missing", &replacement)?;
    let wrapped = TestTree::new(
        &tree,
        Mutation::ReplaceFileWithSymlink {
            source: root.0.join("file"),
            replacement,
        },
    );
    let id = Algorithm::Sha256.digest(body);
    let result = build.locator.resolve(&[&wrapped], &id);
    assert!(wrapped.fired.load(Ordering::Relaxed));
    let open = tree.open_file(tree.root(), &EntryName::new("file")?);
    assert!(matches!(open, Err(error) if error.kind() == ErrorKind::InvalidInput));
    assert!(matches!(result, Err(ResolveError::LibraryChanged)));
    Ok(())
}
