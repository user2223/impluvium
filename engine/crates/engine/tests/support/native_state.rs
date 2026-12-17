// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(target_os = "linux")]

#[path = "alias_tree.rs"]
mod alias_tree;
#[path = "native.rs"]
mod native;

use std::{
    cell::Cell,
    env, fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{
    Error, Result,
    config::Config,
    install::{BootstrapRequest, Bootstrapped, bootstrap},
    operation::CancellationToken,
    plan::{InstallPlan, TargetPlatform},
    state::{
        BootstrapAttempt, BootstrapIntent, BootstrapPhase, ChangeBinding, ChangeRecord, Counter,
        DescriptorSnapshot, Digest, Epoch, Identifier, InstallBinding, InstallRecord,
        InstallStatus, LibraryRecord, LocalRecord, ObjectIdentity, PlatformProbe, PreserveHead,
        PreserveIntent, PreservePhase, PublicationStep, RelativePath, ReleaseKey, RestBinding,
        RootProbe, Store,
        baseline::{self, HashAlgorithm, Kind},
        descriptor::{self, VerifiedDescriptor, VerifiedManifest},
        library::{HeldLock, Library, LibraryLocks, LibrarySnapshot, Publication, Recovery},
        read_bounded,
        steam_map::{LinuxInstallation, SteamMap, SteamPlatform, WindowsInstallation},
    },
};
use impluvium_platform::{
    error::{Error as PlatformError, ErrorKind},
    linux::{Directory, LockGuard, LockMode, RealTree},
    tree::{EntryName, ObjectId, Tree},
};
use impluvium_protocol::{
    keys::{Content, KeyInput, TrustedKeySet},
    manifest::Profile,
    path::WindowsVariant,
    proto::impluvium::signed::v1::KeyRole,
};
use serde::Deserialize;

use alias_tree::{AliasTree, LISTED_TARGET, LOOKUP_TARGET};
use native::{Native, TestResult, TestRoot};

const GAME: &str = "11111111-1111-4111-8111-111111111111";
const OTHER: &str = "44444444-4444-4444-8444-444444444444";
const VERSION: &str = "22222222-2222-4222-8222-222222222222";
const INSTANCE: &str = "33333333-3333-4333-8333-333333333333";

fn install_binding() -> Result<InstallBinding> {
    Ok(InstallBinding {
        release: release()?,
        manifest_id: Digest::sha256(b"manifest"),
        generation: Identifier::new("generation")?,
        descriptor: DescriptorSnapshot {
            revision: Counter(7),
            envelope_digest: Digest::sha256(b"envelope"),
        },
    })
}

fn release() -> Result<ReleaseKey> {
    Ok(ReleaseKey {
        instance: Identifier::new(INSTANCE)?,
        game: Identifier::new(GAME)?,
        version: Identifier::new(VERSION)?,
    })
}

fn library_record(id: &str) -> Result<LibraryRecord> {
    Ok(LibraryRecord {
        library_id: Identifier::new(id)?,
        root_probe: RootProbe {
            case_sensitive: true,
            timestamp_resolution_ns: Some(Counter(1)),
            symlinks: true,
            platform: PlatformProbe::Linux {
                mount_id: Counter(5),
                filesystem_magic: 0,
            },
        },
    })
}

fn binding(game: &str) -> Result<ChangeBinding> {
    let target = if game == GAME { "game" } else { "other-game" };
    Ok(ChangeBinding {
        game: Identifier::new(game)?,
        instance: Identifier::new(INSTANCE)?,
        publication: PublicationStep::Installation {
            generation: Identifier::new("generation")?,
            target: RelativePath::new(target)?,
            status: InstallStatus::Ready,
        },
    })
}

fn identity() -> ObjectIdentity {
    ObjectId {
        volume: u64::MAX,
        object: u128::MAX,
    }
    .into()
}

fn readiness(binding: InstallBinding) -> InstallRecord {
    InstallRecord {
        binding,
        status: InstallStatus::Ready,
        bootstrap: None,
    }
}

fn ready_for_game(game: &str) -> Result<InstallRecord> {
    let mut install = install_binding()?;
    install.release.game = Identifier::new(game)?;
    Ok(readiness(install))
}

#[test]
fn config_and_install_round_trip() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let store = native.store();
    let dir = &native.control;
    let config = Config::read(&store, dir)?;
    assert_eq!(config.downloads.concurrent_requests.get(), 4);
    assert_eq!(config.downloads.buffer_mib.get(), 256);
    config.write(&store, dir)?;
    assert_eq!(Config::read(&store, dir)?, config);
    let future = br#"{"format":9,"data":null}"#;
    native.write_raw("config.json", future)?;
    assert!(matches!(
        config.write(&store, dir),
        Err(Error::UnsupportedFormat(9))
    ));
    assert_eq!(native.read_raw("config.json")?, future);
    let name = EntryName::new("install.json")?;
    let record = readiness(install_binding()?);
    store.write(dir, &name, &record)?;
    assert_eq!(store.read::<InstallRecord>(dir, &name)?, Some(record));
    Ok(())
}

#[test]
fn unknown_truncated_and_oversize_metadata_is_preserved() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let dir = &native.control;
    let store = native.store();
    let name = EntryName::new("install.json")?;
    let record = readiness(install_binding()?);
    let oversized = vec![b' '; InstallRecord::MAX_BYTES + 1];
    let cases: [(&[u8], &str); 3] = [
        (
            br#"{"format":9,"data":{"future":true}}"#,
            "unsupported_format",
        ),
        (
            br#"{"format":1,"data":{"status":"ready""#,
            "invalid_metadata",
        ),
        (&oversized, "size_limit"),
    ];
    for (bytes, code) in cases {
        native.write_raw("install.json", bytes)?;
        assert_eq!(
            store
                .read::<InstallRecord>(dir, &name)
                .err()
                .map(|error| error.code()),
            Some(code)
        );
        assert_eq!(
            store
                .write(dir, &name, &record)
                .err()
                .map(|error| error.code()),
            Some(code)
        );
        assert_eq!(native.read_raw("install.json")?, bytes);
    }
    Ok(())
}

#[test]
fn bounded_reads_accept_the_limit_and_refuse_one_more_byte() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let name = EntryName::new("bounded")?;
    for len in [31, 32, 33] {
        let bytes = vec![b'x'; len];
        native.write_raw("bounded", &bytes)?;
        let file = native.tree.open_file(&native.control, &name)?;
        let result = read_bounded(&native.tree, &file, 32);
        if len <= 32 {
            assert_eq!(result?, bytes);
        } else {
            assert!(matches!(result, Err(Error::SizeLimit)));
        }
    }
    let record = readiness(install_binding()?);
    let name = EntryName::new("install.json")?;
    let store = native.store();
    store.write(&native.control, &name, &record)?;
    let raw = native.read_raw("install.json")?;
    for (len, accepted) in [
        (InstallRecord::MAX_BYTES - 1, true),
        (InstallRecord::MAX_BYTES, true),
        (InstallRecord::MAX_BYTES + 1, false),
    ] {
        let mut padded = raw.clone();
        padded.resize(len, b' ');
        native.write_raw("install.json", &padded)?;
        let result = store.read::<InstallRecord>(&native.control, &name);
        if accepted {
            assert_eq!(result?.as_ref(), Some(&record));
        } else {
            assert!(matches!(result, Err(Error::SizeLimit)));
        }
    }
    Ok(())
}

#[test]
fn bootstrap_intent_and_change_marker_round_trip() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let candidate = library_record("library")?;
    let initialized = library.try_initialize(&candidate)?;
    assert_eq!(
        initialized,
        LibrarySnapshot {
            library: candidate.clone(),
            epoch: Epoch(Counter(0))
        }
    );
    let writer = library.try_game_writer(Identifier::new(GAME)?)?;
    let operation = Identifier::new("operation")?;
    let mut intent = BootstrapIntent {
        library_id: candidate.library_id,
        attempt: BootstrapAttempt {
            operation: operation.clone(),
            attempt: Identifier::new("attempt")?,
        },
        source: Identifier::new("source")?,
        target: RelativePath::new("Example Game")?,
        install: install_binding()?,
        progress: BootstrapPhase::Reserved,
    };
    writer.try_write_bootstrap(&intent)?;
    assert_eq!(writer.try_read_bootstrap(&operation)?, Some(intent.clone()));
    intent.progress = BootstrapPhase::Prepared {
        identity: identity(),
    };
    writer.try_write_bootstrap(&intent)?;
    let change = ChangeBinding {
        instance: Identifier::new(INSTANCE)?,
        game: Identifier::new(GAME)?,
        publication: PublicationStep::Bootstrap {
            attempt: intent.attempt.clone(),
        },
    };
    let epoch = writer.try_publish(&change, &CancellationToken::new(), |step| {
        assert_eq!(step.bootstrap()?, intent);
        intent.progress = BootstrapPhase::Moved {
            identity: identity(),
        };
        step.confirm_bootstrap_moved(&intent)
    })?;
    assert_eq!(epoch, Epoch(Counter(1)));
    assert_eq!(writer.try_read_bootstrap(&operation)?, Some(intent));
    assert_eq!(library.try_read(Ok)?.epoch, epoch);
    Ok(())
}

