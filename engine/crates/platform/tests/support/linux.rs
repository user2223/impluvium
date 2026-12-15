// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    os::unix::{
        fs::{FileTypeExt, OpenOptionsExt, PermissionsExt, symlink},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use impluvium_platform::linux::{LockGuard, LockMode};

use super::{
    EntryKind, EntryName, Error, ErrorKind, RealTree, TestRoot, Tree, assert_kind, lookup_outcomes,
    move_to_empty_target, preserve_occupied_target, read_contents, readable_lookup_outcomes,
    sync_directories, sync_file_and_parent, sync_move_parents, test_root::test_root_override,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn test_root() -> io::Result<TestRoot> {
    let root = TestRoot::new()?;
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700))?;
    Ok(root)
}

fn make_dir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[test]
fn native_connection_and_probes_leave_no_entries() -> TestResult {
    let root = test_root()?;
    assert_kind(RealTree::open(&root.0.join("missing")), ErrorKind::NotFound);
    let tree = RealTree::open(&root.0)?;
    assert!(fs::read_dir(&root.0)?.next().transpose()?.is_none());
    let probe = tree.probe_root()?;
    println!("Root capabilities: {probe:?}");
    assert_eq!(probe.mount, tree.root_mount());
    if test_root_override().is_none() {
        assert!(probe.symlinks, "the default test root needs symlinks");
        assert!(
            probe.timestamp_resolution_ns.is_some(),
            "the default test filesystem has a measurable timestamp resolution"
        );
    }
    if let Some(resolution) = probe.timestamp_resolution_ns {
        assert!(resolution > 0);
    }
    assert!(fs::read_dir(&root.0)?.next().transpose()?.is_none());
    make_dir(&root.0.join("case-sample"))?;
    let case_sensitive = match fs::symlink_metadata(root.0.join("CASE-SAMPLE")) {
        Ok(_) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => return Err(error.into()),
    };
    assert_eq!(probe.case_sensitive, case_sensitive);
    assert!(tree.free_space(tree.root())? > 0);
    Ok(())
}

#[test]
fn native_lookups_distinguish_absence_and_denial() -> TestResult {
    let root = test_root()?;
    let restricted_path = root.0.join("restricted");
    make_dir(&restricted_path)?;
    fs::write(root.0.join("present"), b"readable")?;
    fs::write(restricted_path.join("present"), b"restricted")?;
    let tree = RealTree::open(&root.0)?;
    let parent = tree.root();
    let restricted = tree.open_dir(parent, &EntryName::new("restricted")?)?;
    fs::set_permissions(&restricted_path, fs::Permissions::from_mode(0o0))?;

    let result = match fs::File::open(restricted_path.join("present")) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            lookup_outcomes(&tree, parent, &restricted)
        }
        Ok(_) => {
            eprintln!(
                "Skipping permission-denial assertions because this process bypasses mode bits"
            );
            readable_lookup_outcomes(&tree, parent)
        }
        Err(error) => Err(error.into()),
    };
    fs::set_permissions(restricted_path, fs::Permissions::from_mode(0o700))?;
    result?;
    Ok(())
}

#[test]
fn native_moves_follow_the_shared_contract() -> TestResult {
    let root = test_root()?;
    let destination_path = root.0.join("destination");
    make_dir(&destination_path)?;
    fs::write(root.0.join("present"), b"source")?;
    fs::write(destination_path.join("present"), b"destination")?;
    let tree = RealTree::open(&root.0)?;
    let source = tree.root();
    let destination = tree.open_dir(source, &EntryName::new("destination")?)?;
    preserve_occupied_target(&tree, source, &destination)?;
    move_to_empty_target(&tree, source, &destination)?;
    sync_move_parents(&tree, source, &destination)?;
    Ok(())
}

