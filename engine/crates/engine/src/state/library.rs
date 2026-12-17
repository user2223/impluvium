// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Library locking and publication. These calls run on the blocking pool.

use impluvium_platform::{
    error::{Error as PlatformError, ErrorKind},
    tree::{EntryKind, EntryName, ObjectId, Tree},
};
use impluvium_protocol::path::collision_key;
use tokio_util::sync::CancellationToken;

#[cfg(any(target_os = "linux", test))]
use super::descriptor::DescriptorWatermark;
use super::{
    BootstrapIntent, BootstrapPhase, ChangeBinding, ChangeRecord, Counter, Digest, Epoch,
    Identifier, InstallRecord, InstallStatus, LibraryRecord, LocalRecord, PublicationStep,
    RelativePath, Store,
    codec::encode,
    descriptor::{self, VerifiedDescriptor},
    game_target_name,
};
use crate::{Error, Result, operation::checkpoint};

const LIBRARY: &str = "library.json";
const EPOCH: &str = "epoch";
const CHANGE: &str = "change.json";

/// A held advisory lock whose file identity can be checked.
pub trait HeldLock {
    fn check_identity(&self) -> std::result::Result<(), PlatformError>;
}

/// Nonblocking lock acquisition for the library root associated with a store.
pub trait LibraryLocks {
    type Guard: HeldLock;

    fn try_library(&self, exclusive: bool) -> std::result::Result<Self::Guard, PlatformError>;
    fn try_game(&self, game: &EntryName) -> std::result::Result<Self::Guard, PlatformError>;
}

/// Access to the protected metadata of an existing game.
pub trait LibraryTree: Tree {
    /// Open the existing control directory without following links or creating
    /// it. Return `NotFound` if it is absent.
    fn open_game_control(&self, game: &Self::Dir) -> std::result::Result<Self::Dir, PlatformError>;
}

#[cfg(target_os = "linux")]
mod linux {
    use impluvium_platform::{
        error::Error,
        linux::{Directory, LockGuard, LockMode, RealTree},
        tree::EntryName,
    };

    use super::{HeldLock, LibraryLocks, LibraryTree};

    impl LibraryTree for RealTree {
        fn open_game_control(&self, game: &Directory) -> Result<Directory, Error> {
            self.open_bootstrap_game_control_dir(game, false)
        }
    }

    impl HeldLock for LockGuard {
        fn check_identity(&self) -> Result<(), Error> {
            Self::check_identity(self)
        }
    }

    impl LibraryLocks for RealTree {
        type Guard = LockGuard;

        fn try_library(&self, exclusive: bool) -> Result<LockGuard, Error> {
            let mode = if exclusive {
                LockMode::Exclusive
            } else {
                LockMode::Shared
            };
            self.try_library_lock(mode)
        }

        fn try_game(&self, game: &EntryName) -> Result<LockGuard, Error> {
            self.try_game_lock(game, LockMode::Exclusive)
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LibrarySnapshot {
    pub library: LibraryRecord,
    pub epoch: Epoch,
}

/// The caller supplies a trusted control directory and locks for the same
/// root. The control handle must have been opened without following links.
pub struct Library<'a, T: Tree, L: LibraryLocks> {
    store: Store<'a, T>,
    control: &'a T::Dir,
    locks: &'a L,
}

impl<'a, T: Tree, L: LibraryLocks> Library<'a, T, L> {
    pub fn new(store: Store<'a, T>, control: &'a T::Dir, locks: &'a L) -> Self {
        Self {
            store,
            control,
            locks,
        }
    }