#[test]
fn game_writer_refuses_a_reservation_for_a_standalone_installation() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let initialized = library.try_initialize(&library_record("library")?)?;
    let install = install_binding()?;
    let writer = library.try_game_writer(install.release.game.clone())?;
    let control = game_control(&native.store())?;
    let name = EntryName::new("install.json")?;
    let standalone = readiness(install.clone());
    native.store().write(&control, &name, &standalone)?;
    let intent = BootstrapIntent {
        library_id: initialized.library.library_id,
        attempt: BootstrapAttempt {
            operation: Identifier::new("other-operation")?,
            attempt: Identifier::new("attempt")?,
        },
        source: Identifier::new("source")?,
        target: RelativePath::new("other-target")?,
        install,
        progress: BootstrapPhase::Reserved,
    };

    assert!(matches!(
        writer.try_write_bootstrap(&intent),
        Err(Error::GameAlreadyOwned)
    ));
    assert_eq!(writer.try_read_bootstrap(&intent.attempt.operation)?, None);
    assert_eq!(
        native.store().read::<InstallRecord>(&control, &name)?,
        Some(standalone)
    );
    assert_eq!(library.try_read(Ok)?.epoch, initialized.epoch);
    Ok(())
}

#[test]
fn preserve_intents_and_active_head_round_trip() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let store = native.store();
    let preserve = store.ensure_dirs(&native.control, &[EntryName::new("preserve")?])?;
    let heads = store.ensure_dirs(&preserve, &[EntryName::new("heads")?])?;
    let mut intent = PreserveIntent {
        target: RelativePath::new("game/save")?,
        generation: Identifier::new("generation")?,
        attempt: Identifier::new("save-old")?,
        predecessor: None,
        progress: PreservePhase::SavePending {
            rest: RestBinding {
                path: RelativePath::new("rest/original")?,
                identity: identity(),
            },
        },
    };
    intent.write(&store, &preserve)?;
    let mut head = PreserveHead {
        target: intent.target.clone(),
        generation: intent.generation.clone(),
        attempt: intent.attempt.clone(),
    };
    head.write(&store, &preserve, &heads)?;
    assert_eq!(
        PreserveHead::read(&store, &preserve, &heads, &head.target, &head.generation)?,
        Some(intent.clone())
    );
    if let PreservePhase::SavePending { rest } = intent.progress {
        intent.progress = PreservePhase::Saved { rest };
    } else {
        return Err(io::Error::other("expected pending save").into());
    }
    intent.write(&store, &preserve)?;
    let mut successor = PreserveIntent {
        attempt: Identifier::new("create-file")?,
        predecessor: Some(intent.attempt.clone()),
        progress: PreservePhase::CreateArmed,
        ..intent.clone()
    };
    successor.write(&store, &preserve)?;
    assert_eq!(
        PreserveHead::read(&store, &preserve, &heads, &head.target, &head.generation)?,
        Some(intent.clone())
    );
    head.attempt = successor.attempt.clone();
    head.write(&store, &preserve, &heads)?;
    successor.progress = PreservePhase::Bound {
        identity: identity(),
    };
    successor.write(&store, &preserve)?;
    assert_eq!(
        PreserveHead::read(&store, &preserve, &heads, &head.target, &head.generation)?,
        Some(successor)
    );
    assert_eq!(
        PreserveIntent::read(&store, &preserve, &intent.attempt)?,
        Some(intent.clone())
    );
    assert!(matches!(
        PreserveHead::read(
            &store,
            &preserve,
            &heads,
            &head.target,
            &Identifier::new("other")?
        ),
        Err(Error::BindingMismatch)
    ));
    let head_path = format!("preserve/heads/{}.json", head.target.digest());
    let future = br#"{"format":9,"data":null}"#;
    native.write_raw(&head_path, future)?;
    assert!(matches!(
        head.write(&store, &preserve, &heads),
        Err(Error::UnsupportedFormat(9))
    ));
    assert_eq!(native.read_raw(&head_path)?, future);
    Ok(())
}

fn baseline_entries() -> Result<[baseline::Entry; 3]> {
    let source_version = Identifier::new(VERSION)?;
    Ok([
        baseline::Entry {
            path: RelativePath::new("empty")?,
            mode: Some(0o755),
            source_version: source_version.clone(),
            content: Kind::Directory,
        },
        baseline::Entry {
            path: RelativePath::new("file")?,
            mode: Some(0o644),
            source_version: source_version.clone(),
            content: Kind::File {
                size: Counter(0),
                algorithm: HashAlgorithm::Sha256,
                hash: Digest::sha256(b""),
            },
        },
        baseline::Entry {
            path: RelativePath::new("link")?,
            mode: None,
            source_version,
            content: Kind::Symlink {
                target: String::from("file"),
            },
        },
    ])
}

#[test]
fn baseline_stream_checks_binding_footer_and_eof() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let store = native.store();
    let dir = &native.control;
    let entries = baseline_entries()?;
    let digest = Digest::sha256(b"manifest envelope");
    let cancel = CancellationToken::new();
    baseline::write(
        &store,
        dir,
        digest,
        &cancel,
        entries.clone().into_iter().map(Ok),
    )?;
    let mut visited = Vec::new();
    assert_eq!(
        baseline::read(&store, dir, digest, &cancel, |entry| {
            visited.push(entry);
            Ok(())
        })?,
        Counter(3)
    );
    assert_eq!(visited, entries);
    assert!(matches!(
        baseline::read(
            &store,
            dir,
            Digest::sha256(b"another envelope"),
            &cancel,
            |_| Ok(())
        ),
        Err(Error::BindingMismatch)
    ));
    let original = native.read_raw("baseline")?;
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        baseline::write(&store, dir, digest, &cancelled, []),
        Err(Error::Cancelled)
    ));
    assert_eq!(native.read_raw("baseline")?, original);
    let truncated = original
        .strip_suffix(b"\n")
        .ok_or_else(|| io::Error::other("missing footer newline"))?;
    native.write_raw("baseline", truncated)?;
    assert!(matches!(
        baseline::read(&store, dir, digest, &cancel, |_| Ok(())),
        Err(Error::InvalidMetadata(_))
    ));
    assert!(baseline::write(&store, dir, digest, &cancel, []).is_err());
    assert_eq!(native.read_raw("baseline")?, truncated);
    let mut changed = original.clone();
    let offset = changed
        .windows(b"file".len())
        .position(|window| window == b"file")
        .ok_or_else(|| io::Error::other("missing entry"))?;
    *changed
        .get_mut(offset)
        .ok_or_else(|| io::Error::other("missing byte"))? = b'g';
    native.write_raw("baseline", &changed)?;
    assert!(matches!(
        baseline::read(&store, dir, digest, &cancel, |_| Ok(())),
        Err(Error::InvalidMetadata("baseline completion mismatch"))
    ));
    let mut trailing = original;
    trailing.push(b' ');
    native.write_raw("baseline", &trailing)?;
    assert!(matches!(
        baseline::read(&store, dir, digest, &cancel, |_| Ok(())),
        Err(Error::InvalidMetadata("trailing baseline data"))
    ));
    let future = b"{\"format\":2}\n";
    native.write_raw("baseline", future)?;
    assert!(matches!(
        baseline::write(&store, dir, digest, &cancel, []),
        Err(Error::UnsupportedFormat(2))
    ));
    assert_eq!(native.read_raw("baseline")?, future);
    Ok(())
}

#[test]
fn cancelled_baseline_write_removes_its_staged_file() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let store = native.store();
    let dir = &native.control;
    let digest = Digest::sha256(b"manifest envelope");
    let cancel = CancellationToken::new();
    baseline::write(&store, dir, digest, &cancel, baseline_entries()?.map(Ok))?;
    let original = native.read_raw("baseline")?;
    let names = || {
        native
            .tree
            .read_dir(dir)?
            .collect::<std::result::Result<Vec<_>, _>>()
    };
    let [first, second, _] = baseline_entries()?;
    let entries = std::iter::once(Ok(first)).chain(std::iter::once_with(|| {
        assert_eq!(names()?.len(), 2);
        cancel.cancel();
        Ok(second)
    }));
    assert!(matches!(
        baseline::write(&store, dir, digest, &cancel, entries),
        Err(Error::Cancelled)
    ));
    assert_eq!(names()?, [EntryName::new("baseline")?]);
    assert_eq!(native.read_raw("baseline")?, original);
    Ok(())
}

#[test]
fn steam_map_fixture_round_trips_as_documented() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let store = native.store();
    let name = EntryName::new("steam-map.json")?;
    let bytes = include_bytes!("../fixtures/steam-map.json");
    native.write_raw("steam-map.json", bytes)?;
    let map: SteamMap = store
        .read(&native.control, &name)?
        .ok_or_else(|| io::Error::other("missing Steam map"))?;
    let [app, shortcut] = map.entries.as_slice() else {
        return Err(io::Error::other("expected two Steam mappings").into());
    };
    assert_eq!(
        app.platform,
        SteamPlatform::Linux {
            installation: LinuxInstallation::Flatpak,
        },
    );
    assert_eq!(app.app_id, Some(480));
    assert_eq!(
        shortcut.platform,
        SteamPlatform::Windows {
            installation: WindowsInstallation::Native,
        },
    );
    assert_eq!(shortcut.shortcut_id, Some(u32::MAX));
    store.write(&native.control, &name, &map)?;
    assert_eq!(store.read::<SteamMap>(&native.control, &name)?, Some(map));
    Ok(())
}

#[test]
fn steam_map_rejects_both_or_neither_id_and_bounds_input() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let store = native.store();
    let name = EntryName::new("steam-map.json")?;
    let fixture = include_str!("../fixtures/steam-map.json");
    for (from, to) in [
        ("\"shortcut_id\": null", "\"shortcut_id\": 17"),
        ("\"app_id\": 480", "\"app_id\": null"),
    ] {
        let invalid = fixture.replacen(from, to, 1);
        assert_ne!(invalid, fixture);
        native.write_raw("steam-map.json", invalid.as_bytes())?;
        assert!(matches!(
            store.read::<SteamMap>(&native.control, &name),
            Err(Error::InvalidMetadata(
                "Steam mapping must have exactly one ID"
            ))
        ));
    }
    let future = fixture.replacen("\"format\": 1", "\"format\": 2", 1);
    native.write_raw("steam-map.json", future.as_bytes())?;
    assert!(matches!(
        store.read::<SteamMap>(&native.control, &name),
        Err(Error::UnsupportedFormat(2))
    ));
    native.write_raw("steam-map.json", &vec![b' '; SteamMap::MAX_BYTES + 1])?;
    assert!(matches!(
        store.read::<SteamMap>(&native.control, &name),
        Err(Error::SizeLimit)
    ));
    Ok(())
}

