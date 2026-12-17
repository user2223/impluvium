// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Original signed envelopes and the library's per-release revision floor.

use impluvium_platform::{
    error::ErrorKind,
    tree::{EntryName, Tree},
};
use impluvium_protocol::{
    decode::Diagnostic,
    descriptor::{self, Context, Descriptor},
    envelope,
    ids::manifest_id,
    keys::{Content, TrustedKeySet},
    manifest::{self, Manifest, Profile},
    path::WindowsVariant,
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Counter, DescriptorSnapshot, Digest, InstallBinding, LocalRecord, ReleaseKey, Store,
    library::{HeldLock, Library, LibraryLocks},
    read_bounded,
};
use crate::{Error, Result, operation::checkpoint};

const MANIFEST: &str = "manifest";
const HIGH_WATER: &str = "high-water.json";

pub struct VerifiedManifest<'a> {
    bytes: &'a [u8],
    payload: &'a [u8],
    model: Manifest,
    id: Digest,
}

impl<'a> VerifiedManifest<'a> {
    pub fn verify(
        bytes: &'a [u8],
        trusted: &TrustedKeySet<Content>,
        profile: Profile,
    ) -> Result<(Self, Vec<Diagnostic>)> {
        let authenticated = envelope::authenticate(bytes, envelope::MANIFEST, trusted)?;
        let payload = authenticated.payload();
        let (model, warnings) = manifest::decode_payload(payload, profile)?;
        Ok((
            Self {
                bytes,
                payload,
                model,
                id: Digest(manifest_id(payload)),
            },
            warnings,
        ))
    }

    pub fn model(&self) -> &Manifest {
        &self.model
    }

    pub fn id(&self) -> Digest {
        self.id
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub fn envelope_digest(&self) -> Digest {
        Digest::sha256(self.bytes)
    }

    fn check_binding(&self, binding: &InstallBinding) -> Result<()> {
        if self.id != binding.manifest_id
            || self.model.game_id != binding.release.game.as_str()
            || self.model.version_id != binding.release.version.as_str()
        {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }
}

pub struct VerifiedDescriptor<'a> {
    bytes: &'a [u8],
    descriptor: Descriptor,
    watermark: DescriptorWatermark,
}

impl<'a> VerifiedDescriptor<'a> {
    pub fn verify(
        bytes: &'a [u8],
        trusted: &TrustedKeySet<Content>,
        manifest: &VerifiedManifest<'_>,
        release: &ReleaseKey,
        windows: WindowsVariant,
    ) -> Result<(Self, Vec<Diagnostic>)> {
        let context = Context {
            expected_version_id: release.version.as_str(),
            expected_game_id: Some(release.game.as_str()),
            manifest: manifest.model(),
            manifest_payload: manifest.payload,
            known_manifest_id: None,
            known_revision: None,
            windows,
        };
        let (descriptor, warnings) = descriptor::verify(bytes, trusted, &context)?;
        let watermark = DescriptorWatermark {
            release: release.clone(),
            manifest_id: manifest.id(),
            snapshot: DescriptorSnapshot {
                revision: Counter(descriptor.model().revision),
                envelope_digest: Digest::sha256(bytes),
            },
            payload_digest: Digest::sha256(descriptor.payload()),
        };
        Ok((
            Self {
                bytes,
                descriptor,
                watermark,
            },
            warnings,
        ))
    }

    pub fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub fn watermark(&self) -> &DescriptorWatermark {
        &self.watermark
    }

    pub fn check_known(&self, known: Option<&DescriptorWatermark>) -> Result<()> {
        check_floors(&self.watermark, [known, None])
    }

