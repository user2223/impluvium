// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(test)]

use std::{cell::Cell, rc::Rc};

use impluvium_protocol::{
    keys::{Content, KeyInput, TrustedKeySet},
    manifest::Profile as ManifestProfile,
    path::WindowsVariant,
    proto::impluvium::signed::v1::KeyRole,
};
use impluvium_testkit::{
    crash::{CrashCase, Profile, crash, enumerate},
    fault_tree::{Fault, FaultTree},
    sim_tree::{SimDir, SimTree},
};
use serde::Deserialize;

use super::*;
use crate::{
    plan::PlannedEntry,
    state::{
        ChangeRecord, Counter, LibraryRecord, ObjectIdentity, PlatformProbe, ReleaseKey, RootProbe,
        descriptor::{VerifiedDescriptor, VerifiedManifest},
        library::{HeldLock, Library},
        read_bounded,
    },
};

const SEED: u64 = 0x37c5_1a0d_890a_682a;
const CAPACITY: u64 = 1024 * 1024 * 1024;
const CONTROL: &str = "control";
const BOOTSTRAP: &str = "bootstrap";
const INSTALL: &str = "install.json";
const CHANGE: &str = "change.json";

#[derive(Deserialize)]
struct Fixtures {
    public_key: String,
    first: Release,
    second: Release,
    protected_symlinks: Vec<ProtectedSymlink>,
}

#[derive(Deserialize)]
struct ProtectedSymlink {
    path: String,
    target: String,
    manifest: String,
    descriptor: String,
}

#[derive(Deserialize)]
struct Release {
    game: String,
    manifest: String,
    descriptor: String,
    newer: String,
}

struct Documents {
    release: ReleaseKey,
    manifest: Vec<u8>,
    descriptor: Vec<u8>,
    newer: Vec<u8>,
    trust: TrustedKeySet<Content>,
}

fn hex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn documents(second: bool) -> Documents {
    let fixtures: Fixtures = serde_json::from_str(include_str!(
        "../../../tests/fixtures/bootstrap-envelopes.json"
    ))
    .unwrap();
    let fixture = if second {
        fixtures.second
    } else {
        fixtures.first
    };
    let trust = TrustedKeySet::new(&[KeyInput {
        public_key: &hex(&fixtures.public_key),
        role: KeyRole::KEY_ROLE_CONTENT,
        ticket_status: None,
    }])
    .unwrap();
    Documents {
        release: ReleaseKey {
            instance: identifier("instance"),
            game: identifier(&fixture.game),
            version: identifier("22222222-2222-4222-8222-222222222222"),
        },
        manifest: hex(&fixture.manifest),
        descriptor: hex(&fixture.descriptor),
        newer: hex(&fixture.newer),
        trust,
    }
}

impl Documents {
    fn manifest(&self) -> VerifiedManifest<'_> {
        VerifiedManifest::verify(&self.manifest, &self.trust, ManifestProfile::Base)
            .unwrap()
            .0
    }

    fn descriptor<'a>(
        &'a self,
        manifest: &VerifiedManifest<'_>,
        newer: bool,
    ) -> VerifiedDescriptor<'a> {
        VerifiedDescriptor::verify(
            if newer { &self.newer } else { &self.descriptor },
            &self.trust,
            manifest,
            &self.release,
            WindowsVariant::Installation,
        )
        .unwrap()
        .0
    }
}

fn identifier(value: &str) -> Identifier {
    Identifier::new(value).unwrap()
}

fn name(value: &str) -> EntryName {
    EntryName::new(value).unwrap()
}

fn plan<'a>(
    manifest: &'a VerifiedManifest<'a>,
    descriptor: &'a VerifiedDescriptor<'a>,
) -> InstallPlan<'a> {
    InstallPlan::new(
        manifest,
        descriptor,
        identifier("generation"),
        TargetPlatform::Unix,
    )
    .unwrap()
}

fn request<'a>(plan: &'a InstallPlan<'a>, target: &str) -> BootstrapRequest<'a> {
    BootstrapRequest {
        operation: identifier(target),
        target: RelativePath::new(target).unwrap(),
        plan,
        known_descriptor: None,
    }
}

#[derive(Default)]
struct Locks {
    library: Rc<Cell<bool>>,
    game: Rc<Cell<bool>>,
}