#[derive(Deserialize)]
struct SignedFixtures {
    public_key: String,
    manifest: String,
    changed_manifest: String,
    old: String,
    current: String,
    conflict: String,
    changed_binding: String,
}

impl SignedFixtures {
    fn trust(&self) -> io::Result<TrustedKeySet<Content>> {
        let key = hex(&self.public_key)?;
        TrustedKeySet::new(&[KeyInput {
            public_key: &key,
            role: KeyRole::KEY_ROLE_CONTENT,
            ticket_status: None,
        }])
        .map_err(|error| io::Error::other(format!("{error:?}")))
    }
}

fn hex(value: &str) -> io::Result<Vec<u8>> {
    value
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).map_err(io::Error::other)?, 16)
                .map_err(io::Error::other)
        })
        .collect()
}

#[test]
fn foreign_change_marker_defers_descriptor_without_writing() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let input: SignedFixtures =
        serde_json::from_str(include_str!("../fixtures/signed-envelopes.json"))?;
    let trust = input.trust()?;
    let manifest = hex(&input.manifest)?;
    let bytes = hex(&input.current)?;
    let (manifest, _) = VerifiedManifest::verify(&manifest, &trust, Profile::Base)?;
    let (incoming, _) = VerifiedDescriptor::verify(
        &bytes,
        &trust,
        &manifest,
        &release()?,
        WindowsVariant::Installation,
    )?;
    let _writer = library.try_game_writer(Identifier::new(OTHER)?)?;
    seed_pending_installation(
        &native,
        &binding(OTHER)?,
        Epoch(Counter(0)),
        &ready_for_game(OTHER)?,
    )?;
    let cancel = CancellationToken::new();
    let marker = native.read_raw("change.json")?;
    let epoch = native.read_raw("epoch")?;
    assert!(matches!(
        library.try_accept_descriptor(&incoming, None, &cancel),
        Err(Error::ChangeDeferred)
    ));
    assert_eq!(native.read_raw("change.json")?, marker);
    assert_eq!(native.read_raw("epoch")?, epoch);
    assert_eq!(
        native
            .tree
            .open_dir(&native.control, &EntryName::new("descriptors")?)
            .err()
            .map(|error| error.kind()),
        Some(impluvium_platform::error::ErrorKind::NotFound),
    );
    Ok(())
}

#[test]
fn descriptor_floor_persists_without_replacing_installed_snapshot() -> TestResult {
    let root = TestRoot::new()?;
    let input: SignedFixtures =
        serde_json::from_str(include_str!("../fixtures/signed-envelopes.json"))?;
    let trust = input.trust()?;
    let manifest = hex(&input.manifest)?;
    let changed = hex(&input.changed_manifest)?;
    let (manifest_doc, _) = VerifiedManifest::verify(&manifest, &trust, Profile::Base)?;
    let (changed_doc, _) = VerifiedManifest::verify(&changed, &trust, Profile::Base)?;
    let release = release()?;
    let old = hex(&input.old)?;
    let current = hex(&input.current)?;
    let conflict = hex(&input.conflict)?;
    let changed_binding = hex(&input.changed_binding)?;
    let (old_doc, _) = VerifiedDescriptor::verify(
        &old,
        &trust,
        &manifest_doc,
        &release,
        WindowsVariant::Installation,
    )?;
    let (current_doc, _) = VerifiedDescriptor::verify(
        &current,
        &trust,
        &manifest_doc,
        &release,
        WindowsVariant::Installation,
    )?;
    let (conflict_doc, _) = VerifiedDescriptor::verify(
        &conflict,
        &trust,
        &manifest_doc,
        &release,
        WindowsVariant::Installation,
    )?;
    let (changed_descriptor, _) = VerifiedDescriptor::verify(
        &changed_binding,
        &trust,
        &changed_doc,
        &release,
        WindowsVariant::Installation,
    )?;
    let initial = old_doc.watermark();
    let ahead = current_doc.watermark();
    let binding = InstallBinding {
        release: release.clone(),
        manifest_id: manifest_doc.id(),
        generation: Identifier::new("installed-generation")?,
        descriptor: initial.snapshot.clone(),
    };
    let cancel = CancellationToken::new();
    {
        let native = Native::open(&root.0)?;
        let library = native.library();
        library.try_initialize(&library_record("library")?)?;
        library.try_accept_descriptor(&old_doc, None, &cancel)?;
        let store = native.store();
        let game = game_control(&store)?;
        descriptor::write_manifest(&store, &game, &binding, &manifest_doc)?;
        descriptor::write_snapshot(&store, &game, &binding, &old_doc)?;
        store.write(
            &game,
            &EntryName::new("install.json")?,
            &InstallRecord {
                binding: binding.clone(),
                status: InstallStatus::Installing,
                bootstrap: None,
            },
        )?;
        // Recreate the durable envelope left by an interrupted acceptance.
        let _lock = native.hold_library_lock()?;
        let directory = store.ensure_dirs(
            &native.control,
            &[
                EntryName::new("descriptors")?,
                EntryName::new(INSTANCE)?,
                EntryName::new(GAME)?,
                EntryName::new(VERSION)?,
            ],
        )?;
        let staged = EntryName::new("staged-envelope")?;
        let envelope = EntryName::new(format!("{}.envelope", ahead.snapshot.envelope_digest))?;
        let file = native.tree.create_file(&directory, &staged)?;
        assert_eq!(native.tree.write_at(&file, 0, &current)?, current.len(),);
        native.tree.sync_file(&file)?;
        native
            .tree
            .replace_file(&directory, &staged, file.as_ref(), &envelope, None)?;
        native.tree.sync_dir(&directory)?;
    }
    let native = Native::open(&root.0)?;
    let library = native.library();
    assert_eq!(
        library.try_descriptor_high_water(&release)?,
        Some(initial.clone())
    );
    assert!(matches!(
        library.try_accept_descriptor(&old_doc, Some(ahead), &cancel),
        Err(Error::StaleRevision)
    ));
    library.try_accept_descriptor(&current_doc, Some(initial), &cancel)?;
    assert_eq!(
        library.try_descriptor_high_water(&release)?,
        Some(ahead.clone())
    );
    assert_eq!(
        library.try_read_descriptor_envelope(&release, ahead.snapshot.envelope_digest)?,
        current,
    );
    assert!(matches!(
        library.try_accept_descriptor(&old_doc, Some(initial), &cancel),
        Err(Error::StaleRevision)
    ));
    assert!(matches!(
        library.try_accept_descriptor(&conflict_doc, None, &cancel),
        Err(Error::RevisionConflict)
    ));
    assert!(matches!(
        library.try_accept_descriptor(&changed_descriptor, None, &cancel),
        Err(Error::ManifestChanged)
    ));
    let store = native.store();
    let game = game_control(&store)?;
    let installed: InstallRecord = store
        .read(&game, &EntryName::new("install.json")?)?
        .ok_or_else(|| io::Error::other("missing install record"))?;
    assert_eq!(installed.binding, binding);
    let original_manifest = descriptor::read_manifest(&store, &game)?;
    assert_eq!(original_manifest, manifest);
    let (checked_manifest, _) = descriptor::verify_manifest(
        &original_manifest,
        &trust,
        Profile::Base,
        &installed.binding,
    )?;
    let original = descriptor::read_snapshot(&store, &game, &installed.binding)?;
    assert_eq!(original, old);
    let (cached, _) = descriptor::verify_snapshot(
        &original,
        &trust,
        &checked_manifest,
        &installed.binding,
        WindowsVariant::Installation,
    )?;
    assert_eq!(cached.watermark().snapshot.revision, Counter(1));
    assert_eq!(cached.descriptor().model().launch_options.len(), 1);
    assert_eq!(cached.descriptor().model().setup_steps.len(), 1);
    assert!(matches!(
        descriptor::verify_snapshot(
            &current,
            &trust,
            &checked_manifest,
            &installed.binding,
            WindowsVariant::Installation
        ),
        Err(Error::BindingMismatch)
    ));
    let damaged = format!(
        "game/.impluvium/descriptors/{}.envelope",
        binding.descriptor.envelope_digest,
    );
    fs::write(root.0.join(damaged), b"wrong bytes")?;
    assert!(matches!(
        descriptor::read_snapshot(&store, &game, &installed.binding),
        Err(Error::BindingMismatch)
    ));
    let watermark = format!("descriptors/{INSTANCE}/{GAME}/{VERSION}/high-water.json");
    let unknown = br#"{"format":7,"data":null}"#;
    native.write_raw(&watermark, unknown)?;
    assert!(matches!(
        library.try_accept_descriptor(&current_doc, None, &cancel),
        Err(Error::UnsupportedFormat(7))
    ));
    assert_eq!(native.read_raw(&watermark)?, unknown);
    Ok(())
}

fn game_control(store: &Store<'_, RealTree>) -> Result<Directory> {
    game_control_at(store, "game")
}

fn game_control_at(store: &Store<'_, RealTree>, target: &str) -> Result<Directory> {
    let tree = store.tree();
    let game = store.ensure_dirs(tree.root(), &[EntryName::new(target)?])?;
    Ok(tree.open_control_dir(&game)?)
}