    pub(super) fn check_binding(&self, binding: &InstallBinding) -> Result<()> {
        if self.watermark.release != binding.release
            || self.watermark.manifest_id != binding.manifest_id
            || self.watermark.snapshot != binding.descriptor
        {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorWatermark {
    pub release: ReleaseKey,
    pub manifest_id: Digest,
    pub snapshot: DescriptorSnapshot,
    pub payload_digest: Digest,
}

impl LocalRecord for DescriptorWatermark {
    fn validate(&self) -> Result<()> {
        self.snapshot.validate()
    }
}

impl<T: Tree, L: LibraryLocks> Library<'_, T, L> {
    /// Compare against the caller's known state and the locked local floor.
    /// The caller verifies the incoming envelope before entering the lock.
    pub fn try_accept_descriptor(
        &self,
        incoming: &VerifiedDescriptor<'_>,
        known: Option<&DescriptorWatermark>,
        cancel: &CancellationToken,
    ) -> Result<DescriptorWatermark> {
        checkpoint(cancel)?;
        let candidate = incoming.watermark();
        self.with_lock(true, |lock| {
            checkpoint(cancel)?;
            if self.marker()?.is_some_and(|marker| {
                marker.binding.instance != candidate.release.instance
                    || marker.binding.game != candidate.release.game
            }) {
                return Err(Error::ChangeDeferred);
            }
            self.require_initialized()?;
            self.accept_descriptor_locked(incoming, known, cancel, lock)?;
            Ok(candidate.clone())
        })
    }

    pub(super) fn accept_descriptor_locked(
        &self,
        incoming: &VerifiedDescriptor<'_>,
        known: Option<&DescriptorWatermark>,
        cancel: &CancellationToken,
        lock: &L::Guard,
    ) -> Result<()> {
        let candidate = incoming.watermark();
        let store = self.store();
        let names = release_path(&candidate.release)?;
        let local = match open_dirs(store.tree(), self.control(), &names)? {
            Some(directory) => read_watermark(store, &directory, &candidate.release)?,
            None => None,
        };
        check_floors(candidate, [known, local.as_ref()])?;
        checkpoint(cancel)?;
        lock.check_identity()?;
        let directory = store.ensure_dirs(self.control(), &names)?;
        let name = envelope_name(candidate.snapshot.envelope_digest)?;
        store.write_immutable(
            &directory,
            &name,
            incoming.bytes(),
            envelope::RELEASE.max_envelope(),
        )?;
        checkpoint(cancel)?;
        lock.check_identity()?;
        store.write(&directory, &EntryName::new(HIGH_WATER)?, candidate)
    }

    pub fn try_descriptor_high_water(
        &self,
        release: &ReleaseKey,
    ) -> Result<Option<DescriptorWatermark>> {
        self.try_read(|_| {
            let store = self.store();
            let names = release_path(release)?;
            let Some(directory) = open_dirs(store.tree(), self.control(), &names)? else {
                return Ok(None);
            };
            read_watermark(store, &directory, release)
        })
    }

    /// Read an original envelope previously stored for this release. The
    /// caller authenticates it against the release's trust and manifest.
    pub fn try_read_descriptor_envelope(
        &self,
        release: &ReleaseKey,
        digest: Digest,
    ) -> Result<Vec<u8>> {
        self.try_read(|_| {
            let tree = self.store().tree();
            let Some(directory) = open_dirs(tree, self.control(), &release_path(release)?)? else {
                return Err(impluvium_platform::error::Error::new(ErrorKind::NotFound).into());
            };
            read_envelope(tree, &directory, digest)
        })
    }
}

/// Keep the exact independently verified manifest envelope for this generation.
pub fn write_manifest<T: Tree>(
    store: &Store<'_, T>,
    control: &T::Dir,
    binding: &InstallBinding,
    manifest: &VerifiedManifest<'_>,
) -> Result<()> {
    manifest.check_binding(binding)?;
    store.write_immutable(
        control,
        &EntryName::new(MANIFEST)?,
        manifest.bytes(),
        envelope::MANIFEST.max_envelope(),
    )
}

/// Read the original bytes. Use verify_manifest to authenticate them against
/// this generation before using the payload.
pub fn read_manifest<T: Tree>(store: &Store<'_, T>, control: &T::Dir) -> Result<Vec<u8>> {
    let file = store
        .tree()
        .open_file(control, &EntryName::new(MANIFEST)?)?;
    read_bounded(store.tree(), &file, envelope::MANIFEST.max_envelope())
}

pub fn verify_manifest<'a>(
    bytes: &'a [u8],
    trusted: &TrustedKeySet<Content>,
    profile: Profile,
    binding: &InstallBinding,
) -> Result<(VerifiedManifest<'a>, Vec<Diagnostic>)> {
    let (manifest, warnings) = VerifiedManifest::verify(bytes, trusted, profile)?;
    manifest.check_binding(binding)?;
    Ok((manifest, warnings))
}

pub fn write_snapshot<T: Tree>(
    store: &Store<'_, T>,
    control: &T::Dir,
    binding: &InstallBinding,
    descriptor: &VerifiedDescriptor<'_>,
) -> Result<()> {
    descriptor.check_binding(binding)?;
    let dir = store.ensure_dirs(control, &[EntryName::new("descriptors")?])?;
    store.write_immutable(
        &dir,
        &envelope_name(binding.descriptor.envelope_digest)?,
        descriptor.bytes(),
        envelope::RELEASE.max_envelope(),
    )
}

pub fn read_snapshot<T: Tree>(
    store: &Store<'_, T>,
    control: &T::Dir,
    binding: &InstallBinding,
) -> Result<Vec<u8>> {
    let tree = store.tree();
    let dir = tree.open_dir(control, &EntryName::new("descriptors")?)?;
    read_envelope(tree, &dir, binding.descriptor.envelope_digest)
}

fn read_envelope<T: Tree>(tree: &T, dir: &T::Dir, digest: Digest) -> Result<Vec<u8>> {
    let file = tree.open_file(dir, &envelope_name(digest)?)?;
    let bytes = read_bounded(tree, &file, envelope::RELEASE.max_envelope())?;
    if Digest::sha256(&bytes) != digest {
        return Err(Error::BindingMismatch);
    }
    Ok(bytes)
}

/// Reverify a bound snapshot during resume, independently of the network
/// revision floor. The original bindings and the stored digest must match.
pub fn verify_snapshot<'a>(
    bytes: &'a [u8],
    trusted: &TrustedKeySet<Content>,
    manifest: &VerifiedManifest<'_>,
    binding: &InstallBinding,
    windows: WindowsVariant,
) -> Result<(VerifiedDescriptor<'a>, Vec<Diagnostic>)> {
    let (descriptor, warnings) =
        VerifiedDescriptor::verify(bytes, trusted, manifest, &binding.release, windows)?;
    descriptor.check_binding(binding)?;
    Ok((descriptor, warnings))
}

fn read_watermark<T: Tree>(
    store: &Store<'_, T>,
    dir: &T::Dir,
    release: &ReleaseKey,
) -> Result<Option<DescriptorWatermark>> {
    let watermark: Option<DescriptorWatermark> = store.read(dir, &EntryName::new(HIGH_WATER)?)?;
    if watermark
        .as_ref()
        .is_some_and(|watermark| &watermark.release != release)
    {
        return Err(Error::BindingMismatch);
    }
    Ok(watermark)
}

fn check_floors(
    candidate: &DescriptorWatermark,
    known: [Option<&DescriptorWatermark>; 2],
) -> Result<()> {
    let mut revision = Counter(0);
    for floor in known.into_iter().flatten() {
        floor.validate()?;
        if candidate.release != floor.release {
            return Err(Error::BindingMismatch);
        }
        if candidate.manifest_id != floor.manifest_id {
            return Err(Error::ManifestChanged);
        }
        revision = revision.max(floor.snapshot.revision);
    }
    if candidate.snapshot.revision < revision {
        return Err(Error::StaleRevision);
    }
    if known.into_iter().flatten().any(|floor| {
        candidate.snapshot.revision == floor.snapshot.revision
            && candidate.payload_digest != floor.payload_digest
    }) {
        return Err(Error::RevisionConflict);
    }
    Ok(())
}

fn envelope_name(digest: Digest) -> Result<EntryName> {
    Ok(EntryName::new(format!("{digest}.envelope"))?)
}

fn release_path(release: &ReleaseKey) -> Result<[EntryName; 4]> {
    Ok([
        EntryName::new("descriptors")?,
        release.instance.entry_name()?,
        release.game.entry_name()?,
        release.version.entry_name()?,
    ])
}

fn open_dirs<T: Tree>(tree: &T, parent: &T::Dir, names: &[EntryName]) -> Result<Option<T::Dir>> {
    let (name, rest) = names
        .split_first()
        .ok_or(Error::InvalidMetadata("empty release path"))?;
    let directory = match tree.open_dir(parent, name) {
        Ok(directory) => directory,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if rest.is_empty() {
        Ok(Some(directory))
    } else {
        open_dirs(tree, &directory, rest)
    }
}