struct Guard(Rc<Cell<bool>>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl HeldLock for Guard {
    fn check_identity(&self) -> std::result::Result<(), PlatformError> {
        assert!(self.0.get());
        Ok(())
    }
}

impl LibraryLocks for Locks {
    type Guard = Guard;

    fn try_library(&self, _: bool) -> std::result::Result<Guard, PlatformError> {
        assert!(!self.library.replace(true));
        Ok(Guard(Rc::clone(&self.library)))
    }

    fn try_game(&self, _: &EntryName) -> std::result::Result<Guard, PlatformError> {
        assert!(!self.library.get());
        assert!(!self.game.replace(true));
        Ok(Guard(Rc::clone(&self.game)))
    }
}

fn library_record() -> LibraryRecord {
    LibraryRecord {
        library_id: identifier("library"),
        root_probe: RootProbe {
            case_sensitive: true,
            timestamp_resolution_ns: None,
            symlinks: true,
            platform: PlatformProbe::Linux {
                mount_id: Counter(1),
                filesystem_magic: 0,
            },
        },
    }
}

fn tree(capacity: u64) -> SimTree {
    let tree = SimTree::with_capacity(capacity);
    tree.create_dir(tree.root(), &name(CONTROL)).unwrap();
    let control = tree.open_dir(tree.root(), &name(CONTROL)).unwrap();
    tree.sync_dir(tree.root()).unwrap();
    let locks = Locks::default();
    Library::new(Store::new(&tree), &control, &locks)
        .try_initialize(&library_record())
        .unwrap();
    power_loss(&tree).restart()
}

fn power_loss(tree: &impl impluvium_testkit::crash::CrashTrace) -> CrashCase {
    crash(tree, SEED, Profile::Linux).unwrap().unwrap()
}

fn simulated_control<T: Tree<Dir = SimDir>>(
    tree: &T,
    parent: &SimDir,
    create: bool,
) -> std::result::Result<SimDir, PlatformError> {
    if create {
        tree.create_dir(parent, &name(CONTROL))?;
    }
    tree.open_dir(parent, &name(CONTROL))
}

impl LibraryTree for SimTree {
    fn open_game_control(&self, game: &SimDir) -> std::result::Result<SimDir, PlatformError> {
        simulated_control(self, game, false)
    }
}

impl<T: LibraryTree> LibraryTree for FaultTree<T> {
    fn open_game_control(&self, game: &Self::Dir) -> std::result::Result<Self::Dir, PlatformError> {
        self.inner().open_game_control(game)
    }
}

fn run<T: LibraryTree<Dir = SimDir>>(
    tree: &T,
    request: &BootstrapRequest<'_>,
    leftovers: &mut Vec<EntryName>,
) -> Result<Bootstrapped<SimDir>> {
    run_with_profile(tree, request, leftovers, true)
}

fn run_with_profile<T: LibraryTree<Dir = SimDir>>(
    tree: &T,
    request: &BootstrapRequest<'_>,
    leftovers: &mut Vec<EntryName>,
    confirmed_names: bool,
) -> Result<Bootstrapped<SimDir>> {
    let control = tree.open_dir(tree.root(), &name(CONTROL))?;
    let locks = Locks::default();
    let library = Library::new(Store::new(tree), &control, &locks);
    let writer = library.try_game_writer(request.plan.binding().release.game.clone())?;
    Bootstrap {
        store: writer.store(),
        request,
        open_control: |game: &SimDir, create| simulated_control(tree, game, create),
        confirmed_names,
    }
    .run(&writer, &CancellationToken::new(), leftovers)
}

fn trace_case(cases: &[CrashCase], call: usize) -> &CrashCase {
    cases
        .iter()
        .find(|case| case.point.call == call && case.point.write_prefix.is_none())
        .unwrap()
}

fn move_call(cases: &[CrashCase], target: &str) -> usize {
    let destination = format!("name: \"{target}\"");
    cases
        .last()
        .unwrap()
        .operation_order
        .iter()
        .position(|op| op.starts_with("Name(Move") && op.contains(&destination))
        .unwrap()
}

fn operation_trace(request: &BootstrapRequest<'_>, profile: Profile) -> Vec<CrashCase> {
    let sim = tree(CAPACITY);
    let result = run(&sim, request, &mut Vec::new()).unwrap();
    assert_eq!(result.epoch, Epoch(Counter(1)));
    enumerate(&sim, SEED, profile).unwrap()
}

fn read_record<R: crate::state::LocalRecord>(
    tree: &impl Tree<Dir = SimDir>,
    dir: &SimDir,
    file: &str,
) -> R {
    Store::new(tree).read(dir, &name(file)).unwrap().unwrap()
}

fn intent(tree: &SimTree, operation: &str) -> BootstrapIntent {
    let stage = stage(tree);
    read_record(tree, &stage, &format!("{operation}.json"))
}

fn control(tree: &SimTree) -> SimDir {
    tree.open_dir(tree.root(), &name(CONTROL)).unwrap()
}

fn stage(tree: &SimTree) -> SimDir {
    tree.open_dir(&control(tree), &name(BOOTSTRAP)).unwrap()
}

fn bytes<T: Tree>(tree: &T, parent: &T::Dir, file: &str) -> Vec<u8> {
    read_bounded(tree, &tree.open_file(parent, &name(file)).unwrap(), 65536).unwrap()
}

fn put<T: Tree>(tree: &T, parent: &T::Dir, file: &str, data: &[u8]) {
    let file = tree.create_file(parent, &name(file)).unwrap();
    assert_eq!(tree.write_at(&file, 0, data).unwrap(), data.len());
    tree.sync_file(&file).unwrap();
    tree.sync_dir(parent).unwrap();
}

fn assert_installed(
    sim: &SimTree,
    request: &BootstrapRequest<'_>,
    result: &Bootstrapped<SimDir>,
    expected_epoch: u64,
) {
    let record = intent(sim, request.operation.as_str());
    let id = sim.dir_id(&result.directory).unwrap();
    assert_eq!(
        record.progress,
        BootstrapPhase::Moved {
            identity: id.into()
        }
    );
    assert_eq!(result.installation, install_record(&record));
    let game = sim
        .open_dir(sim.root(), &name(request.target.as_str()))
        .unwrap();
    let installed_control = simulated_control(sim, &game, false).unwrap();
    assert_eq!(sim.dir_id(&game).unwrap(), id);
    assert_eq!(
        read_record::<InstallRecord>(sim, &installed_control, INSTALL),
        result.installation
    );
    assert_eq!(
        descriptor::read_manifest(&Store::new(sim), &installed_control).unwrap(),
        request.plan.manifest().bytes()
    );
    assert_eq!(
        descriptor::read_snapshot(&Store::new(sim), &installed_control, &record.install).unwrap(),
        request.plan.descriptor().bytes()
    );
    let names = sim
        .read_dir(&game)
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(names, [name(CONTROL)]);
    assert_eq!(result.epoch, Epoch(Counter(expected_epoch)));
    let library_control = control(sim);
    assert_eq!(
        read_record::<Epoch>(sim, &library_control, "epoch"),
        result.epoch
    );
    assert_eq!(
        sim.entry_metadata(&library_control, &name(CHANGE))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
}

fn assert_error(expected: &str, result: Result<Bootstrapped<SimDir>>) {
    assert_eq!(result.err().map(|error| error.code()), Some(expected));
}

#[test]
fn plans_implicit_and_explicit_directories_and_checks_space_and_symlinks() {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    assert_eq!(
        plan.entries().keys().copied().collect::<Vec<_>>(),
        ["data", "data/payload", "empty", "launch", "link"]
    );
    assert!(matches!(
        plan.entries().get("data"),
        Some(PlannedEntry::Directory { mode: None })
    ));
    assert!(matches!(
        plan.entries().get("empty"),
        Some(PlannedEntry::Directory { mode: Some(0o755) })
    ));
    assert!(matches!(
        plan.entries().get("data/payload"),
        Some(PlannedEntry::File(file)) if file.size == 7
    ));
    assert!(matches!(
        plan.entries().get("link"),
        Some(PlannedEntry::Symlink("launch"))
    ));
    assert_eq!(plan.chunks().len(), 1);
    assert_eq!(plan.binding().manifest_id, manifest.id());
    assert_eq!(plan.binding().descriptor, descriptor.watermark().snapshot);
    assert_eq!(
        plan.required_bytes(0).unwrap(),
        256 * 1024 * 1024 + plan.metadata_bytes() + 7
    );
    assert_eq!(
        plan.required_bytes(7).unwrap(),
        plan.required_bytes(0).unwrap() - 7
    );
    assert!(matches!(
        plan.required_bytes(8),
        Err(Error::BindingMismatch)
    ));
    let windows = InstallPlan::new(
        &manifest,
        &descriptor,
        identifier("generation"),
        TargetPlatform::Windows,
    );
    assert_eq!(windows.err().unwrap().code(), "unsupported_symlink");
    let mut probe = library_record().root_probe;
    probe.symlinks = false;
    assert_eq!(
        plan.check_root(&probe).unwrap_err().code(),
        "unsupported_symlink"
    );

    let sim = tree(256 * 1024 * 1024);
    let request = request(&plan, "first");
    assert_eq!(
        request
            .preflight_new(&sim, &library_record().root_probe)
            .unwrap_err()
            .code(),
        "disk_full"
    );
    assert_error("disk_full", run(&sim, &request, &mut Vec::new()));
    assert_eq!(
        sim.entry_metadata(&control(&sim), &name(BOOTSTRAP))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn bootstrap_recovers_every_linux_crash_point_and_preserves_partial_sources() {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let cases = operation_trace(&request, Profile::Linux);
    let rename = move_call(&cases, "first");
    let marker = move_call(&cases, CHANGE);
    assert!(marker < rename);
    let mut saw_reserved_without_source = false;
    let mut saw_incomplete = false;
    let mut saw_reserved_with_marker = false;
    let mut saw_prepared_at_target = false;
    let mut saw_moved_with_marker = false;
    for case in &cases {
        let sim = case.restart();
        let mut leftovers = Vec::new();
        let library_control = control(&sim);
        let had_marker = sim.entry_metadata(&library_control, &name(CHANGE)).is_ok();
        let mut previous = None;
        if let Ok(stage) = sim.open_dir(&library_control, &name(BOOTSTRAP)) {
            let store = Store::new(&sim);
            previous = store
                .read::<BootstrapIntent>(&stage, &name("first.json"))
                .unwrap();
            if let Some(intent) = &previous {
                let source = sim.open_dir(&stage, &name(intent.source.as_str()));
                match (&intent.progress, source) {
                    (BootstrapPhase::Reserved, Err(error))
                        if error.kind() == ErrorKind::NotFound =>
                    {
                        saw_reserved_without_source = true;
                    }
                    (BootstrapPhase::Reserved, Ok(source)) => {
                        let complete = simulated_control(&sim, &source, false)
                            .ok()
                            .and_then(|control| {
                                store
                                    .read::<InstallRecord>(&control, &name(INSTALL))
                                    .unwrap()
                            })
                            .is_some();
                        saw_incomplete |= !complete;
                        saw_reserved_with_marker |= complete;
                    }
                    (BootstrapPhase::Prepared { .. }, Err(_))
                        if sim.open_dir(sim.root(), &name("first")).is_ok() =>
                    {
                        saw_prepared_at_target = true;
                    }
                    (BootstrapPhase::Moved { .. }, _) if had_marker => {
                        saw_moved_with_marker = true;
                    }
                    _ => {}
                }
            }
        }
        let result = run(&sim, &request, &mut leftovers)
            .unwrap_or_else(|error| panic!("{error} at {case:#?}"));
        assert_installed(&sim, &request, &result, 1);
        if let Some(previous) = previous {
            match previous.progress {
                BootstrapPhase::Prepared { identity } | BootstrapPhase::Moved { identity } => {
                    assert_eq!(
                        ObjectIdentity::from(sim.dir_id(&result.directory).unwrap()),
                        identity,
                        "{case:#?}"
                    );
                }
                BootstrapPhase::Reserved
                    if result.installation.bootstrap.as_ref() != Some(&previous.attempt) =>
                {
                    assert!(
                        leftovers.contains(&name(previous.source.as_str())),
                        "{case:#?}"
                    );
                    assert!(
                        sim.open_dir(&stage(&sim), &name(previous.source.as_str()))
                            .is_ok()
                    );
                }
                _ => {}
            }
        }
    }
    assert!(saw_reserved_without_source && saw_incomplete && saw_reserved_with_marker);
    assert!(saw_prepared_at_target && saw_moved_with_marker);
}

#[test]
fn both_rename_parent_failures_leave_the_marker_and_restart() {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let cases = operation_trace(&request, Profile::Linux);
    let rename = move_call(&cases, "first");
    for failed in [rename + 1, rename + 2] {
        assert!(cases.last().unwrap().operation_order[failed].starts_with("SyncDir"));
        let fault = FaultTree::new(tree(CAPACITY), [(failed, Fault::FlushError)]);
        assert_error("io", run(&fault, &request, &mut Vec::new()));
        let sim = fault.inner();
        assert!(sim.open_dir(sim.root(), &name("first")).is_ok());
        assert!(sim.entry_metadata(&control(sim), &name(CHANGE)).is_ok());
        assert!(matches!(
            intent(sim, "first").progress,
            BootstrapPhase::Prepared { .. }
        ));
        let restarted = power_loss(&fault).restart();
        let result = run(&restarted, &request, &mut Vec::new()).unwrap();
        assert_installed(&restarted, &request, &result, 1);
    }
}

#[test]
fn incomplete_install_marker_and_unreferenced_source_are_preserved() {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let cases = operation_trace(&request, Profile::Linux);
    let reservation = move_call(&cases, "first.json");
    let sim = trace_case(&cases, reservation + 1).restart();
    let stage = stage(&sim);
    let reserved = intent(&sim, "first");
    assert_eq!(reserved.progress, BootstrapPhase::Reserved);
    let old_name = name(reserved.source.as_str());
    assert_eq!(
        sim.entry_metadata(&stage, &old_name).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    sim.create_dir(&stage, &old_name).unwrap();
    let old = sim.open_dir(&stage, &old_name).unwrap();
    let old_control = simulated_control(&sim, &old, true).unwrap();
    put(&sim, &old_control, INSTALL, br#"{"format":1,"data":"#);
    sim.create_dir(&stage, &name("orphan")).unwrap();
    let orphan = sim.open_dir(&stage, &name("orphan")).unwrap();
    put(&sim, &orphan, "keep", b"unproven");
    let mut leftovers = Vec::new();
    let result = run(&sim, &request, &mut leftovers).unwrap();
    assert_installed(&sim, &request, &result, 1);
    assert_ne!(
        result.installation.bootstrap.as_ref(),
        Some(&reserved.attempt)
    );
    assert!(leftovers.contains(&old_name));
    assert!(leftovers.contains(&name("orphan")));
    assert_eq!(
        bytes(&sim, &old_control, INSTALL),
        br#"{"format":1,"data":"#
    );
    assert_eq!(bytes(&sim, &orphan, "keep"), b"unproven");
    let mut next_report = Vec::new();
    run(&sim, &request, &mut next_report).unwrap();
    assert!(next_report.contains(&old_name));
    assert!(next_report.contains(&name("orphan")));
}

#[test]
fn a_second_game_defers_until_recovery_then_both_epochs_survive_restart() {
    let first = documents(false);
    let first_manifest = first.manifest();
    let first_descriptor = first.descriptor(&first_manifest, false);
    let first_plan = plan(&first_manifest, &first_descriptor);
    let first_request = request(&first_plan, "first");
    let second = documents(true);
    let second_manifest = second.manifest();
    let second_descriptor = second.descriptor(&second_manifest, false);
    let second_plan = plan(&second_manifest, &second_descriptor);
    let second_request = request(&second_plan, "second");

    let cases = operation_trace(&first_request, Profile::Linux);
    let rename = move_call(&cases, "first");
    let sim = trace_case(&cases, rename + 1).restart();
    let marker = bytes(&sim, &control(&sim), CHANGE);
    assert_error(
        "change_deferred",
        run(&sim, &second_request, &mut Vec::new()),
    );
    assert_eq!(bytes(&sim, &control(&sim), CHANGE), marker);
    let first_result = run(&sim, &first_request, &mut Vec::new()).unwrap();
    assert_installed(&sim, &first_request, &first_result, 1);
    let second_result = run(&sim, &second_request, &mut Vec::new()).unwrap();
    assert_installed(&sim, &second_request, &second_result, 2);

    let restarted = power_loss(&sim).restart();
    for request in [&first_request, &second_request] {
        let result = run(&restarted, request, &mut Vec::new()).unwrap();
        assert_installed(&restarted, request, &result, 2);
    }
}

#[test]
fn collision_after_a_durable_marker_keeps_both_trees_intent_and_epoch() {
    let first = documents(false);
    let first_manifest = first.manifest();
    let first_descriptor = first.descriptor(&first_manifest, false);
    let first_plan = plan(&first_manifest, &first_descriptor);
    let first_request = request(&first_plan, "first");
    let second = documents(true);
    let second_manifest = second.manifest();
    let second_descriptor = second.descriptor(&second_manifest, false);
    let second_plan = plan(&second_manifest, &second_descriptor);
    let second_request = request(&second_plan, "second");

    let cases = operation_trace(&first_request, Profile::Linux);
    let mark = move_call(&cases, CHANGE);
    let sim = trace_case(&cases, mark + 1).restart();
    let root = sim.root();
    sim.create_dir(root, &name("first")).unwrap();
    let foreign = sim.open_dir(root, &name("first")).unwrap();
    put(&sim, &foreign, "keep", b"foreign payload");
    sim.sync_dir(root).unwrap();
    let before = intent(&sim, "first");
    let stage = stage(&sim);
    let source_name = name(before.source.as_str());
    let source = sim.open_dir(&stage, &source_name).unwrap();
    let (bound, metadata) = sim.bind_move_source(&stage, &source_name).unwrap();
    assert_eq!(
        sim.move_no_replace(&bound, root, &name("first"))
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    let epoch = bytes(&sim, &control(&sim), "epoch");
    let marker = bytes(&sim, &control(&sim), CHANGE);
    let intent_bytes = bytes(&sim, &stage, "first.json");
    let source_marker = bytes(
        &sim,
        &simulated_control(&sim, &source, false).unwrap(),
        INSTALL,
    );
    let target_id = sim.dir_id(&foreign).unwrap();
    assert_error(
        "change_deferred",
        run(&sim, &second_request, &mut Vec::new()),
    );

    // Without the platform's name guarantee, these same observations do
    // not establish that no publication took place.
    assert_error(
        "binding_mismatch",
        run_with_profile(&sim, &first_request, &mut Vec::new(), false),
    );
    assert_eq!(bytes(&sim, &control(&sim), CHANGE), marker);
    assert_error(
        "change_deferred",
        run(&sim, &second_request, &mut Vec::new()),
    );

    let durable = power_loss(&sim);
    let trial = durable.restart();
    assert_error(
        "already_exists",
        run(&trial, &first_request, &mut Vec::new()),
    );
    let traced = enumerate(&trial, SEED, Profile::Linux).unwrap();
    let removal = traced
        .last()
        .unwrap()
        .operation_order
        .iter()
        .position(|op| op.starts_with("Name(Remove") && op.contains("name: \"change.json\""))
        .unwrap();
    let interrupted = trace_case(&traced, removal - 1).restart();
    assert_eq!(bytes(&interrupted, &control(&interrupted), CHANGE), marker);
    assert_error(
        "change_deferred",
        run(&interrupted, &second_request, &mut Vec::new()),
    );

    let fault = FaultTree::new(durable.restart(), [(removal + 1, Fault::FlushError)]);
    assert_error("io", run(&fault, &first_request, &mut Vec::new()));
    let restarted = power_loss(&fault).restart();
    assert_eq!(bytes(&restarted, &control(&restarted), CHANGE), marker);
    assert_error(
        "change_deferred",
        run(&restarted, &second_request, &mut Vec::new()),
    );
    assert_error(
        "already_exists",
        run(&restarted, &first_request, &mut Vec::new()),
    );
    let restarted = power_loss(&restarted).restart();
    let library_control = control(&restarted);
    let stage = restarted
        .open_dir(&library_control, &name(BOOTSTRAP))
        .unwrap();
    assert_eq!(
        restarted
            .entry_metadata(&library_control, &name(CHANGE))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(bytes(&restarted, &library_control, "epoch"), epoch);
    assert_eq!(bytes(&restarted, &stage, "first.json"), intent_bytes);
    let source = restarted.open_dir(&stage, &source_name).unwrap();
    let foreign = restarted
        .open_dir(restarted.root(), &name("first"))
        .unwrap();
    assert_eq!(restarted.dir_id(&source).unwrap(), metadata.id);
    assert_eq!(restarted.dir_id(&foreign).unwrap(), target_id);
    let source_control = simulated_control(&restarted, &source, false).unwrap();
    assert_eq!(bytes(&restarted, &source_control, INSTALL), source_marker);
    assert_eq!(bytes(&restarted, &foreign, "keep"), b"foreign payload");
    let result = run(&restarted, &second_request, &mut Vec::new()).unwrap();
    assert_installed(&restarted, &second_request, &result, 1);
}

#[test]
fn conflicting_ownership_evidence_preserves_the_marker_and_defers_publication() {
    let first = documents(false);
    let first_manifest = first.manifest();
    let first_descriptor = first.descriptor(&first_manifest, false);
    let first_plan = plan(&first_manifest, &first_descriptor);
    let first_request = request(&first_plan, "first");
    let second = documents(true);
    let second_manifest = second.manifest();
    let second_descriptor = second.descriptor(&second_manifest, false);
    let second_plan = plan(&second_manifest, &second_descriptor);
    let second_request = request(&second_plan, "second");

    let cases = operation_trace(&first_request, Profile::Linux);
    let mark = move_call(&cases, CHANGE);
    let sim = trace_case(&cases, mark + 1).restart();
    let before = intent(&sim, "first");
    let stage = stage(&sim);
    let source_name = name(before.source.as_str());
    let source = sim.open_dir(&stage, &source_name).unwrap();
    let keep = bytes(&sim, &control(&sim), CHANGE);

    // Copying the marker cannot establish that the target is our moved object.
    sim.create_dir(sim.root(), &name("first")).unwrap();
    let impostor = sim.open_dir(sim.root(), &name("first")).unwrap();
    let impostor_control = simulated_control(&sim, &impostor, true).unwrap();
    Store::new(&sim)
        .write(&impostor_control, &name(INSTALL), &install_record(&before))
        .unwrap();
    assert_error(
        "binding_mismatch",
        run(&sim, &first_request, &mut Vec::new()),
    );
    let mut conflicting_marker = install_record(&before);
    conflicting_marker.status = InstallStatus::Ready;
    Store::new(&sim)
        .write(&impostor_control, &name(INSTALL), &conflicting_marker)
        .unwrap();
    assert_error(
        "binding_mismatch",
        run(&sim, &first_request, &mut Vec::new()),
    );

    // Changing the binding at the staging name also blocks recovery.
    let (bound, _) = sim.bind_move_source(&stage, &source_name).unwrap();
    sim.move_no_replace(&bound, &stage, &name("displaced"))
        .unwrap();
    sim.create_dir(&stage, &source_name).unwrap();
    assert_error(
        "binding_mismatch",
        run(&sim, &first_request, &mut Vec::new()),
    );
    let (impostor_binding, _) = sim.bind_move_source(sim.root(), &name("first")).unwrap();
    sim.move_no_replace(&impostor_binding, &stage, &name("impostor"))
        .unwrap();
    assert_error(
        "identity_changed",
        run(&sim, &first_request, &mut Vec::new()),
    );
    assert_error(
        "change_deferred",
        run(&sim, &second_request, &mut Vec::new()),
    );
    assert_eq!(bytes(&sim, &control(&sim), CHANGE), keep);
    assert_eq!(intent(&sim, "first"), before);
    let displaced = sim.open_dir(&stage, &name("displaced")).unwrap();
    assert_eq!(
        sim.dir_id(&source).unwrap(),
        sim.dir_id(&displaced).unwrap()
    );
    assert_eq!(
        read_record::<InstallRecord>(&sim, &impostor_control, INSTALL),
        conflicting_marker
    );
}

#[test]
fn missing_bound_objects_and_unreadable_intents_remain_blocked() {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let cases = operation_trace(&request, Profile::Linux);
    let marker = move_call(&cases, CHANGE);
    let sim = trace_case(&cases, marker + 1).restart();
    let library_control = control(&sim);
    let staging = stage(&sim);
    let prepared = intent(&sim, "first");
    let (bound, _) = sim
        .bind_move_source(&staging, &name(prepared.source.as_str()))
        .unwrap();
    sim.move_no_replace(&bound, &staging, &name("retained"))
        .unwrap();
    let change = bytes(&sim, &library_control, CHANGE);
    let mut leftovers = Vec::new();
    assert_error("binding_mismatch", run(&sim, &request, &mut leftovers));
    assert_eq!(leftovers, [name("retained")]);
    assert_eq!(intent(&sim, "first"), prepared);

    let file = sim
        .open_file_for_write(&staging, &name("first.json"))
        .unwrap();
    for (data, error) in [
        (br#"{"format":1,"data":"#.as_slice(), "invalid_metadata"),
        (
            br#"{"format":22,"data":null}"#.as_slice(),
            "unsupported_format",
        ),
    ] {
        sim.set_len(&file, 0).unwrap();
        assert_eq!(sim.write_at(&file, 0, data).unwrap(), data.len());
        assert_error(error, run(&sim, &request, &mut Vec::new()));
        assert_eq!(bytes(&sim, &library_control, CHANGE), change);
        assert_eq!(bytes(&sim, &staging, "first.json"), data);
    }
    assert!(sim.open_dir(&staging, &name("retained")).is_ok());

    let completed = cases.last().unwrap().restart();
    let (bound, _) = completed
        .bind_move_source(completed.root(), &name("first"))
        .unwrap();
    completed
        .move_no_replace(&bound, &stage(&completed), &name("missing-target"))
        .unwrap();
    assert_error(
        "binding_mismatch",
        run(&completed, &request, &mut Vec::new()),
    );
}

#[test]
fn recovery_keeps_the_snapshot_even_after_a_newer_descriptor_is_accepted() -> Result<()> {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let newer = doc.descriptor(&manifest, true);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let cases = operation_trace(&request, Profile::Linux);
    // Prepared intent with no library change marker yet.
    let sim = trace_case(&cases, move_call(&cases, CHANGE) - 1).restart();
    let control = control(&sim);
    let locks = Locks::default();
    let library = Library::new(Store::new(&sim), &control, &locks);
    library.try_accept_descriptor(&newer, None, &CancellationToken::new())?;
    let result = run(&sim, &request, &mut Vec::new())?;
    assert_installed(&sim, &request, &result, 1);
    let accepted = library
        .try_descriptor_high_water(&doc.release)?
        .ok_or(Error::InvalidMetadata("missing descriptor watermark"))?;
    assert_eq!(accepted.snapshot.revision, Counter(3));
    let stale = BootstrapRequest {
        target: RelativePath::new("other-target")?,
        operation: identifier("another-operation"),
        ..request
    };
    let fresh = tree(CAPACITY);
    let fresh_control = self::control(&fresh);
    Library::new(Store::new(&fresh), &fresh_control, &locks).try_accept_descriptor(
        &newer,
        None,
        &CancellationToken::new(),
    )?;
    assert_error("stale_revision", run(&fresh, &stale, &mut Vec::new()));
    assert!(matches!(
        fresh.entry_metadata(fresh.root(), &name("other-target")),
        Err(error) if error.kind() == ErrorKind::NotFound
    ));
    assert!(matches!(
        fresh.entry_metadata(&fresh_control, &name(BOOTSTRAP)),
        Err(error) if error.kind() == ErrorKind::NotFound
    ));
    Ok(())
}

#[test]
fn plan_rejects_normalized_symlink_targets_into_control_data() -> Result<()> {
    let fixtures: Fixtures = serde_json::from_str(include_str!(
        "../../../tests/fixtures/bootstrap-envelopes.json"
    ))
    .map_err(|_| Error::InvalidMetadata("signed fixture"))?;
    let doc = documents(false);
    assert_eq!(fixtures.protected_symlinks.len(), 3);
    for fixture in fixtures.protected_symlinks {
        let manifest_bytes = hex(&fixture.manifest);
        let descriptor_bytes = hex(&fixture.descriptor);
        let (manifest, _) =
            VerifiedManifest::verify(&manifest_bytes, &doc.trust, ManifestProfile::Base)?;
        assert!(
            manifest.model().entries.iter().any(|entry| {
                entry.path == fixture.path && entry.symlink_target == fixture.target
            })
        );
        let (descriptor, _) = VerifiedDescriptor::verify(
            &descriptor_bytes,
            &doc.trust,
            &manifest,
            &doc.release,
            WindowsVariant::Installation,
        )?;
        assert!(
            matches!(
                InstallPlan::new(
                    &manifest,
                    &descriptor,
                    identifier("generation"),
                    TargetPlatform::Unix,
                ),
                Err(Error::InvalidMetadata("protected payload path"))
            ),
            "{} -> {}",
            fixture.path,
            fixture.target
        );
    }
    Ok(())
}

#[test]
fn a_reserved_intent_or_an_installation_alone_blocks_another_owner() -> Result<()> {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let owner = request(&plan, "first");
    let contender = request(&plan, "other-target");
    let cases = operation_trace(&owner, Profile::Linux);
    let reservation = move_call(&cases, "first.json");
    let reserved = trace_case(&cases, reservation + 1).restart();
    assert!(matches!(
        run(&reserved, &contender, &mut Vec::new()),
        Err(Error::GameAlreadyOwned)
    ));
    assert_eq!(
        read_record::<Epoch>(&reserved, &control(&reserved), "epoch"),
        Epoch(Counter(0))
    );

    let installed = cases
        .last()
        .ok_or(Error::InvalidMetadata("missing bootstrap trace"))?
        .restart();
    let stage = stage(&installed);
    // A standalone installation record still owns the game.
    installed.remove_file(&stage, &name("first.json"))?;
    installed.sync_dir(&stage)?;
    assert!(matches!(
        run(&installed, &contender, &mut Vec::new()),
        Err(Error::GameAlreadyOwned)
    ));
    assert_eq!(
        read_record::<Epoch>(&installed, &control(&installed), "epoch"),
        Epoch(Counter(1))
    );
    for sim in [&reserved, &installed] {
        assert!(matches!(
            sim.entry_metadata(sim.root(), &name("other-target")),
            Err(error) if error.kind() == ErrorKind::NotFound
        ));
    }
    Ok(())
}

#[test]
fn truncated_current_intent_reports_its_retained_source() -> Result<()> {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let cases = operation_trace(&request, Profile::Linux);
    let sim = trace_case(&cases, move_call(&cases, CHANGE) + 1).restart();
    let stage = stage(&sim);
    let source = name(intent(&sim, "first").source.as_str());
    let id = sim.entry_metadata(&stage, &source)?.id;
    let intent = sim.open_file_for_write(&stage, &name("first.json"))?;
    sim.set_len(&intent, 5)?;
    sim.sync_file(&intent)?;
    let truncated = bytes(&sim, &stage, "first.json");
    let marker = bytes(&sim, &control(&sim), CHANGE);

    let mut leftovers = Vec::new();
    assert_error("invalid_metadata", run(&sim, &request, &mut leftovers));
    assert_eq!(leftovers.as_slice(), std::slice::from_ref(&source));
    assert_eq!(sim.entry_metadata(&stage, &source)?.id, id);
    assert_eq!(bytes(&sim, &stage, "first.json"), truncated);
    assert_eq!(bytes(&sim, &control(&sim), CHANGE), marker);
    Ok(())
}

#[test]
fn deferred_bootstrap_reports_its_reserved_source_without_a_marker() -> Result<()> {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let cases = operation_trace(&request, Profile::Linux);
    let reserved = trace_case(&cases, move_call(&cases, "first.json") + 1).restart();
    let intent_before = intent(&reserved, "first");
    let source = intent_before.source.as_str();
    let mkdir = cases
        .last()
        .and_then(|case| {
            case.operation_order
                .iter()
                .position(|op| op.starts_with("Create") && op.contains(source))
        })
        .ok_or(Error::InvalidMetadata("missing source creation"))?;
    let sim = cases
        .iter()
        .find(|case| {
            case.point.call == mkdir && case.persisted.iter().any(|effect| effect.call == mkdir)
        })
        .ok_or(Error::InvalidMetadata(
            "missing crash after source creation",
        ))?
        .restart();
    let stage = stage(&sim);
    let source = name(source);
    let game = sim.open_dir(&stage, &source)?;
    let id = sim.dir_id(&game)?;
    assert!(sim.read_dir(&game)?.next().is_none());

    let other = documents(true);
    let binding = ChangeBinding {
        instance: other.release.instance,
        game: other.release.game,
        publication: PublicationStep::Bootstrap {
            attempt: BootstrapAttempt {
                operation: identifier("other-operation"),
                attempt: identifier("other-attempt"),
            },
        },
    };
    let control = control(&sim);
    Store::new(&sim).write(
        &control,
        &name(CHANGE),
        &ChangeRecord {
            binding,
            before: Epoch(Counter(0)),
            installation_digest: None,
        },
    )?;
    let marker = bytes(&sim, &control, CHANGE);
    let mut leftovers = Vec::new();
    assert_error("change_deferred", run(&sim, &request, &mut leftovers));
    assert_eq!(leftovers.as_slice(), std::slice::from_ref(&source));
    assert_eq!(sim.entry_metadata(&stage, &source)?.id, id);
    assert!(sim.read_dir(&game)?.next().is_none());
    assert_eq!(intent(&sim, "first"), intent_before);
    assert_eq!(bytes(&sim, &control, CHANGE), marker);
    Ok(())
}

#[test]
fn bootstrap_succeeds_at_the_exact_space_boundary_after_reservation() -> Result<()> {
    let doc = documents(false);
    let manifest = doc.manifest();
    let descriptor = doc.descriptor(&manifest, false);
    let plan = plan(&manifest, &descriptor);
    let request = request(&plan, "first");
    let fixture = tree(CAPACITY);
    let setup_bytes = CAPACITY - fixture.free_space(fixture.root())?;
    let required = plan.required_bytes(0)?;
    let sim = tree(setup_bytes + required);
    assert_eq!(sim.free_space(sim.root())?, required);
    let result = run(&sim, &request, &mut Vec::new())?;
    assert_installed(&sim, &request, &result, 1);
    let cases = enumerate(&sim, SEED, Profile::Linux)?;
    let short = trace_case(&cases, move_call(&cases, "first.json") + 1).restart();
    put(&short, short.root(), "unrelated", b"x");
    assert_error("disk_full", run(&short, &request, &mut Vec::new()));
    assert_eq!(intent(&short, "first").progress, BootstrapPhase::Reserved);
    Ok(())
}