fn write_test_installation(
    store: &Store<'_, RealTree>,
    target: &str,
    record: &InstallRecord,
) -> Result<()> {
    let control = game_control_at(store, target)?;
    store.write(&control, &EntryName::new("install.json")?, record)
}

struct InstallationDocuments {
    manifest: Vec<u8>,
    descriptor: Vec<u8>,
    trust: TrustedKeySet<Content>,
    release: ReleaseKey,
}

impl InstallationDocuments {
    fn for_game(game: &str) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let mut release = release()?;
        release.game = Identifier::new(game)?;
        if game == GAME {
            let fixture: SignedFixtures =
                serde_json::from_str(include_str!("../fixtures/signed-envelopes.json"))?;
            return Ok(Self {
                manifest: hex(&fixture.manifest)?,
                descriptor: hex(&fixture.current)?,
                trust: fixture.trust()?,
                release,
            });
        }
        #[derive(Deserialize)]
        struct SecondGame {
            game: String,
            manifest: String,
            descriptor: String,
        }

        #[derive(Deserialize)]
        struct Fixture {
            public_key: String,
            second: SecondGame,
        }

        let fixture: Fixture =
            serde_json::from_str(include_str!("../fixtures/bootstrap-envelopes.json"))?;
        assert_eq!(fixture.second.game, game);
        let trust = TrustedKeySet::new(&[KeyInput {
            public_key: &hex(&fixture.public_key)?,
            role: KeyRole::KEY_ROLE_CONTENT,
            ticket_status: None,
        }])
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
        Ok(Self {
            manifest: hex(&fixture.second.manifest)?,
            descriptor: hex(&fixture.second.descriptor)?,
            trust,
            release,
        })
    }

    fn verify(&self) -> Result<(VerifiedManifest<'_>, VerifiedDescriptor<'_>)> {
        let (manifest, _) = VerifiedManifest::verify(&self.manifest, &self.trust, Profile::Base)?;
        let (descriptor, _) = VerifiedDescriptor::verify(
            &self.descriptor,
            &self.trust,
            &manifest,
            &self.release,
            WindowsVariant::Installation,
        )?;
        Ok((manifest, descriptor))
    }
}

fn prepare_installation<T: Tree>(
    store: &Store<'_, T>,
    control: &T::Dir,
    manifest: &VerifiedManifest<'_>,
    snapshot: &VerifiedDescriptor<'_>,
) -> Result<InstallRecord> {
    let watermark = snapshot.watermark();
    let binding = InstallBinding {
        release: watermark.release.clone(),
        manifest_id: watermark.manifest_id,
        generation: Identifier::new("generation")?,
        descriptor: watermark.snapshot.clone(),
    };
    descriptor::write_manifest(store, control, &binding, manifest)?;
    descriptor::write_snapshot(store, control, &binding, snapshot)?;
    Ok(readiness(binding))
}

fn seed_pending_installation(
    native: &Native,
    binding: &ChangeBinding,
    epoch: Epoch,
    record: &InstallRecord,
) -> TestResult {
    native.store().write(
        &native.control,
        &EntryName::new("change.json")?,
        &ChangeRecord {
            binding: binding.clone(),
            before: epoch,
            installation_digest: Some(Digest::sha256(&serde_json::to_vec(record)?)),
        },
    )?;
    Ok(())
}

#[test]
fn installation_publish_refuses_a_second_target_and_leaves_one_owner() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let change = binding(GAME)?;
    let writer = library.try_game_writer(change.game.clone())?;
    let cancel = CancellationToken::new();
    let store = native.store();
    let first = game_control(&store)?;
    let second = game_control_at(&store, "other-target")?;
    let install = EntryName::new("install.json")?;
    let documents = InstallationDocuments::for_game(GAME)?;
    let (manifest, snapshot) = documents.verify()?;
    let record = prepare_installation(&store, &first, &manifest, &snapshot)?;
    assert!(matches!(
        writer.try_publish(&change, &cancel, |_| Ok(())),
        Err(Error::BindingMismatch)
    ));
    assert!(matches!(
        writer.try_recover(&change, &cancel, |_| Ok(Recovery::Published)),
        Err(Error::BindingMismatch)
    ));
    let epoch = writer.try_publish_installation(&change, &cancel, &record, &snapshot)?;
    assert_eq!(epoch, Epoch(Counter(1)));

    for generation in ["generation", "next-generation"] {
        let generation = Identifier::new(generation)?;
        let retargeted = ChangeBinding {
            publication: PublicationStep::Installation {
                generation: generation.clone(),
                target: RelativePath::new("other-target")?,
                status: record.status,
            },
            ..change.clone()
        };
        let mut candidate = record.clone();
        candidate.binding.generation = generation;
        assert!(matches!(
            writer.try_publish_installation(&retargeted, &cancel, &candidate, &snapshot),
            Err(Error::GameAlreadyOwned)
        ));
    }
    assert_eq!(library.try_read(Ok)?.epoch, epoch);
    assert_eq!(store.read::<InstallRecord>(&first, &install)?, Some(record));
    assert_eq!(store.read::<InstallRecord>(&second, &install)?, None);
    Ok(())
}

#[test]
fn installation_recovery_rejects_retargeting_a_pending_publication() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let change = binding(GAME)?;
    let writer = library.try_game_writer(change.game.clone())?;
    let cancel = CancellationToken::new();
    let store = native.store();
    let first = game_control(&store)?;
    let second = game_control_at(&store, "other-target")?;
    let install = EntryName::new("install.json")?;
    let documents = InstallationDocuments::for_game(GAME)?;
    let (manifest, snapshot) = documents.verify()?;
    let record = prepare_installation(&store, &first, &manifest, &snapshot)?;
    let first_epoch = writer.try_publish_installation(&change, &cancel, &record, &snapshot)?;
    assert_eq!(first_epoch, Epoch(Counter(1)));
    let mut next_record = record.clone();
    next_record.binding.generation = Identifier::new("next-generation")?;
    let interrupted = ChangeBinding {
        publication: PublicationStep::Installation {
            generation: next_record.binding.generation.clone(),
            target: RelativePath::new("game")?,
            status: next_record.status,
        },
        ..change
    };
    seed_pending_installation(&native, &interrupted, first_epoch, &next_record)?;
    let marker = native.read_raw("change.json")?;
    let epoch = native.read_raw("epoch")?;
    let retargeted = ChangeBinding {
        publication: PublicationStep::Installation {
            generation: next_record.binding.generation.clone(),
            target: RelativePath::new("other-target")?,
            status: next_record.status,
        },
        ..interrupted.clone()
    };
    assert!(matches!(
        writer.try_recover_installation(&retargeted, &cancel, &next_record, &snapshot),
        Err(Error::ChangeDeferred)
    ));
    assert_eq!(native.read_raw("change.json")?, marker);
    assert_eq!(native.read_raw("epoch")?, epoch);
    assert_eq!(store.read::<InstallRecord>(&first, &install)?, Some(record));
    assert_eq!(store.read::<InstallRecord>(&second, &install)?, None);

    let recovered =
        writer.try_recover_installation(&interrupted, &cancel, &next_record, &snapshot)?;
    assert_eq!(recovered, Epoch(Counter(2)));
    assert_eq!(library.try_read(Ok)?.epoch, recovered);
    assert_eq!(
        store.read::<InstallRecord>(&first, &install)?,
        Some(next_record)
    );
    assert_eq!(store.read::<InstallRecord>(&second, &install)?, None);
    Ok(())
}

#[test]
fn installation_republication_at_the_bound_target_can_replace_the_generation() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let bootstrapped = run_native_bootstrap(&library, "install", "game")?;
    assert_eq!(bootstrapped.epoch, Epoch(Counter(1)));
    let documents = InstallationDocuments::for_game(GAME)?;
    let (_, snapshot) = documents.verify()?;
    let mut change = binding(GAME)?;
    let writer = library.try_game_writer(change.game.clone())?;
    let cancel = CancellationToken::new();
    let store = native.store();
    let control = game_control(&store)?;
    let mut record = bootstrapped.installation;
    record.status = InstallStatus::Ready;

    for (expected, generation) in [
        (2, record.binding.generation.clone()),
        (3, Identifier::new("next-generation")?),
    ] {
        record.binding.generation = generation;
        change.publication = PublicationStep::Installation {
            generation: record.binding.generation.clone(),
            target: RelativePath::new("game")?,
            status: record.status,
        };
        let epoch = writer.try_publish_installation(&change, &cancel, &record, &snapshot)?;
        assert_eq!(epoch, Epoch(Counter(expected)));
        assert_eq!(library.try_read(Ok)?.epoch, epoch);
    }
    assert_eq!(
        store.read::<InstallRecord>(&control, &EntryName::new("install.json")?)?,
        Some(record)
    );
    Ok(())
}