#[test]
fn native_move_rejects_moving_a_directory_into_its_child() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    let parent = tree.root();
    let source = EntryName::new("source")?;
    let child = EntryName::new("child")?;
    let target = EntryName::new("target")?;
    tree.create_dir(parent, &source)?;
    let source_dir = tree.open_dir(parent, &source)?;
    tree.create_dir(&source_dir, &child)?;
    let child_dir = tree.open_dir(&source_dir, &child)?;
    let (binding, original) = tree.bind_move_source(parent, &source)?;

    assert_kind(
        tree.move_no_replace(&binding, &child_dir, &target),
        ErrorKind::InvalidInput,
    );
    assert_eq!(tree.entry_metadata(parent, &source)?.id, original.id);
    assert_kind(
        tree.entry_metadata(&child_dir, &target),
        ErrorKind::NotFound,
    );
    Ok(())
}

#[test]
fn native_move_rejects_rebound_and_missing_sources() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    let parent = tree.root();
    let original = EntryName::new("original")?;
    let target = EntryName::new("target")?;
    let original_path = root.0.join(original.as_os_str());
    fs::write(&original_path, b"original")?;
    let (binding, _) = tree.bind_move_source(parent, &original)?;
    let guard = fs::File::open(&root.0)?;
    rustix::fs::flock(&guard, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(io::Error::from)?;
    assert_kind(
        tree.move_no_replace(&binding, parent, &target),
        ErrorKind::Busy,
    );
    assert_kind(tree.remove_file(parent, &original), ErrorKind::Busy);
    drop(guard);
    fs::remove_file(&original_path)?;
    assert_kind(
        tree.move_no_replace(&binding, parent, &target),
        ErrorKind::IdentityChanged,
    );
    fs::write(&original_path, b"replacement")?;
    assert_kind(
        tree.move_no_replace(&binding, parent, &target),
        ErrorKind::IdentityChanged,
    );
    assert_eq!(fs::read(original_path)?.as_slice(), b"replacement");
    assert_kind(tree.entry_metadata(parent, &target), ErrorKind::NotFound);
    Ok(())
}

#[test]
fn native_move_rejects_a_group_writable_source_parent() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    let parent = tree.root();
    let original = EntryName::new("original")?;
    let target = EntryName::new("target")?;
    fs::write(root.0.join(original.as_os_str()), b"original")?;
    let (binding, _) = tree.bind_move_source(parent, &original)?;
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o770))?;
    assert_kind(
        tree.move_no_replace(&binding, parent, &target),
        ErrorKind::NotAvailable,
    );
    assert_eq!(
        read_contents(&tree, parent, &original)?.as_slice(),
        b"original"
    );
    assert_kind(tree.entry_metadata(parent, &target), ErrorKind::NotFound);
    Ok(())
}

#[test]
fn native_positioned_io_and_directory_barriers() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    let parent = tree.root();
    let outer = EntryName::new("outer")?;
    let inner = EntryName::new("inner")?;
    let name = EntryName::new("data")?;
    tree.create_dir(parent, &outer)?;
    assert_kind(tree.create_dir(parent, &outer), ErrorKind::AlreadyExists);
    let outer_dir = tree.open_dir(parent, &outer)?;
    tree.create_dir(&outer_dir, &inner)?;
    let inner_dir = tree.open_dir(&outer_dir, &inner)?;
    assert_eq!(
        tree.dir_id(&inner_dir)?,
        tree.entry_metadata(&outer_dir, &inner)?.id
    );
    sync_directories(&tree, &[&inner_dir, &outer_dir, parent])?;

    let file = tree.create_file(&inner_dir, &name)?;
    assert_eq!(tree.write_at(&file, 3, b"xy")?, 2);
    assert_eq!(tree.write_at(&file, 1, b"z")?, 1);
    tree.set_len(&file, 4)?;
    tree.set_unix_mode(&file, 0o640)?;
    assert_eq!(tree.file_metadata(file.as_ref())?.unix_mode, Some(0o640));
    assert_eq!(tree.file_metadata(file.as_ref())?.len, 4);
    sync_file_and_parent(&tree, &file, &inner_dir)?;

    assert_kind(
        tree.create_file(&inner_dir, &name),
        ErrorKind::AlreadyExists,
    );
    assert_kind(
        tree.remove_dir(&outer_dir, &inner),
        ErrorKind::DirectoryNotEmpty,
    );
    assert_kind(
        tree.remove_file(&outer_dir, &inner),
        ErrorKind::IsADirectory,
    );
    let existing = tree.open_file_for_write(&inner_dir, &name)?;
    assert_eq!(
        tree.file_metadata(existing.as_ref())?,
        tree.file_metadata(file.as_ref())?
    );
    assert_eq!(
        read_contents(&tree, &inner_dir, &name)?.as_slice(),
        b"\0z\0x"
    );
    let entries = tree.read_dir(&inner_dir)?.collect::<Result<Vec<_>, _>>()?;
    assert_eq!(entries.as_slice(), std::slice::from_ref(&name));
    tree.remove_file(&inner_dir, &name)?;
    tree.sync_dir(&inner_dir)?;
    tree.remove_dir(&outer_dir, &inner)?;
    tree.sync_dir(&outer_dir)?;
    Ok(())
}