    /// Initialize once with the caller's candidate ID and root probes. A
    /// contender receives Busy and can retry outside the library lock.
    pub fn try_initialize(&self, candidate: &LibraryRecord) -> Result<LibrarySnapshot> {
        self.with_lock(true, |lock| {
            self.require_clear()?;
            let library_name = EntryName::new(LIBRARY)?;
            let epoch_name = EntryName::new(EPOCH)?;
            // Read both before doing any work, including recovery of initialization.
            let library = self
                .store
                .read::<LibraryRecord>(self.control, &library_name)?;
            let epoch = self.store.read::<Epoch>(self.control, &epoch_name)?;
            if let Some(library) = library {
                let epoch = epoch.ok_or(Error::InvalidMetadata("missing epoch"))?;
                if self.store.confirm::<Epoch>(self.control, &epoch_name)? != epoch
                    || self
                        .store
                        .confirm::<LibraryRecord>(self.control, &library_name)?
                        != library
                {
                    return Err(Error::BindingMismatch);
                }
                lock.check_identity()?;
                return Ok(LibrarySnapshot { library, epoch });
            }
            let initial = Epoch(Counter(0));
            match epoch {
                Some(epoch) if epoch == initial => {
                    if self.store.confirm::<Epoch>(self.control, &epoch_name)? != initial {
                        return Err(Error::BindingMismatch);
                    }
                }
                None => self.store.write(self.control, &epoch_name, &initial)?,
                Some(_) => return Err(Error::InvalidMetadata("epoch without library")),
            }
            lock.check_identity()?;
            self.store.write(self.control, &library_name, candidate)?;
            Ok(LibrarySnapshot {
                library: candidate.clone(),
                epoch: initial,
            })
        })
    }

    /// Read a consistent view, reporting an open marker without changing it.
    /// The callback may only do short reads and must avoid acquiring game locks.
    pub fn try_read<R>(&self, read: impl FnOnce(LibrarySnapshot) -> Result<R>) -> Result<R> {
        self.with_lock(false, |_| {
            self.require_clear()?;
            read(self.snapshot()?)
        })
    }

    /// Acquire the game lock before any short library lock needed by a writer.
    pub fn try_game_writer(&self, game: Identifier) -> Result<GameWriter<'_, 'a, T, L>> {
        let lock = self.locks.try_game(&game.entry_name()?)?;
        lock.check_identity()?;
        Ok(GameWriter {
            library: self,
            lock,
            game,
        })
    }

    pub(super) fn with_lock<R>(
        &self,
        exclusive: bool,
        work: impl FnOnce(&L::Guard) -> Result<R>,
    ) -> Result<R> {
        let lock = self.locks.try_library(exclusive)?;
        lock.check_identity()?;
        let result = work(&lock)?;
        lock.check_identity()?;
        Ok(result)
    }

    pub(super) fn require_initialized(&self) -> Result<()> {
        self.snapshot().map(|_| ())
    }

    pub(super) fn store(&self) -> &Store<'a, T> {
        &self.store
    }

    pub(super) fn control(&self) -> &T::Dir {
        self.control
    }

    pub(super) fn marker(&self) -> Result<Option<ChangeRecord>> {
        self.store.read(self.control, &EntryName::new(CHANGE)?)
    }

    fn require_clear(&self) -> Result<()> {
        if self.marker()?.is_some() {
            return Err(Error::ChangeInterrupted);
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<LibrarySnapshot> {
        let library = self
            .store
            .read(self.control, &EntryName::new(LIBRARY)?)?
            .ok_or(Error::InvalidMetadata("missing library record"))?;
        let epoch = self
            .store
            .read(self.control, &EntryName::new(EPOCH)?)?
            .ok_or(Error::InvalidMetadata("missing epoch"))?;
        Ok(LibrarySnapshot { library, epoch })
    }
}

/// A game lock held across short publication transactions. Only the matching
/// game can resume or remove an open marker.
pub struct GameWriter<'library, 'store, T: Tree, L: LibraryLocks> {
    library: &'library Library<'store, T, L>,
    lock: L::Guard,
    game: Identifier,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) struct BootstrapStatus {
    pub snapshot: LibrarySnapshot,
    pub intent: Result<Option<BootstrapIntent>>,
    pub marker: Result<Option<ChangeRecord>>,
}

/// The responsible writer verifies actual names, identities and state and
/// repeats missing barriers before returning Published.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Recovery {
    Published,
    BootstrapTargetConflict,
}

#[derive(Clone, Copy)]
enum ChangeMode {
    Publish,
    Recover,
}

#[derive(Clone, Copy)]
enum OwnershipClaim<'a> {
    Bootstrap(Option<&'a BootstrapIntent>),
    Installation {
        identity: Option<ObjectId>,
        /// Required after publication. Before the write, the target may have
        /// no record or a previous generation that the write replaces.
        published_generation: Option<&'a Identifier>,
    },
}

impl<T: Tree, L: LibraryLocks> GameWriter<'_, '_, T, L> {
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn game(&self) -> &Identifier {
        &self.game
    }