#[test]
fn installation_rejects_missing_or_mismatched_descriptor_before_publication() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let installed = run_native_bootstrap(&library, "install", "game")?;
    let documents = InstallationDocuments::for_game(GAME)?;
    let (_, snapshot) = documents.verify()?;
    let mut candidate = installed.installation.clone();
    candidate.binding.generation = Identifier::new("next-generation")?;
    let change = ChangeBinding {
        publication: PublicationStep::Installation {
            generation: candidate.binding.generation.clone(),
            target: RelativePath::new("game")?,
            status: candidate.status,
        },
        ..binding(GAME)?
    };
    let writer = library.try_game_writer(change.game.clone())?;
    let cancel = CancellationToken::new();
    let install = root.0.join("game/.impluvium/install.json");
    let previous = fs::read(&install)?;
    let mut wrong_revision = candidate.clone();
    wrong_revision.binding.descriptor.revision.0 += 1;
    assert!(matches!(
        writer.try_publish_installation(&change, &cancel, &wrong_revision, &snapshot),
        Err(Error::BindingMismatch)
    ));

    candidate.binding.descriptor.envelope_digest = Digest::sha256(b"absent envelope");
    assert!(matches!(
        writer.try_publish_installation(&change, &cancel, &candidate, &snapshot),
        Err(error) if error.is_platform(ErrorKind::NotFound)
    ));
    assert!(matches!(
        native.read_raw("change.json"),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    ));
    assert_eq!(library.try_read(Ok)?.epoch, installed.epoch);
    assert_eq!(fs::read(&install)?, previous);

    seed_pending_installation(&native, &change, installed.epoch, &candidate)?;
    let marker = native.read_raw("change.json")?;
    let epoch = native.read_raw("epoch")?;
    assert!(matches!(
        writer.try_recover_installation(&change, &cancel, &candidate, &snapshot),
        Err(error) if error.is_platform(ErrorKind::NotFound)
    ));
    assert_eq!(native.read_raw("change.json")?, marker);
    assert_eq!(native.read_raw("epoch")?, epoch);
    assert_eq!(fs::read(&install)?, previous);
    Ok(())
}

#[test]
fn installation_preserves_published_bootstrap_provenance() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let installed = run_native_bootstrap(&library, "install", "game")?;
    let other_documents = InstallationDocuments::for_game(OTHER)?;
    let (other_manifest, other_snapshot) = other_documents.verify()?;
    let other_plan = InstallPlan::new(
        &other_manifest,
        &other_snapshot,
        Identifier::new("generation")?,
        TargetPlatform::Unix,
    )?;
    let other_request = BootstrapRequest {
        operation: Identifier::new("other-install")?,
        target: RelativePath::new("other-game")?,
        plan: &other_plan,
        known_descriptor: None,
    };
    let other_writer = library.try_game_writer(Identifier::new(OTHER)?)?;
    let cancel = CancellationToken::new();
    let other = bootstrap(&other_writer, &other_request, &cancel, &mut Vec::new())?;
    drop(other_writer);

    let documents = InstallationDocuments::for_game(GAME)?;
    let (_, snapshot) = documents.verify()?;
    let change = binding(GAME)?;
    let writer = library.try_game_writer(change.game.clone())?;
    let install = root.0.join("game/.impluvium/install.json");
    let previous = fs::read(&install)?;
    let mut candidate = installed.installation;
    candidate.status = InstallStatus::Ready;
    for provenance in [other.installation.bootstrap, None] {
        candidate.bootstrap = provenance;
        assert!(matches!(
            writer.try_publish_installation(&change, &cancel, &candidate, &snapshot),
            Err(Error::BindingMismatch)
        ));
        assert_eq!(library.try_read(Ok)?.epoch, other.epoch);
        assert_eq!(fs::read(&install)?, previous);
    }
    assert!(matches!(
        native.read_raw("change.json"),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    ));
    let other_writer = library.try_game_writer(Identifier::new(OTHER)?)?;
    let resumed = bootstrap(&other_writer, &other_request, &cancel, &mut Vec::new())?;
    assert_eq!(resumed.epoch, other.epoch);
    Ok(())
}

#[test]
fn installation_rejects_mismatched_records_and_recovery_checks_content() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let initial = library.try_initialize(&library_record("library")?)?.epoch;
    let change = binding(GAME)?;
    let writer = library.try_game_writer(change.game.clone())?;
    let cancel = CancellationToken::new();
    let documents = InstallationDocuments::for_game(GAME)?;
    let (manifest, snapshot) = documents.verify()?;
    let store = native.store();
    let tree = store.tree();
    tree.create_dir(tree.root(), &EntryName::new("game")?)?;
    let record = readiness(install_binding()?);
    assert!(matches!(
        writer.try_publish_installation(&change, &cancel, &record, &snapshot),
        Err(error) if error.is_platform(ErrorKind::NotFound)
    ));
    assert_eq!(library.try_read(Ok)?.epoch, initial);
    let control = game_control(&store)?;
    let record = prepare_installation(&store, &control, &manifest, &snapshot)?;
    let install = EntryName::new("install.json")?;

    for invalid in [
        InstallRecord {
            status: InstallStatus::SetupPending,
            ..record.clone()
        },
        ready_for_game(OTHER)?,
        readiness(InstallBinding {
            generation: Identifier::new("unbound-generation")?,
            ..record.binding.clone()
        }),
        readiness(InstallBinding {
            release: ReleaseKey {
                instance: Identifier::new("other-instance")?,
                ..record.binding.release.clone()
            },
            ..record.binding.clone()
        }),
    ] {
        assert!(matches!(
            writer.try_publish_installation(&change, &cancel, &invalid, &snapshot),
            Err(Error::BindingMismatch)
        ));
    }
    assert_eq!(library.try_read(Ok)?.epoch, initial);
    assert_eq!(store.read::<InstallRecord>(&control, &install)?, None);

    seed_pending_installation(&native, &change, initial, &record)?;
    let marker = native.read_raw("change.json")?;
    let different = readiness(InstallBinding {
        manifest_id: Digest::sha256(b"different manifest"),
        ..record.binding.clone()
    });
    assert!(matches!(
        writer.try_recover_installation(&change, &cancel, &different, &snapshot),
        Err(Error::BindingMismatch)
    ));
    assert_eq!(native.read_raw("change.json")?, marker);
    assert_eq!(store.read::<InstallRecord>(&control, &install)?, None);

    let epoch = writer.try_recover_installation(&change, &cancel, &record, &snapshot)?;
    assert_eq!(epoch, Epoch(Counter(1)));
    assert_eq!(library.try_read(Ok)?.epoch, epoch);
    assert_eq!(
        store.read::<InstallRecord>(&control, &install)?,
        Some(record)
    );
    Ok(())
}

#[test]
fn installation_rejects_reserved_target_prefixes_before_opening_a_marker() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let initial = library.try_initialize(&library_record("library")?)?.epoch;
    let writer = library.try_game_writer(Identifier::new(GAME)?)?;
    let record = readiness(install_binding()?);
    let documents = InstallationDocuments::for_game(GAME)?;
    let (_, snapshot) = documents.verify()?;
    for name in [".impluvium-probe-test", ".IMPLUVIUM-x"] {
        let change = ChangeBinding {
            publication: PublicationStep::Installation {
                generation: record.binding.generation.clone(),
                target: RelativePath::new(name)?,
                status: record.status,
            },
            ..binding(GAME)?
        };
        assert!(matches!(
            writer.try_publish_installation(&change, &CancellationToken::new(), &record, &snapshot),
            Err(Error::InvalidMetadata("invalid game target"))
        ));
        assert!(matches!(
            native.read_raw("change.json"),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
        assert_eq!(library.try_read(Ok)?.epoch, initial);
    }
    Ok(())
}

#[test]
fn installation_target_case_aliases_preserve_ownership_and_leave_no_marker() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let writer = library.try_game_writer(Identifier::new(GAME)?)?;
    let store = native.store();
    let upper_control = game_control_at(&store, "Game")?;
    let cancel = CancellationToken::new();
    let documents = InstallationDocuments::for_game(GAME)?;
    let (manifest, snapshot) = documents.verify()?;
    let record = prepare_installation(&store, &upper_control, &manifest, &snapshot)?;
    let lower = binding(GAME)?;
    let upper = ChangeBinding {
        publication: PublicationStep::Installation {
            generation: record.binding.generation.clone(),
            target: RelativePath::new("Game")?,
            status: record.status,
        },
        ..lower.clone()
    };
    let first = writer.try_publish_installation(&upper, &cancel, &record, &snapshot)?;
    assert_eq!(first, Epoch(Counter(1)));
    let install = EntryName::new("install.json")?;
    match writer.try_publish_installation(&lower, &cancel, &record, &snapshot) {
        Ok(epoch) => {
            assert_eq!(epoch, Epoch(Counter(2)));
            assert_eq!(library.try_read(Ok)?.epoch, epoch);
        }
        Err(Error::GameAlreadyOwned) => {
            assert_eq!(library.try_read(Ok)?.epoch, first);
            let lower_control = game_control_at(&store, "game")?;
            assert!(matches!(
                writer.try_publish_installation(&lower, &cancel, &record, &snapshot),
                Err(Error::GameAlreadyOwned)
            ));
            assert_eq!(store.read::<InstallRecord>(&lower_control, &install)?, None);
            assert_eq!(library.try_read(Ok)?.epoch, first);
        }
        Err(error) => return Err(error.into()),
    }
    assert_eq!(
        store.read::<InstallRecord>(&upper_control, &install)?,
        Some(record)
    );
    Ok(())
}

#[test]
fn installation_target_lookup_accepts_aliases_with_different_collision_keys() -> TestResult {
    use impluvium_protocol::path::collision_key;

    assert_ne!(collision_key(LISTED_TARGET), collision_key(LOOKUP_TARGET));
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let tree = AliasTree(&native.tree);
    let store = Store::new(&tree);
    let library = Library::new(Store::new(&tree), &native.control, &native.tree);
    library.try_initialize(&library_record("library")?)?;
    let control = game_control_at(&native.store(), LISTED_TARGET)?;
    let documents = InstallationDocuments::for_game(GAME)?;
    let (manifest, snapshot) = documents.verify()?;
    let record = prepare_installation(&store, &control, &manifest, &snapshot)?;
    let install = EntryName::new("install.json")?;
    assert_eq!(store.read::<InstallRecord>(&control, &install)?, None);
    let change = ChangeBinding {
        publication: PublicationStep::Installation {
            generation: record.binding.generation.clone(),
            target: RelativePath::new(LOOKUP_TARGET)?,
            status: record.status,
        },
        ..binding(GAME)?
    };
    let writer = library.try_game_writer(change.game.clone())?;
    let cancel = CancellationToken::new();
    let first = writer.try_publish_installation(&change, &cancel, &record, &snapshot)?;
    assert_eq!(first, Epoch(Counter(1)));
    assert_eq!(library.try_read(Ok)?.epoch, first);
    seed_pending_installation(&native, &change, first, &record)?;
    let recovered = writer.try_recover_installation(&change, &cancel, &record, &snapshot)?;
    assert_eq!(recovered, Epoch(Counter(2)));
    assert_eq!(library.try_read(Ok)?.epoch, recovered);
    assert_eq!(
        store.read::<InstallRecord>(&control, &install)?,
        Some(record)
    );
    Ok(())
}