fn make_symlink(target: &Path, link: &Path) -> io::Result<bool> {
    match symlink(target, link) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            eprintln!("Skipping symbolic-link assertions because the filesystem lacks support");
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[test]
fn native_payload_never_follows_symlinks() -> TestResult {
    let root = test_root()?;
    let outside = test_root()?;
    let target = outside.0.join("data");
    fs::write(&target, b"outside")?;
    if !make_symlink(&target, &root.0.join("file-link"))? {
        return Ok(());
    }
    symlink(&outside.0, root.0.join("dir-link"))?;
    symlink(outside.0.join("missing"), root.0.join("dangling"))?;
    let tree = RealTree::open(&root.0)?;
    let parent = tree.root();
    let file_link = EntryName::new("file-link")?;
    let dir_link = EntryName::new("dir-link")?;
    let dangling = EntryName::new("dangling")?;
    assert_eq!(
        tree.entry_metadata(parent, &file_link)?.kind,
        EntryKind::Symlink
    );
    assert_eq!(tree.read_link(parent, &file_link)?, target);
    assert_kind(tree.open_dir(parent, &dir_link), ErrorKind::NotADirectory);
    assert_kind(tree.open_file(parent, &file_link), ErrorKind::InvalidInput);
    assert_kind(
        tree.open_file_for_write(parent, &file_link),
        ErrorKind::InvalidInput,
    );
    assert_kind(
        tree.create_file(parent, &file_link),
        ErrorKind::AlreadyExists,
    );
    let (source, metadata) = tree.bind_move_source(parent, &file_link)?;
    assert_eq!(metadata.kind, EntryKind::Symlink);
    assert_kind(
        tree.move_no_replace(&source, parent, &dangling),
        ErrorKind::AlreadyExists,
    );
    tree.remove_file(parent, &file_link)?;
    assert_eq!(fs::read(&target)?.as_slice(), b"outside");
    assert_eq!(
        fs::read_link(root.0.join(dangling.as_os_str()))?,
        outside.0.join("missing")
    );
    Ok(())
}

#[test]
fn native_payload_cannot_reach_control_entries_or_use_foreign_handles() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    let same_root = RealTree::open(&root.0)?;
    let parent = tree.root();
    let name = EntryName::new("regular")?;
    let file = tree.create_file(parent, &name)?;
    let (binding, _) = tree.bind_move_source(parent, &name)?;
    let target = EntryName::new("target")?;
    assert_kind(same_root.dir_id(parent), ErrorKind::InvalidInput);
    assert_kind(
        same_root.file_metadata(file.as_ref()),
        ErrorKind::InvalidInput,
    );
    assert_kind(
        same_root.write_at(&file, 0, b"foreign"),
        ErrorKind::InvalidInput,
    );
    assert_kind(
        same_root.move_no_replace(&binding, same_root.root(), &target),
        ErrorKind::InvalidInput,
    );
    let _lock = tree.try_library_lock(LockMode::Exclusive)?;
    for reserved in [".impluvium", ".IMPLUVIUM"] {
        let control = EntryName::new(reserved)?;
        assert_kind(tree.open_dir(parent, &control), ErrorKind::PermissionDenied);
        assert_kind(
            tree.entry_metadata(parent, &control),
            ErrorKind::PermissionDenied,
        );
        assert_kind(
            tree.create_dir(parent, &control),
            ErrorKind::PermissionDenied,
        );
        assert_kind(
            tree.remove_dir(parent, &control),
            ErrorKind::PermissionDenied,
        );
        assert_kind(
            tree.move_no_replace(&binding, parent, &control),
            ErrorKind::PermissionDenied,
        );
    }
    assert_eq!(
        tree.read_dir(parent)?.collect::<Result<Vec<_>, _>>()?,
        vec![name]
    );
    Ok(())
}