    pub(crate) fn store(&self) -> &Store<'_, T> {
        self.library.store()
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn bootstrap_dir(&self) -> Result<Option<T::Dir>> {
        self.library.open_bootstrap()
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn bootstrap_status(
        &self,
        operation: &Identifier,
        instance: &Identifier,
    ) -> Result<BootstrapStatus>
    where
        T: LibraryTree,
    {
        self.lock.check_identity()?;
        self.library.with_lock(false, |_| {
            let snapshot = self.library.snapshot()?;
            let intent = match self.library.open_bootstrap()? {
                Some(dir) => self.read_bootstrap(&dir, operation, &snapshot.library.library_id),
                None => Ok(None),
            };
            let intent = intent.and_then(|intent| {
                if intent
                    .as_ref()
                    .is_some_and(|intent| &intent.install.release.instance != instance)
                {
                    return Err(Error::BindingMismatch);
                }
                self.ensure_sole_owner(
                    &snapshot.library.library_id,
                    instance,
                    OwnershipClaim::Bootstrap(intent.as_ref()),
                )?;
                Ok(intent)
            });
            Ok(BootstrapStatus {
                snapshot,
                intent,
                marker: self.library.marker(),
            })
        })
    }

    /// Confirm the absence of a marker after a prior removal that might
    /// have been interrupted before the parent barrier.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn confirm_bootstrap_closed(&self, intent: &BootstrapIntent) -> Result<Epoch>
    where
        T: LibraryTree,
    {
        self.lock.check_identity()?;
        self.library.with_lock(true, |lock| {
            if self.library.marker()?.is_some() {
                return Err(Error::ChangeDeferred);
            }
            let snapshot = self.library.snapshot()?;
            let dir = self
                .library
                .open_bootstrap()?
                .ok_or(Error::BindingMismatch)?;
            if self
                .read_bootstrap(
                    &dir,
                    &intent.attempt.operation,
                    &snapshot.library.library_id,
                )?
                .as_ref()
                != Some(intent)
            {
                return Err(Error::BindingMismatch);
            }
            self.ensure_sole_owner(
                &snapshot.library.library_id,
                &intent.install.release.instance,
                OwnershipClaim::Bootstrap(Some(intent)),
            )?;
            self.lock.check_identity()?;
            lock.check_identity()?;
            self.store().tree().sync_dir(self.library.control)?;
            Ok(snapshot.epoch)
        })
    }

    /// Confirm the marker, run a short publication step, advance epoch and
    /// remove the marker. The callback confirms all publication barriers.
    /// An error or cancellation leaves a confirmed marker for recovery.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn try_publish(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        publish: impl FnOnce(&Publication<'_, T>) -> Result<()>,
    ) -> Result<Epoch>
    where
        T: LibraryTree,
    {
        self.change(
            binding,
            cancel,
            ChangeMode::Publish,
            None,
            |publication, _| {
                publish(publication)?;
                Ok(Recovery::Published)
            },
        )
    }

    /// Recover only the exact pending binding. BootstrapTargetConflict requires
    /// proof that this bootstrap attempt published nothing. It leaves epoch
    /// unchanged and clears the marker to allow other games to proceed.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn try_recover(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        recover: impl FnOnce(&Publication<'_, T>) -> Result<Recovery>,
    ) -> Result<Epoch>
    where
        T: LibraryTree,
    {
        self.change(
            binding,
            cancel,
            ChangeMode::Recover,
            None,
            |publication, _| recover(publication),
        )
    }

    /// Publish this record in the existing game control directory at the bound target.
    /// The verified descriptor must match the record and the cached envelope.
    pub fn try_publish_installation(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        record: &InstallRecord,
        descriptor: &VerifiedDescriptor<'_>,
    ) -> Result<Epoch>
    where
        T: LibraryTree,
    {
        self.change_installation(binding, cancel, ChangeMode::Publish, record, descriptor)
    }