struct TestLockObserver<'a, F> {
    tree: &'a RealTree,
    check: &'a F,
}

struct ObservedLock<'a, F> {
    inner: LockGuard,
    check: &'a F,
}

impl<F: Fn() -> Result<()>> HeldLock for ObservedLock<'_, F> {
    fn check_identity(&self) -> std::result::Result<(), PlatformError> {
        self.inner.check_identity()?;
        (self.check)().map_err(|error| {
            PlatformError::from_io(ErrorKind::Io, io::Error::other(error.to_string()))
        })
    }
}

impl<'a, F: Fn() -> Result<()>> LibraryLocks for TestLockObserver<'a, F> {
    type Guard = ObservedLock<'a, F>;

    fn try_library(&self, exclusive: bool) -> std::result::Result<Self::Guard, PlatformError> {
        let mode = if exclusive {
            LockMode::Exclusive
        } else {
            LockMode::Shared
        };
        Ok(ObservedLock {
            inner: self.tree.try_library_lock(mode)?,
            check: self.check,
        })
    }

    fn try_game(&self, game: &EntryName) -> std::result::Result<Self::Guard, PlatformError> {
        Ok(ObservedLock {
            inner: self.tree.try_game_lock(game, LockMode::Exclusive)?,
            check: self.check,
        })
    }
}

#[test]
fn installation_post_check_preserves_an_out_of_band_duplicate() -> TestResult {
    let documents = InstallationDocuments::for_game(GAME)?;
    let (manifest, snapshot) = documents.verify()?;
    for recovering in [false, true] {
        let root = TestRoot::new()?;
        let native = Native::open(&root.0)?;
        let initial = native
            .library()
            .try_initialize(&library_record("library")?)?
            .epoch;
        let store = native.store();
        let control = game_control(&store)?;
        let install = EntryName::new("install.json")?;
        let record = prepare_installation(&store, &control, &manifest, &snapshot)?;
        let change = binding(GAME)?;
        if recovering {
            seed_pending_installation(&native, &change, initial, &record)?;
        }
        let injected = Cell::new(false);
        let check = || {
            // Write a competing record outside the API after its checked write.
            if !injected.get()
                && store.read::<InstallRecord>(&control, &install)?.as_ref() == Some(&record)
            {
                write_test_installation(&store, "outside-target", &record)?;
                injected.set(true);
            }
            Ok(())
        };
        let locks = TestLockObserver {
            tree: &native.tree,
            check: &check,
        };
        let library = Library::new(native.store(), &native.control, &locks);
        let writer = library.try_game_writer(change.game.clone())?;
        let cancel = CancellationToken::new();
        let result = if recovering {
            writer.try_recover_installation(&change, &cancel, &record, &snapshot)
        } else {
            writer.try_publish_installation(&change, &cancel, &record, &snapshot)
        };
        assert!(injected.get());
        assert!(matches!(result, Err(Error::GameAlreadyOwned)));
        assert_eq!(
            store.read::<Epoch>(&native.control, &EntryName::new("epoch")?)?,
            Some(initial)
        );
        assert_eq!(
            store.read::<ChangeRecord>(&native.control, &EntryName::new("change.json")?)?,
            Some(ChangeRecord {
                binding: change.clone(),
                before: initial,
                installation_digest: Some(Digest::sha256(&serde_json::to_vec(&record)?)),
            })
        );
        let marker = native.read_raw("change.json")?;
        assert!(matches!(
            writer.try_recover_installation(&change, &cancel, &record, &snapshot),
            Err(Error::GameAlreadyOwned)
        ));
        assert_eq!(native.read_raw("change.json")?, marker);
        for target in ["game", "outside-target"] {
            let directory = game_control_at(&store, target)?;
            assert_eq!(
                store.read::<InstallRecord>(&directory, &install)?.as_ref(),
                Some(&record)
            );
        }
    }
    Ok(())
}

fn with_native_bootstrap_request<R>(
    operation: &str,
    target: &str,
    run: impl FnOnce(&BootstrapRequest<'_>) -> Result<R>,
) -> Result<R> {
    let documents = InstallationDocuments::for_game(GAME)
        .map_err(|_| Error::InvalidMetadata("signed installation fixture"))?;
    let (manifest, descriptor) = documents.verify()?;
    let plan = InstallPlan::new(
        &manifest,
        &descriptor,
        Identifier::new("generation")?,
        TargetPlatform::Unix,
    )?;
    let request = BootstrapRequest {
        operation: Identifier::new(operation)?,
        target: RelativePath::new(target)?,
        plan: &plan,
        known_descriptor: None,
    };
    run(&request)
}

fn run_native_bootstrap(
    library: &Library<'_, RealTree, RealTree>,
    operation: &str,
    target: &str,
) -> Result<Bootstrapped<Directory>> {
    with_native_bootstrap_request(operation, target, |request| {
        let writer = library.try_game_writer(request.plan.binding().release.game.clone())?;
        let mut leftovers = Vec::new();
        let result = bootstrap(&writer, request, &CancellationToken::new(), &mut leftovers);
        assert!(leftovers.is_empty());
        result
    })
}

fn seed_prepared_bootstrap(
    native: &Native,
    stage: &Directory,
    library_id: &Identifier,
    request: &BootstrapRequest<'_>,
) -> Result<BootstrapIntent> {
    let store = native.store();
    let source = Identifier::new(format!("source-{}", request.operation.as_str()))?;
    let game = store.ensure_dirs(stage, &[EntryName::new(source.as_str())?])?;
    let control = native.tree.open_bootstrap_game_control_dir(&game, true)?;
    let intent = BootstrapIntent {
        library_id: library_id.clone(),
        attempt: BootstrapAttempt {
            operation: request.operation.clone(),
            attempt: Identifier::new("attempt")?,
        },
        source,
        target: request.target.clone(),
        install: request.plan.binding().clone(),
        progress: BootstrapPhase::Prepared {
            identity: native.tree.dir_id(&game)?.into(),
        },
    };
    descriptor::write_manifest(&store, &control, &intent.install, request.plan.manifest())?;
    descriptor::write_snapshot(&store, &control, &intent.install, request.plan.descriptor())?;
    store.write(
        &control,
        &EntryName::new("install.json")?,
        &InstallRecord {
            binding: intent.install.clone(),
            status: InstallStatus::Installing,
            bootstrap: Some(intent.attempt.clone()),
        },
    )?;
    native.tree.sync_dir(&game)?;
    native.tree.sync_dir(stage)?;
    // Seed legacy claims without passing through the current owner check.
    let name = EntryName::new(format!("{}.json", request.operation.as_str()))?;
    store.write(stage, &name, &intent)?;
    Ok(intent)
}

fn seed_competing_bootstrap_intents(
    native: &Native,
    stage: &Directory,
    library_id: &Identifier,
) -> Result<[BootstrapIntent; 2]> {
    Ok([
        with_native_bootstrap_request("first", "first-target", |request| {
            seed_prepared_bootstrap(native, stage, library_id, request)
        })?,
        with_native_bootstrap_request("second", "second-target", |request| {
            seed_prepared_bootstrap(native, stage, library_id, request)
        })?,
    ])
}

#[test]
fn standalone_installation_blocks_prepared_bootstrap_publication_and_recovery() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let initialized = library.try_initialize(&library_record("library")?)?;
    let store = native.store();
    let stage = store.ensure_dirs(&native.control, &[EntryName::new("bootstrap")?])?;
    let intent = with_native_bootstrap_request("older", "vacant-target", |request| {
        seed_prepared_bootstrap(&native, &stage, &initialized.library.library_id, request)
    })?;
    let control = game_control(&store)?;
    let standalone = readiness(intent.install.clone());
    let install_name = EntryName::new("install.json")?;
    store.write(&control, &install_name, &standalone)?;
    let writer = library.try_game_writer(intent.install.release.game.clone())?;
    let change = ChangeBinding {
        instance: intent.install.release.instance.clone(),
        game: intent.install.release.game.clone(),
        publication: PublicationStep::Bootstrap {
            attempt: intent.attempt.clone(),
        },
    };
    let source = EntryName::new(intent.source.as_str())?;
    let target = EntryName::new(intent.target.as_str())?;
    let (bound, metadata) = native.tree.bind_move_source(&stage, &source)?;
    let mut moved = intent.clone();
    moved.progress = BootstrapPhase::Moved {
        identity: metadata.id.into(),
    };
    let publish = |step: &Publication<'_, RealTree>| {
        native
            .tree
            .move_no_replace(&bound, native.tree.root(), &target)?;
        step.confirm_bootstrap_moved(&moved)
    };
    let epoch = native.read_raw("epoch")?;
    let intent_bytes = native.read_raw("bootstrap/older.json")?;
    let cancel = CancellationToken::new();
    assert!(matches!(
        writer.try_publish(&change, &cancel, publish),
        Err(Error::GameAlreadyOwned)
    ));
    assert!(matches!(
        native.read_raw("change.json"),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    ));
    store.write(
        &native.control,
        &EntryName::new("change.json")?,
        &ChangeRecord {
            binding: change.clone(),
            before: initialized.epoch,
            installation_digest: None,
        },
    )?;
    let marker = native.read_raw("change.json")?;
    assert!(matches!(
        writer.try_recover(&change, &cancel, |step| {
            publish(step)?;
            Ok(Recovery::Published)
        }),
        Err(Error::GameAlreadyOwned)
    ));
    assert_eq!(native.read_raw("epoch")?, epoch);
    assert_eq!(native.read_raw("change.json")?, marker);
    assert_eq!(native.read_raw("bootstrap/older.json")?, intent_bytes);
    assert_eq!(native.tree.entry_metadata(&stage, &source)?.id, metadata.id);
    assert_eq!(
        store.read::<InstallRecord>(&control, &install_name)?,
        Some(standalone)
    );
    assert!(matches!(
        fs::symlink_metadata(root.0.join(intent.target.as_str())),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    ));
    drop(writer);
    assert!(matches!(
        run_native_bootstrap(&library, "older", "vacant-target"),
        Err(Error::GameAlreadyOwned)
    ));
    assert_eq!(native.read_raw("change.json")?, marker);
    Ok(())
}