#[test]
fn native_mount_boundary_is_reported_and_payload_cannot_cross_it() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    let child = EntryName::new("child")?;
    tree.create_dir(tree.root(), &child)?;
    assert_eq!(tree.probe_mount_boundary(tree.root(), &child)?, None);

    let system_root = Path::new(std::path::MAIN_SEPARATOR_STR);
    let system_tree = RealTree::open(system_root)?;
    let parent = system_tree.root();
    for entry in fs::read_dir(system_root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = EntryName::new(entry.file_name())?;
        if let Some(mount) = system_tree.probe_mount_boundary(parent, &name)? {
            assert_ne!(mount.id, system_tree.root_mount().id);
            assert_kind(system_tree.open_dir(parent, &name), ErrorKind::CrossDevice);
            assert_kind(
                system_tree.entry_metadata(parent, &name),
                ErrorKind::CrossDevice,
            );
            return Ok(());
        }
    }
    Err(io::Error::other(
        "mount-boundary test requires a directory mount at a direct child of the system root",
    )
    .into())
}

const READY: &str = "lock-child-ready";

fn acquire(tree: &RealTree, kind: &str, mode: LockMode) -> Result<LockGuard, Error> {
    match kind {
        "game" => tree.try_game_lock(&EntryName::new("game")?, mode),
        "library" => tree.try_library_lock(mode),
        _ => Err(Error::new(ErrorKind::InvalidInput)),
    }
}

#[test]
fn lock_child() -> TestResult {
    let Some(root) = env::var_os("IMPLUVIUM_PLATFORM_TEST_LOCK_ROOT").map(PathBuf::from) else {
        return Ok(());
    };
    let tree = RealTree::open(&root)?;
    let mut input = io::stdin().lock();
    let mut request = String::new();
    input.read_line(&mut request)?;
    let (kind, mode) = request.trim_end().split_once(' ').ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "expected lock kind and mode")
    })?;
    let mode = match mode {
        "shared" => LockMode::Shared,
        "exclusive" => LockMode::Exclusive,
        _ => return Err(Error::new(ErrorKind::InvalidInput).into()),
    };
    let _lock = acquire(&tree, kind, mode)?;
    fs::write(root.join(READY), [])?;
    assert_eq!(input.read(&mut [0])?, 0);
    Ok(())
}

struct LockChild(Child);

impl LockChild {
    fn start(root: &Path, kind: &str, mode: &str) -> io::Result<Self> {
        let ready = root.join(READY);
        match fs::remove_file(&ready) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let process = Command::new(env::current_exe()?)
            .args(["--exact", "linux::lock_child"])
            .env("IMPLUVIUM_PLATFORM_TEST_LOCK_ROOT", root)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let mut child = Self(process);
        let input = child
            .0
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("missing child stdin"))?;
        writeln!(input, "{kind} {mode}")?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.0.try_wait()? {
                return Err(io::Error::other(format!(
                    "lock child exited early with {status}"
                )));
            }
            match fs::metadata(&ready) {
                Ok(_) => return Ok(child),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            if start.elapsed() >= Duration::from_secs(10) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "lock child did not signal",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn finish(mut self) -> io::Result<ExitStatus> {
        drop(self.0.stdin.take());
        self.0.wait()
    }

    fn kill(mut self) -> io::Result<ExitStatus> {
        self.0.kill()?;
        self.0.wait()
    }
}

impl Drop for LockChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn game_and_library_locks_release_on_process_exit_and_kill() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    for kind in ["game", "library"] {
        let shared = LockChild::start(&root.0, kind, "shared")?;
        drop(acquire(&tree, kind, LockMode::Shared)?);
        assert_kind(acquire(&tree, kind, LockMode::Exclusive), ErrorKind::Busy);
        assert!(shared.finish()?.success());
        drop(acquire(&tree, kind, LockMode::Exclusive)?);

