// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(target_os = "linux")]

#[path = "support/native.rs"]
mod native;

use std::{
    env, fs,
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use impluvium_engine::{
    Error, Result,
    config::Config,
    operation::CancellationToken,
    state::{
        BootstrapAttempt, BootstrapIntent, BootstrapPhase, ChangeBinding, Counter,
        DescriptorSnapshot, Digest, Epoch, Identifier, InstallBinding, InstallRecord,
        InstallStatus, LibraryRecord, LocalRecord, ObjectIdentity, PlatformProbe, PreserveHead,
        PreserveIntent, PreservePhase, PublicationStep, RelativePath, ReleaseKey, RestBinding,
        RootProbe, Store,
        baseline::{self, HashAlgorithm, Kind},
        descriptor::{self, VerifiedDescriptor, VerifiedManifest},
        library::{Library, LibrarySnapshot, Recovery},
        read_bounded,
        steam_map::{LinuxInstallation, SteamMap, SteamPlatform, WindowsInstallation},
    },
};
use impluvium_platform::{
    linux::{Directory, RealTree},
    tree::{EntryName, ObjectId, Tree},
};
use impluvium_protocol::{
    keys::{Content, KeyInput, TrustedKeySet},
    manifest::Profile,
    path::WindowsVariant,
    proto::impluvium::signed::v1::KeyRole,
};
use serde::Deserialize;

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
    Ok(ChangeBinding {
        game: Identifier::new(game)?,
        instance: Identifier::new(INSTANCE)?,
        publication: PublicationStep::Installation {
            generation: Identifier::new("generation")?,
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
    let bytes = include_bytes!("fixtures/steam-map.json");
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
    let fixture = include_str!("fixtures/steam-map.json");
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
        serde_json::from_str(include_str!("fixtures/signed-envelopes.json"))?;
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
    let writer = library.try_game_writer(Identifier::new(OTHER)?)?;
    let cancel = CancellationToken::new();
    assert!(matches!(
        writer.try_publish(&binding(OTHER)?, &cancel, |_| Err(Error::Cancelled)),
        Err(Error::Cancelled)
    ));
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
        serde_json::from_str(include_str!("fixtures/signed-envelopes.json"))?;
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
    let tree = store.tree();
    let game = store.ensure_dirs(tree.root(), &[EntryName::new("game")?])?;
    Ok(tree.open_control_dir(&game)?)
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
            let result = writer.try_publish(&binding(OTHER)?, &CancellationToken::new(), |_| {
                Err(Error::InvalidMetadata("must not publish"))
            });
            assert!(matches!(result, Err(Error::ChangeDeferred)));
        }
        _ => return Err(io::Error::other("unknown child action").into()),
    }
    Ok(())
}

struct TestChild(Child);

impl TestChild {
    fn start(root: &Path, action: &str) -> io::Result<Self> {
        let mut child = Self(
            Command::new(env::current_exe()?)
                .args(["--exact", "library_child"])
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
    let state = readiness(install_binding()?);
    {
        let native = Native::open(&root.0)?;
        let library = native.library();
        library.try_initialize(&library_record("library")?)?;
        let writer = library.try_game_writer(Identifier::new(GAME)?)?;
        let store = native.store();
        let game = game_control(&store)?;
        let interrupted = CancellationToken::new();
        let result = writer.try_publish(&first, &interrupted, |_| {
            store.write(&game, &EntryName::new("install.json")?, &state)?;
            interrupted.cancel();
            Ok(())
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        // Recreate the interruption after epoch was durable and before cleanup.
        {
            let _lock = native.hold_library_lock()?;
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
    let recovered = writer.try_recover(&first, &cancel, |_| {
        let found: Option<InstallRecord> = store.read(&game, &name)?;
        assert_eq!(found, Some(state.clone()));
        store.write(&game, &name, &state)?;
        Ok(Recovery::Published)
    })?;
    assert_eq!(recovered, Epoch(Counter(1)));
    drop(writer);
    let second = library.try_game_writer(Identifier::new(OTHER)?)?;
    assert_eq!(
        second.try_publish(&binding(OTHER)?, &cancel, |_| Ok(()))?,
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
    let unknown = br#"{"format":9,"data":null}"#;
    native.write_raw("change.json", unknown)?;
    assert!(matches!(
        writer.try_publish(&change, &cancel, |_| Ok(())),
        Err(Error::UnsupportedFormat(9))
    ));
    assert!(matches!(
        library.try_read(Ok),
        Err(Error::UnsupportedFormat(9))
    ));
    assert_eq!(native.read_raw("change.json")?, unknown);
    fs::remove_file(root.0.join(".impluvium/change.json"))?;
    let max = Epoch(Counter(u64::MAX));
    let name = EntryName::new("epoch")?;
    native.store().write(&native.control, &name, &max)?;
    assert!(matches!(
        writer.try_publish(&change, &cancel, |_| Ok(())),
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
        other.try_recover(&binding(OTHER)?, &cancel, |_| Ok(
            Recovery::BootstrapTargetConflict
        )),
        Err(Error::ChangeDeferred)
    ));
    assert_eq!(native.read_raw("change.json")?, marker);
    assert_eq!(
        writer.try_recover(&first, &cancel, |_| Ok(Recovery::BootstrapTargetConflict))?,
        Epoch(Counter(0))
    );
    assert_eq!(
        other.try_publish(&binding(OTHER)?, &cancel, |_| Ok(()))?,
        Epoch(Counter(1))
    );
    Ok(())
}