#[test]
fn competing_bootstrap_intents_block_installation_publication_before_marker() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let initialized = library.try_initialize(&library_record("library")?)?;
    let stage = native
        .store()
        .ensure_dirs(&native.control, &[EntryName::new("bootstrap")?])?;
    let [first, second] =
        seed_competing_bootstrap_intents(&native, &stage, &initialized.library.library_id)?;
    let documents = InstallationDocuments::for_game(GAME)?;
    let (_, snapshot) = documents.verify()?;
    assert_eq!(first.install.generation, second.install.generation);
    let writer = library.try_game_writer(first.install.release.game.clone())?;
    let change = ChangeBinding {
        instance: first.install.release.instance.clone(),
        game: first.install.release.game.clone(),
        publication: PublicationStep::Installation {
            generation: first.install.generation.clone(),
            target: first.target.clone(),
            status: InstallStatus::Ready,
        },
    };
    assert!(matches!(
        writer.try_publish_installation(
            &change,
            &CancellationToken::new(),
            &readiness(first.install.clone()),
            &snapshot,
        ),
        Err(Error::GameAlreadyOwned)
    ));
    assert!(matches!(
        native.read_raw("change.json"),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    ));
    assert_eq!(library.try_read(Ok)?.epoch, initialized.epoch);
    for intent in [first, second] {
        assert_eq!(
            writer.try_read_bootstrap(&intent.attempt.operation)?,
            Some(intent)
        );
    }
    Ok(())
}

#[test]
fn conflicting_retained_intents_block_both_bootstrap_resumes() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let initialized = library.try_initialize(&library_record("library")?)?;
    let library_id = &initialized.library.library_id;
    let stage = native
        .store()
        .ensure_dirs(&native.control, &[EntryName::new("bootstrap")?])?;
    let claims = seed_competing_bootstrap_intents(&native, &stage, library_id)?;
    let first_bytes = native.read_raw("bootstrap/first.json")?;
    let second_bytes = native.read_raw("bootstrap/second.json")?;
    let epoch = native.read_raw("epoch")?;
    let cancel = CancellationToken::new();
    let documents = InstallationDocuments::for_game(OTHER)?;
    let (_, snapshot) = documents.verify()?;
    let bindings = claims.each_ref().map(|intent| ChangeBinding {
        instance: intent.install.release.instance.clone(),
        game: intent.install.release.game.clone(),
        publication: PublicationStep::Bootstrap {
            attempt: intent.attempt.clone(),
        },
    });

    for interrupted in [false, true] {
        let writer = library.try_game_writer(Identifier::new(GAME)?)?;
        let marker = if interrupted {
            let [first, second] = &bindings;
            native.store().write(
                &native.control,
                &EntryName::new("change.json")?,
                &ChangeRecord {
                    binding: first.clone(),
                    before: initialized.epoch,
                    installation_digest: None,
                },
            )?;
            let marker = native.read_raw("change.json")?;
            assert!(matches!(
                writer.try_recover(first, &cancel, |_| Ok(Recovery::BootstrapTargetConflict)),
                Err(Error::GameAlreadyOwned)
            ));
            assert!(matches!(
                writer.try_recover(second, &cancel, |_| Ok(Recovery::BootstrapTargetConflict)),
                Err(Error::ChangeDeferred)
            ));
            Some(marker)
        } else {
            for binding in &bindings {
                assert!(matches!(
                    writer.try_publish(binding, &cancel, |_| Err(Error::Cancelled)),
                    Err(Error::GameAlreadyOwned)
                ));
            }
            None
        };
        for intent in &claims {
            assert!(matches!(
                writer.try_write_bootstrap(intent),
                Err(Error::GameAlreadyOwned)
            ));
        }
        drop(writer);
        for intent in &claims {
            let result = run_native_bootstrap(
                &library,
                intent.attempt.operation.as_str(),
                intent.target.as_str(),
            );
            assert!(matches!(result, Err(Error::GameAlreadyOwned)));
            let source = native
                .tree
                .open_dir(&stage, &EntryName::new(intent.source.as_str())?)?;
            assert_eq!(
                intent.progress,
                BootstrapPhase::Prepared {
                    identity: native.tree.dir_id(&source)?.into(),
                }
            );
            assert!(matches!(
                fs::symlink_metadata(root.0.join(intent.target.as_str())),
                Err(error) if error.kind() == io::ErrorKind::NotFound
            ));
        }
        assert_eq!(native.read_raw("epoch")?, epoch);
        assert_eq!(native.read_raw("bootstrap/first.json")?, first_bytes);
        assert_eq!(native.read_raw("bootstrap/second.json")?, second_bytes);
        if let Some(marker) = marker {
            let other = library.try_game_writer(Identifier::new(OTHER)?)?;
            assert!(matches!(
                other.try_publish_installation(
                    &binding(OTHER)?,
                    &cancel,
                    &ready_for_game(OTHER)?,
                    &snapshot,
                ),
                Err(Error::ChangeDeferred)
            ));
            assert_eq!(native.read_raw("change.json")?, marker);
        } else {
            assert!(matches!(
                native.read_raw("change.json"),
                Err(error) if error.kind() == io::ErrorKind::NotFound
            ));
        }
    }
    Ok(())
}

#[test]
fn library_child() -> TestResult {
    let Some(path) = env::var_os("IMPLUVIUM_ENGINE_TEST_CHILD_ROOT") else {
        return Ok(());
    };
    let root = Path::new(&path);
    let mut action = String::new();
    io::stdin().read_to_string(&mut action)?;
    let native = Native::open(root)?;
    let library = native.library();
    match action.as_str() {
        "initialize" => {
            let attempted = library.try_initialize(&library_record("child-library")?);
            assert_eq!(attempted.err().map(|error| error.code()), Some("busy"));
            fs::write(root.join("child-attempted"), [])?;
            let confirmed = initialize(&library, "child-library")?;
            fs::write(
                root.join("child-result"),
                confirmed.library.library_id.as_str(),
            )?;
        }
        "publish" => {
            let writer = library.try_game_writer(Identifier::new(OTHER)?)?;
            let documents = InstallationDocuments::for_game(OTHER)?;
            let (_, snapshot) = documents.verify()?;
            let result = writer.try_publish_installation(
                &binding(OTHER)?,
                &CancellationToken::new(),
                &ready_for_game(OTHER)?,
                &snapshot,
            );
            assert!(matches!(result, Err(Error::ChangeDeferred)));
        }
        "bootstrap-busy" => {
            let result = run_native_bootstrap(&library, "contender", "other-target");
            assert_eq!(result.err().map(|error| error.code()), Some("busy"));
        }
        "bootstrap-conflict" => {
            let result = run_native_bootstrap(&library, "contender", "other-target");
            assert!(matches!(result, Err(Error::GameAlreadyOwned)));
        }
        _ => return Err(io::Error::other("unknown child action").into()),
    }
    Ok(())
}

#[test]
fn native_bootstrap_refuses_a_foreign_target_without_creating_control() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let target = root.0.join("example-game");
    fs::create_dir(&target)?;
    fs::write(target.join("keep"), b"foreign payload")?;
    let before = native.read_raw("epoch")?;
    let attempted = run_native_bootstrap(&library, "owner", "example-game");
    assert_eq!(
        attempted.err().map(|error| error.code()),
        Some("already_exists")
    );
    assert_eq!(native.read_raw("epoch")?, before);
    assert_eq!(fs::read(target.join("keep"))?, b"foreign payload");
    assert_eq!(fs::read_dir(&target)?.count(), 1);
    assert_eq!(
        fs::metadata(root.0.join(".impluvium/bootstrap"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound,
    );
    Ok(())
}

#[test]
fn native_bootstrap_publishes_one_owner_across_processes_with_different_targets() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let shared = root.0.join("shared");
    fs::create_dir(&shared)?;
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o770))?;
    let writer = library.try_game_writer(Identifier::new(GAME)?)?;
    TestChild::start(&root.0, "bootstrap-busy")?.finish()?;
    let winner = with_native_bootstrap_request("owner", "example-game", |request| {
        bootstrap(&writer, request, &CancellationToken::new(), &mut Vec::new())
    })?;
    drop(writer);

    TestChild::start(&root.0, "bootstrap-conflict")?.finish()?;
    assert_eq!(
        fs::symlink_metadata(root.0.join("other-target"))
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::NotFound)
    );
    assert_eq!(library.try_read(Ok)?.epoch, Epoch(Counter(1)));
    let result = run_native_bootstrap(&library, "owner", "example-game")?;
    assert_eq!(result.epoch, Epoch(Counter(1)));
    assert_eq!(result.installation, winner.installation);
    assert_eq!(
        native.tree.dir_id(&result.directory)?,
        native.tree.dir_id(&winner.directory)?
    );
    let control_name = EntryName::new(".impluvium")?;
    assert_eq!(
        native
            .tree
            .open_dir(&result.directory, &control_name)
            .unwrap_err()
            .kind(),
        impluvium_platform::error::ErrorKind::PermissionDenied,
    );
    let game_control = native
        .tree
        .open_bootstrap_game_control_dir(&result.directory, false)?;
    assert_eq!(
        native
            .store()
            .read::<InstallRecord>(&game_control, &EntryName::new("install.json")?)?,
        Some(winner.installation),
    );
    assert_eq!(fs::read_dir(root.0.join("example-game"))?.count(), 1);
    assert_eq!(
        fs::read_dir(root.0.join(".impluvium/bootstrap"))?.count(),
        1
    );
    Ok(())
}