    /// Repeat a pending publication with the original record and its verified descriptor.
    pub fn try_recover_installation(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        record: &InstallRecord,
        descriptor: &VerifiedDescriptor<'_>,
    ) -> Result<Epoch>
    where
        T: LibraryTree,
    {
        self.change_installation(binding, cancel, ChangeMode::Recover, record, descriptor)
    }

    fn change_installation(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        mode: ChangeMode,
        record: &InstallRecord,
        descriptor: &VerifiedDescriptor<'_>,
    ) -> Result<Epoch>
    where
        T: LibraryTree,
    {
        self.change(
            binding,
            cancel,
            mode,
            Some((record, descriptor)),
            |publication, control| {
                let control = control.ok_or(Error::BindingMismatch)?;
                publication
                    .store
                    .write(control, &EntryName::new("install.json")?, record)?;
                Ok(Recovery::Published)
            },
        )
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn try_read_bootstrap(
        &self,
        operation: &Identifier,
    ) -> Result<Option<BootstrapIntent>> {
        self.lock.check_identity()?;
        self.library.with_lock(false, |_| {
            let snapshot = self.library.snapshot()?;
            let Some(directory) = self.library.open_bootstrap()? else {
                return Ok(None);
            };
            self.read_bootstrap(&directory, operation, &snapshot.library.library_id)
        })
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn try_write_bootstrap(&self, intent: &BootstrapIntent) -> Result<()>
    where
        T: LibraryTree,
    {
        self.write_bootstrap(intent, |_, _| Ok(()))
    }

    /// Check both sources of ownership while the game and library locks are held.
    fn ensure_sole_owner(
        &self,
        library_id: &Identifier,
        instance: &Identifier,
        claim: OwnershipClaim<'_>,
    ) -> Result<()>
    where
        T: LibraryTree,
    {
        let store = self.store();
        let tree = store.tree();
        let mut retained = None;
        if let Some(dir) = self.library.open_bootstrap()? {
            for name in tree.read_dir(&dir)? {
                let name = name?;
                let Some(stem) = name
                    .as_os_str()
                    .to_str()
                    .and_then(|name| name.strip_suffix(".json"))
                else {
                    continue;
                };
                if Identifier::new(stem).is_err() {
                    continue;
                }
                let Some(intent) = store.read::<BootstrapIntent>(&dir, &name)? else {
                    continue;
                };
                if &intent.library_id != library_id || intent.attempt.operation.as_str() != stem {
                    return Err(Error::BindingMismatch);
                }
                if intent.install.release.game == self.game
                    && &intent.install.release.instance == instance
                    && retained.replace(intent).is_some()
                {
                    return Err(Error::GameAlreadyOwned);
                }
            }
        }
        if let Some(intent) = &retained {
            let matches_claim = match claim {
                OwnershipClaim::Bootstrap(Some(candidate)) => {
                    intent.attempt.operation == candidate.attempt.operation
                }
                OwnershipClaim::Bootstrap(None) => false,
                OwnershipClaim::Installation { identity, .. } => match intent.progress {
                    BootstrapPhase::Moved { identity: moved } => {
                        identity == Some(ObjectId::from(moved))
                            && self.target_identity(&intent.target)? == identity
                    }
                    _ => false,
                },
            };
            if !matches_claim {
                return Err(Error::GameAlreadyOwned);
            }
        }
        let root = tree.root();
        let marker = EntryName::new("install.json")?;
        let mut installed_generation = None;
        for name in tree.read_dir(root)? {
            let name = name?;
            match tree.entry_metadata(root, &name) {
                Ok(entry) if entry.kind == EntryKind::Directory => {}
                Ok(_) => continue,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            }
            let game = match tree.open_dir(root, &name) {
                Ok(game) => game,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let control = match tree.open_game_control(&game) {
                Ok(control) => control,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let Some(record) = store.read::<InstallRecord>(&control, &marker)? else {
                continue;
            };
            if record.binding.release.game != self.game
                || &record.binding.release.instance != instance
            {
                continue;
            }
            let (matches_claim, intent) = match claim {
                OwnershipClaim::Bootstrap(Some(intent)) => (
                    record.binding == intent.install
                        && record.bootstrap.as_ref() == Some(&intent.attempt)
                        && record.status == InstallStatus::Installing,
                    Some(intent),
                ),
                OwnershipClaim::Bootstrap(None) => return Err(Error::GameAlreadyOwned),
                OwnershipClaim::Installation { identity, .. } => {
                    if Some(tree.dir_id(&game)?) != identity {
                        return Err(Error::GameAlreadyOwned);
                    }
                    (true, None)
                }
            };
            if installed_generation.is_some() {
                return Err(Error::GameAlreadyOwned);
            }
            let conflict = if let OwnershipClaim::Bootstrap(Some(intent)) = claim
                && !matches!(intent.progress, BootstrapPhase::Reserved)
                && matches_target(&name, &intent.target)
                && record.bootstrap.as_ref() == Some(&intent.attempt)
            {
                Error::BindingMismatch
            } else {
                Error::GameAlreadyOwned
            };
            if !matches_claim {
                return Err(conflict);
            }
            if let Some(intent) = intent {
                let identity = match intent.progress {
                    BootstrapPhase::Prepared { identity } | BootstrapPhase::Moved { identity } => {
                        ObjectId::from(identity)
                    }
                    BootstrapPhase::Reserved => return Err(Error::GameAlreadyOwned),
                };
                if !matches_target(&name, &intent.target) || tree.dir_id(&game)? != identity {
                    return Err(conflict);
                }
            }
            installed_generation = Some(record.binding.generation);
        }
        if let OwnershipClaim::Installation {
            published_generation,
            ..
        } = claim
        {
            if published_generation
                .is_some_and(|generation| installed_generation.as_ref() != Some(generation))
            {
                return Err(Error::BindingMismatch);
            }
            if retained.is_some() && installed_generation.is_none() {
                return Err(Error::GameAlreadyOwned);
            }
        }
        Ok(())
    }

    fn open_target(&self, target: &RelativePath) -> Result<Option<T::Dir>> {
        let tree = self.store().tree();
        match tree.open_dir(tree.root(), &game_target_name(target)?) {
            Ok(game) => Ok(Some(game)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn target_identity(&self, target: &RelativePath) -> Result<Option<ObjectId>> {
        self.open_target(target)?
            .map(|game| self.store().tree().dir_id(&game).map_err(Error::from))
            .transpose()
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn reserve_bootstrap(
        &self,
        intent: &BootstrapIntent,
        admission: Option<(&VerifiedDescriptor<'_>, Option<&DescriptorWatermark>)>,
        cancel: &CancellationToken,
    ) -> Result<()>
    where
        T: LibraryTree,
    {
        self.write_bootstrap(intent, |directory, lock| {
            checkpoint(cancel)?;
            let tree = self.store().tree();
            require_vacant(tree, tree.root(), &EntryName::new(intent.target.as_str())?)?;
            if let Some(directory) = directory {
                require_vacant(tree, directory, &intent.source.entry_name()?)?;
            }
            if let Some((descriptor, known)) = admission {
                self.library
                    .accept_descriptor_locked(descriptor, known, cancel, lock)?;
            }
            Ok(())
        })
    }

    #[cfg(any(target_os = "linux", test))]
    fn write_bootstrap(
        &self,
        intent: &BootstrapIntent,
        before_write: impl FnOnce(Option<&T::Dir>, &L::Guard) -> Result<()>,
    ) -> Result<()>
    where
        T: LibraryTree,
    {
        self.lock.check_identity()?;
        self.library.with_lock(true, |lock| {
            let snapshot = self.library.snapshot()?;
            if self.game != intent.install.release.game
                || snapshot.library.library_id != intent.library_id
            {
                return Err(Error::BindingMismatch);
            }
            let marker = self.library.marker()?;
            let directory = self.library.open_bootstrap()?;
            self.ensure_sole_owner(
                &intent.library_id,
                &intent.install.release.instance,
                OwnershipClaim::Bootstrap(Some(intent)),
            )?;
            let previous = match &directory {
                Some(dir) => {
                    self.read_bootstrap(dir, &intent.attempt.operation, &intent.library_id)?
                }
                None => None,
            };
            let unchanged = previous.as_ref() == Some(intent);
            match (previous, &intent.progress) {
                (None, BootstrapPhase::Reserved) => {}
                (Some(previous), _) if previous == *intent => {}
                (Some(previous), BootstrapPhase::Prepared { .. })
                    if matches!(previous.progress, BootstrapPhase::Reserved)
                        && previous.attempt == intent.attempt
                        && previous.source == intent.source
                        && previous.target == intent.target
                        && previous.install == intent.install => {}
                (Some(previous), BootstrapPhase::Reserved)
                    if matches!(previous.progress, BootstrapPhase::Reserved)
                        && previous.attempt.attempt != intent.attempt.attempt
                        && previous.source != intent.source
                        && previous.target == intent.target
                        && previous.install == intent.install => {}
                _ => return Err(Error::BindingMismatch),
            }
            if marker.is_some() {
                return Err(Error::ChangeDeferred);
            }
            self.lock.check_identity()?;
            before_write(directory.as_ref(), lock)?;
            self.lock.check_identity()?;
            lock.check_identity()?;
            let directory = self
                .store()
                .ensure_dirs(self.library.control, &[EntryName::new("bootstrap")?])?;
            let name = bootstrap_name(&intent.attempt.operation)?;
            if unchanged {
                let confirmed: BootstrapIntent = self.store().confirm(&directory, &name)?;
                if &confirmed != intent {
                    return Err(Error::BindingMismatch);
                }
                Ok(())
            } else {
                self.store().write(&directory, &name, intent)
            }
        })
    }

    #[cfg(any(target_os = "linux", test))]
    fn read_bootstrap(
        &self,
        directory: &T::Dir,
        operation: &Identifier,
        library_id: &Identifier,
    ) -> Result<Option<BootstrapIntent>> {
        let intent: Option<BootstrapIntent> = self
            .library
            .store
            .read(directory, &bootstrap_name(operation)?)?;
        if intent.as_ref().is_some_and(|intent| {
            &intent.attempt.operation != operation
                || &intent.library_id != library_id
                || intent.install.release.game != self.game
        }) {
            return Err(Error::BindingMismatch);
        }
        Ok(intent)
    }

    fn change(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        mode: ChangeMode,
        installation_input: Option<(&InstallRecord, &VerifiedDescriptor<'_>)>,
        publish: impl FnOnce(&Publication<'_, T>, Option<&T::Dir>) -> Result<Recovery>,
    ) -> Result<Epoch>
    where
        T: LibraryTree,
    {
        if binding.game != self.game {
            return Err(Error::BindingMismatch);
        }
        binding.publication.validate()?;
        let installation_digest = match (&binding.publication, installation_input) {
            (PublicationStep::Bootstrap { .. }, None) => None,
            (
                PublicationStep::Installation {
                    generation, status, ..
                },
                Some((record, _)),
            ) if record.binding.release.instance == binding.instance
                && record.binding.release.game == binding.game
                && &record.binding.generation == generation
                && record.status == *status =>
            {
                record.validate()?;
                Some(Digest::sha256(&encode(record)?))
            }
            _ => return Err(Error::BindingMismatch),
        };
        checkpoint(cancel)?;
        self.lock.check_identity()?;
        let library = self.library;
        library.with_lock(true, |lock| {
            checkpoint(cancel)?;
            let marker = library.marker()?;
            if marker
                .as_ref()
                .is_some_and(|marker| &marker.binding != binding)
            {
                return Err(Error::ChangeDeferred);
            }
            let snapshot = library.snapshot()?;
            let epoch = snapshot.epoch;
            let name = EntryName::new(CHANGE)?;
            let (marker, recover) = match (marker, mode) {
                (Some(_), ChangeMode::Publish) => return Err(Error::ChangeInterrupted),
                (None, ChangeMode::Recover) => return Err(Error::NoPendingChange),
                (Some(marker), ChangeMode::Recover) => {
                    if marker.installation_digest != installation_digest {
                        return Err(Error::BindingMismatch);
                    }
                    (marker, true)
                }
                (None, ChangeMode::Publish) => (
                    ChangeRecord {
                        binding: binding.clone(),
                        before: epoch,
                        installation_digest,
                    },
                    false,
                ),
            };
            let next = next_epoch(marker.before)?;
            if epoch != marker.before && epoch != next {
                return Err(Error::BindingMismatch);
            }
            let publication = Publication {
                store: &library.store,
                control: library.control,
                library_id: &snapshot.library.library_id,
                binding,
            };
            let (bootstrap_prepared, installation) = match &binding.publication {
                PublicationStep::Bootstrap { .. } => {
                    let (dir, intent) = publication.open_bootstrap()?;
                    self.ensure_sole_owner(
                        &snapshot.library.library_id,
                        &binding.instance,
                        OwnershipClaim::Bootstrap(Some(&intent)),
                    )?;
                    let prepared = match intent.progress {
                        BootstrapPhase::Prepared { .. } => true,
                        BootstrapPhase::Moved { .. } if recover => false,
                        _ => return Err(Error::BindingMismatch),
                    };
                    publication.confirm_bootstrap(&dir, &intent)?;
                    (prepared, None)
                }
                PublicationStep::Installation { target, .. } => {
                    let tree = self.store().tree();
                    let game = self.open_target(target)?;
                    let identity = game.as_ref().map(|game| tree.dir_id(game)).transpose()?;
                    self.ensure_sole_owner(
                        &snapshot.library.library_id,
                        &binding.instance,
                        OwnershipClaim::Installation {
                            identity,
                            published_generation: None,
                        },
                    )?;
                    let game = game.ok_or_else(|| PlatformError::new(ErrorKind::NotFound))?;
                    let control = tree.open_game_control(&game)?;
                    let (record, verified) = installation_input.ok_or(Error::BindingMismatch)?;
                    let previous = self
                        .store()
                        .read::<InstallRecord>(&control, &EntryName::new("install.json")?)?;
                    if let Some(previous) = &previous {
                        if previous.binding.release.instance != binding.instance
                            || previous.binding.release.game != binding.game
                        {
                            return Err(Error::GameAlreadyOwned);
                        }
                        if previous.binding.generation == record.binding.generation
                            && previous.binding != record.binding
                        {
                            return Err(Error::BindingMismatch);
                        }
                    }
                    if record.bootstrap != previous.and_then(|previous| previous.bootstrap) {
                        return Err(Error::BindingMismatch);
                    }
                    descriptor::read_snapshot(self.store(), &control, &record.binding)?;
                    verified.check_binding(&record.binding)?;
                    (false, Some((game, control)))
                }
            };
            checkpoint(cancel)?;
            self.lock.check_identity()?;
            lock.check_identity()?;
            if recover {
                if library
                    .store
                    .confirm::<ChangeRecord>(library.control, &name)?
                    != marker
                {
                    return Err(Error::BindingMismatch);
                }
            } else {
                library.store.write(library.control, &name, &marker)?;
            }
            checkpoint(cancel)?;
            let result = publish(
                &publication,
                installation.as_ref().map(|(_, control)| control),
            )?;
            checkpoint(cancel)?;
            self.lock.check_identity()?;
            lock.check_identity()?;
            let confirmed = match result {
                Recovery::Published => {
                    match &binding.publication {
                        PublicationStep::Bootstrap { .. } => {
                            if !matches!(
                                publication.bootstrap()?.progress,
                                BootstrapPhase::Moved { .. }
                            ) {
                                return Err(Error::BindingMismatch);
                            }
                        }
                        PublicationStep::Installation { generation, .. } => {
                            let (game, _) = installation.ok_or(Error::BindingMismatch)?;
                            self.ensure_sole_owner(
                                &snapshot.library.library_id,
                                &binding.instance,
                                OwnershipClaim::Installation {
                                    identity: Some(self.store().tree().dir_id(&game)?),
                                    published_generation: Some(generation),
                                },
                            )?;
                        }
                    }
                    let epoch_name = EntryName::new(EPOCH)?;
                    if epoch == next {
                        if library
                            .store
                            .confirm::<Epoch>(library.control, &epoch_name)?
                            != next
                        {
                            return Err(Error::BindingMismatch);
                        }
                    } else {
                        library.store.write(library.control, &epoch_name, &next)?;
                    }
                    next
                }
                Recovery::BootstrapTargetConflict
                    if bootstrap_prepared
                        && epoch == marker.before
                        && matches!(
                            publication.bootstrap()?.progress,
                            BootstrapPhase::Prepared { .. }
                        ) =>
                {
                    epoch
                }
                Recovery::BootstrapTargetConflict => return Err(Error::BindingMismatch),
            };
            checkpoint(cancel)?;
            self.lock.check_identity()?;
            lock.check_identity()?;
            if library.marker()?.as_ref() != Some(&marker) {
                return Err(Error::BindingMismatch);
            }
            let tree = library.store.tree();
            tree.remove_file(library.control, &name)?;
            tree.sync_dir(library.control)?;
            Ok(confirmed)
        })
    }
}

/// A short publication step running under both locks.
pub(crate) struct Publication<'a, T: Tree> {
    store: &'a Store<'a, T>,
    control: &'a T::Dir,
    library_id: &'a Identifier,
    binding: &'a ChangeBinding,
}

impl<T: Tree> Publication<'_, T> {
    fn confirm_bootstrap(&self, dir: &T::Dir, intent: &BootstrapIntent) -> Result<()> {
        let confirmed: BootstrapIntent = self
            .store
            .confirm(dir, &bootstrap_name(&intent.attempt.operation)?)?;
        if &confirmed != intent {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }

    /// Read the bootstrap intent for this publication and check its binding.
    pub(crate) fn bootstrap(&self) -> Result<BootstrapIntent> {
        self.open_bootstrap().map(|(_, intent)| intent)
    }

    fn open_bootstrap(&self) -> Result<(T::Dir, BootstrapIntent)> {
        let PublicationStep::Bootstrap { attempt } = &self.binding.publication else {
            return Err(Error::BindingMismatch);
        };
        let dir = self
            .store
            .tree()
            .open_dir(self.control, &EntryName::new("bootstrap")?)?;
        let intent: BootstrapIntent = self
            .store
            .read(&dir, &bootstrap_name(&attempt.operation)?)?
            .ok_or(Error::BindingMismatch)?;
        if &intent.attempt != attempt
            || &intent.library_id != self.library_id
            || intent.install.release.game != self.binding.game
            || intent.install.release.instance != self.binding.instance
        {
            return Err(Error::BindingMismatch);
        }
        Ok((dir, intent))
    }

    /// Confirm the moved bootstrap phase after the caller has confirmed
    /// the destination identity and both parents.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn confirm_bootstrap_moved(&self, intent: &BootstrapIntent) -> Result<()> {
        use super::BootstrapPhase::{Moved, Prepared};

        let mut previous = self.bootstrap()?;
        // Matching identity and all other fields are required for an update.
        match (&previous.progress, &intent.progress) {
            (
                Prepared { identity: before } | Moved { identity: before },
                Moved { identity: after },
            ) if before == after => {}
            _ => return Err(Error::BindingMismatch),
        }
        previous.progress = intent.progress.clone();
        if &previous != intent {
            return Err(Error::BindingMismatch);
        }
        let dir = self
            .store
            .tree()
            .open_dir(self.control, &EntryName::new("bootstrap")?)?;
        self.store
            .write(&dir, &bootstrap_name(&intent.attempt.operation)?, intent)
    }
}

impl<T: Tree, L: LibraryLocks> Library<'_, T, L> {
    fn open_bootstrap(&self) -> Result<Option<T::Dir>> {
        let tree = self.store.tree();
        match tree.open_dir(self.control, &EntryName::new("bootstrap")?) {
            Ok(dir) => Ok(Some(dir)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

fn bootstrap_name(operation: &Identifier) -> Result<EntryName> {
    Ok(EntryName::new(format!("{}.json", operation.as_str()))?)
}

fn matches_target(name: &EntryName, target: &RelativePath) -> bool {
    name.as_os_str()
        .to_str()
        .is_some_and(|name| collision_key(name) == collision_key(target.as_str()))
}

#[cfg(any(target_os = "linux", test))]
fn require_vacant<T: Tree>(tree: &T, parent: &T::Dir, name: &EntryName) -> Result<()> {
    match tree.entry_metadata(parent, name) {
        Ok(_) => Err(PlatformError::new(ErrorKind::AlreadyExists).into()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn next_epoch(epoch: Epoch) -> Result<Epoch> {
    let count = epoch.0.0.checked_add(1).ok_or(Error::EpochOverflow)?;
    Ok(Epoch(Counter(count)))
}