        let exclusive = LockChild::start(&root.0, kind, "exclusive")?;
        assert_kind(acquire(&tree, kind, LockMode::Shared), ErrorKind::Busy);
        assert_kind(acquire(&tree, kind, LockMode::Exclusive), ErrorKind::Busy);
        drop(tree.try_game_lock(&EntryName::new("different-game")?, LockMode::Exclusive)?);
        assert!(exclusive.kill()?.signal().is_some());
        drop(acquire(&tree, kind, LockMode::Exclusive)?);
    }
    let locks = root.0.join(".impluvium").join("locks");
    for name in ["game.lock", "library"] {
        let metadata = fs::symlink_metadata(locks.join(name))?;
        assert!(metadata.is_file());
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }
    Ok(())
}

#[test]
fn native_lock_guard_detects_a_missing_or_replaced_name() -> TestResult {
    let root = test_root()?;
    let first_tree = RealTree::open(&root.0)?;
    let second_tree = RealTree::open(&root.0)?;
    let name = EntryName::new("game")?;
    let first = first_tree.try_game_lock(&name, LockMode::Exclusive)?;
    first.check_identity()?;

    let lock_path = root.0.join(".impluvium").join("locks").join("game.lock");
    fs::remove_file(&lock_path)?;
    assert_kind(first.check_identity(), ErrorKind::IdentityChanged);
    drop(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&lock_path)?,
    );
    let second = second_tree.try_game_lock(&name, LockMode::Exclusive)?;
    second.check_identity()?;
    assert_kind(first.check_identity(), ErrorKind::IdentityChanged);
    assert_kind(
        first_tree.try_game_lock(&name, LockMode::Exclusive),
        ErrorKind::Busy,
    );
    Ok(())
}

#[test]
fn native_lock_rejects_a_fifo() -> TestResult {
    let root = test_root()?;
    let tree = RealTree::open(&root.0)?;
    drop(tree.try_library_lock(LockMode::Exclusive)?);
    let locks = root.0.join(".impluvium").join("locks");
    let lock = locks.join("library");
    fs::remove_file(&lock)?;
    rustix::fs::mkfifoat(
        fs::File::open(&locks)?,
        "library",
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )
    .map_err(io::Error::from)?;
    assert_kind(
        tree.try_library_lock(LockMode::Exclusive),
        ErrorKind::IdentityChanged,
    );
    assert!(fs::symlink_metadata(&lock)?.file_type().is_fifo());
    Ok(())
}

#[test]
fn native_locks_reject_linked_control_and_lock_entries() -> TestResult {
    let root = test_root()?;
    let outside = test_root()?;
    let control = root.0.join(".impluvium");
    if !make_symlink(&outside.0, &control)? {
        return Ok(());
    }
    let tree = RealTree::open(&root.0)?;
    assert_kind(
        tree.try_library_lock(LockMode::Exclusive),
        ErrorKind::NotADirectory,
    );
    assert!(fs::read_dir(&outside.0)?.next().transpose()?.is_none());
    fs::remove_file(&control)?;
    make_dir(&control)?;
    let locks = control.join("locks");
    make_dir(&locks)?;
    let target = outside.0.join("foreign");
    fs::write(&target, b"foreign lock target")?;
    symlink(&target, locks.join("library"))?;
    assert_kind(
        tree.try_library_lock(LockMode::Exclusive),
        ErrorKind::IdentityChanged,
    );
    assert_eq!(fs::read(&target)?.as_slice(), b"foreign lock target");
    assert_eq!(fs::read_link(locks.join("library"))?, target);
    Ok(())
}