struct TestChild(Child);

impl TestChild {
    fn start(root: &Path, action: &str) -> io::Result<Self> {
        let mut child = Self(
            Command::new(env::current_exe()?)
                .args(["--exact", "state::native_tests::library_child"])
                .env("IMPLUVIUM_ENGINE_TEST_CHILD_ROOT", root)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?,
        );
        let mut input = child
            .0
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing child stdin"))?;
        input.write_all(action.as_bytes())?;
        Ok(child)
    }

    fn finish(mut self) -> io::Result<()> {
        let start = Instant::now();
        loop {
            if let Some(status) = self.0.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(format!("child exited with {status}")))
                };
            }
            if start.elapsed() >= Duration::from_secs(10) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "child did not finish",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for TestChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn initialize(library: &Library<'_, RealTree, RealTree>, id: &str) -> Result<LibrarySnapshot> {
    let start = Instant::now();
    loop {
        match library.try_initialize(&library_record(id)?) {
            Err(error) if error.code() == "busy" && start.elapsed() < Duration::from_secs(5) => {
                thread::sleep(Duration::from_millis(5));
            }
            result => return result,
        }
    }
}

#[test]
fn two_processes_initialize_one_library() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    let held = native.hold_library_lock()?;
    let child = TestChild::start(&root.0, "initialize")?;
    let attempted = root.0.join("child-attempted");
    let start = Instant::now();
    loop {
        match fs::metadata(&attempted) {
            Ok(_) => break,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && start.elapsed() < Duration::from_secs(5) =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error.into()),
        }
    }
    drop(held);
    let initialized = initialize(&library, "parent-library")?;
    child.finish()?;
    assert_eq!(
        fs::read_to_string(root.0.join("child-result"))?,
        initialized.library.library_id.as_str()
    );
    assert_eq!(library.try_read(Ok)?, initialized);
    Ok(())
}

#[test]
fn another_process_defers_and_confirmed_epoch_survives_restart() -> TestResult {
    let root = TestRoot::new()?;
    let first = binding(GAME)?;
    let cancel = CancellationToken::new();
    let documents = InstallationDocuments::for_game(GAME)?;
    let (manifest, snapshot) = documents.verify()?;
    let state;
    {
        let native = Native::open(&root.0)?;
        let library = native.library();
        library.try_initialize(&library_record("library")?)?;
        let _writer = library.try_game_writer(Identifier::new(GAME)?)?;
        let store = native.store();
        let game = game_control(&store)?;
        // Recreate the interruption after epoch was durable and before cleanup.
        {
            let _lock = native.hold_library_lock()?;
            state = prepare_installation(&store, &game, &manifest, &snapshot)?;
            seed_pending_installation(&native, &first, Epoch(Counter(0)), &state)?;
            store.write(&game, &EntryName::new("install.json")?, &state)?;
            store.write(
                &native.control,
                &EntryName::new("epoch")?,
                &Epoch(Counter(1)),
            )?;
        }
        assert!(matches!(
            library.try_read(Ok),
            Err(Error::ChangeInterrupted)
        ));
        let stored_marker = native.read_raw("change.json")?;
        let epoch = native.read_raw("epoch")?;
        TestChild::start(&root.0, "publish")?.finish()?;
        assert_eq!(native.read_raw("change.json")?, stored_marker);
        assert_eq!(native.read_raw("epoch")?, epoch);
    }
    let native = Native::open(&root.0)?;
    let library = native.library();
    let writer = library.try_game_writer(Identifier::new(GAME)?)?;
    let store = native.store();
    let game = game_control(&store)?;
    let name = EntryName::new("install.json")?;
    assert_eq!(
        store.read::<InstallRecord>(&game, &name)?,
        Some(state.clone())
    );
    let recovered = writer.try_recover_installation(&first, &cancel, &state, &snapshot)?;
    assert_eq!(recovered, Epoch(Counter(1)));
    drop(writer);
    let second = library.try_game_writer(Identifier::new(OTHER)?)?;
    let other_control = game_control_at(&store, "other-game")?;
    let documents = InstallationDocuments::for_game(OTHER)?;
    let (manifest, snapshot) = documents.verify()?;
    let other_record = prepare_installation(&store, &other_control, &manifest, &snapshot)?;
    assert_eq!(
        second.try_publish_installation(&binding(OTHER)?, &cancel, &other_record, &snapshot)?,
        Epoch(Counter(2))
    );
    drop(second);
    let reopened = Native::open(&root.0)?;
    assert_eq!(reopened.library().try_read(Ok)?.epoch, Epoch(Counter(2)));
    Ok(())
}

#[test]
fn unknown_marker_and_overflow_block_publication() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let writer = library.try_game_writer(Identifier::new(GAME)?)?;
    let cancel = CancellationToken::new();
    let change = binding(GAME)?;
    let record = readiness(install_binding()?);
    let documents = InstallationDocuments::for_game(GAME)?;
    let (_, snapshot) = documents.verify()?;
    let unknown = br#"{"format":9,"data":null}"#;
    native.write_raw("change.json", unknown)?;
    assert!(matches!(
        writer.try_publish_installation(&change, &cancel, &record, &snapshot),
        Err(Error::UnsupportedFormat(9))
    ));
    assert!(matches!(
        library.try_read(Ok),
        Err(Error::UnsupportedFormat(9))
    ));
    assert_eq!(native.read_raw("change.json")?, unknown);
    let targetless = serde_json::to_vec(&serde_json::json!({
        "format": 1,
        "data": {
            "binding": {
                "instance": INSTANCE,
                "game": GAME,
                "publication": { "step": "installation", "generation": "generation" }
            },
            "before": "0"
        }
    }))?;
    native.write_raw("change.json", &targetless)?;
    assert!(matches!(
        writer.try_publish_installation(&change, &cancel, &record, &snapshot),
        Err(Error::InvalidMetadata(_))
    ));
    assert_eq!(native.read_raw("change.json")?, targetless);
    fs::remove_file(root.0.join(".impluvium/change.json"))?;
    let max = Epoch(Counter(u64::MAX));
    let name = EntryName::new("epoch")?;
    native.store().write(&native.control, &name, &max)?;
    assert!(matches!(
        writer.try_publish_installation(&change, &cancel, &record, &snapshot),
        Err(Error::EpochOverflow)
    ));
    assert_eq!(library.try_read(Ok)?.epoch, max);
    Ok(())
}

#[test]
fn only_the_responsible_writer_can_clear_an_unpublished_bootstrap_marker() -> TestResult {
    let root = TestRoot::new()?;
    let native = Native::open(&root.0)?;
    let library = native.library();
    library.try_initialize(&library_record("library")?)?;
    let writer = library.try_game_writer(Identifier::new(GAME)?)?;
    let other = library.try_game_writer(Identifier::new(OTHER)?)?;
    let attempt = BootstrapAttempt {
        operation: Identifier::new("operation")?,
        attempt: Identifier::new("attempt")?,
    };
    let mut intent = BootstrapIntent {
        library_id: Identifier::new("library")?,
        attempt: attempt.clone(),
        source: Identifier::new("source")?,
        target: RelativePath::new("Game")?,
        install: install_binding()?,
        progress: BootstrapPhase::Reserved,
    };
    writer.try_write_bootstrap(&intent)?;
    intent.progress = BootstrapPhase::Prepared {
        identity: identity(),
    };
    writer.try_write_bootstrap(&intent)?;
    let mut first = binding(GAME)?;
    first.publication = PublicationStep::Bootstrap { attempt };
    let cancel = CancellationToken::new();
    let documents = InstallationDocuments::for_game(OTHER)?;
    let (manifest, snapshot) = documents.verify()?;
    let interrupted = writer.try_publish(&first, &cancel, |_| Err(Error::Cancelled));
    assert!(
        matches!(&interrupted, Err(Error::Cancelled)),
        "{interrupted:?}"
    );
    let marker = native.read_raw("change.json")?;
    assert!(matches!(
        other.try_recover(&first, &cancel, |_| Ok(Recovery::BootstrapTargetConflict)),
        Err(Error::BindingMismatch)
    ));
    assert!(matches!(
        other.try_recover_installation(
            &binding(OTHER)?,
            &cancel,
            &ready_for_game(OTHER)?,
            &snapshot,
        ),
        Err(Error::ChangeDeferred)
    ));
    assert_eq!(native.read_raw("change.json")?, marker);
    assert_eq!(
        writer.try_recover(&first, &cancel, |_| Ok(Recovery::BootstrapTargetConflict))?,
        Epoch(Counter(0))
    );
    let store = native.store();
    let other_control = game_control_at(&store, "other-game")?;
    let other_record = prepare_installation(&store, &other_control, &manifest, &snapshot)?;
    assert_eq!(
        other.try_publish_installation(&binding(OTHER)?, &cancel, &other_record, &snapshot)?,
        Epoch(Counter(1))
    );
    Ok(())
}
