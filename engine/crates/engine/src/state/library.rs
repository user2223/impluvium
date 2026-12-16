// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Library locking and publication. These calls run on the blocking pool.

use impluvium_platform::{
    error::{Error as PlatformError, ErrorKind},
    tree::{EntryName, Tree},
};
use tokio_util::sync::CancellationToken;

use super::{
    BootstrapIntent, BootstrapPhase, ChangeBinding, ChangeRecord, Counter, Epoch, Identifier,
    LibraryRecord, PublicationStep, Store,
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

#[cfg(target_os = "linux")]
mod linux {
    use impluvium_platform::{
        error::Error,
        linux::{LockGuard, LockMode, RealTree},
        tree::EntryName,
    };

    use super::{HeldLock, LibraryLocks};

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

impl<T: Tree, L: LibraryLocks> GameWriter<'_, '_, T, L> {
    /// Confirm the marker, run a short publication step, advance epoch and
    /// remove the marker. The callback confirms all publication barriers.
    /// An error or cancellation leaves a confirmed marker for recovery.
    pub fn try_publish(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        publish: impl FnOnce(&Publication<'_, T>) -> Result<()>,
    ) -> Result<Epoch> {
        self.change(binding, cancel, ChangeMode::Publish, |publication| {
            publish(publication)?;
            Ok(Recovery::Published)
        })
    }

    /// Recover only the exact pending binding. BootstrapTargetConflict requires
    /// proof that this bootstrap attempt published nothing. It leaves epoch
    /// unchanged and clears the marker to allow other games to proceed.
    pub fn try_recover(
        &self,
        binding: &ChangeBinding,
        cancel: &CancellationToken,
        recover: impl FnOnce(&Publication<'_, T>) -> Result<Recovery>,
    ) -> Result<Epoch> {
        self.change(binding, cancel, ChangeMode::Recover, recover)
    }

    pub fn try_read_bootstrap(&self, operation: &Identifier) -> Result<Option<BootstrapIntent>> {
        self.lock.check_identity()?;
        self.library.with_lock(false, |_| {
            let snapshot = self.library.snapshot()?;
            let Some(directory) = self.library.open_bootstrap()? else {
                return Ok(None);
            };
            self.read_bootstrap(&directory, operation, &snapshot.library.library_id)
        })
    }

    pub fn try_write_bootstrap(&self, intent: &BootstrapIntent) -> Result<()> {
        self.lock.check_identity()?;
        self.library.with_lock(true, |_| {
            let snapshot = self.library.snapshot()?;
            if self.game != intent.install.release.game
                || snapshot.library.library_id != intent.library_id
            {
                return Err(Error::BindingMismatch);
            }
            if self.library.marker()?.is_some() {
                return Err(Error::ChangeDeferred);
            }
            let directory = self
                .library
                .store
                .ensure_dirs(self.library.control, &[EntryName::new("bootstrap")?])?;
            let previous =
                self.read_bootstrap(&directory, &intent.attempt.operation, &intent.library_id)?;
            match (previous, &intent.progress) {
                (None, BootstrapPhase::Reserved) => (),
                (Some(previous), _) if previous == *intent => (),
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
            self.lock.check_identity()?;
            self.library.store.write(
                &directory,
                &bootstrap_name(&intent.attempt.operation)?,
                intent,
            )
        })
    }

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
        publish: impl FnOnce(&Publication<'_, T>) -> Result<Recovery>,
    ) -> Result<Epoch> {
        if binding.game != self.game {
            return Err(Error::BindingMismatch);
        }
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
                (Some(marker), ChangeMode::Recover) => (marker, true),
                (None, ChangeMode::Publish) => (
                    ChangeRecord {
                        binding: binding.clone(),
                        before: epoch,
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
            let is_bootstrap = matches!(&binding.publication, PublicationStep::Bootstrap { .. });
            let bootstrap_prepared = if is_bootstrap {
                match publication.bootstrap()?.progress {
                    BootstrapPhase::Prepared { .. } => true,
                    BootstrapPhase::Moved { .. } if recover => false,
                    _ => return Err(Error::BindingMismatch),
                }
            } else {
                false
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
            let result = publish(&publication)?;
            checkpoint(cancel)?;
            self.lock.check_identity()?;
            lock.check_identity()?;
            let confirmed = match result {
                Recovery::Published => {
                    if is_bootstrap
                        && !matches!(
                            publication.bootstrap()?.progress,
                            BootstrapPhase::Moved { .. }
                        )
                    {
                        return Err(Error::BindingMismatch);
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
pub struct Publication<'a, T: Tree> {
    store: &'a Store<'a, T>,
    control: &'a T::Dir,
    library_id: &'a Identifier,
    binding: &'a ChangeBinding,
}

impl<T: Tree> Publication<'_, T> {
    /// Read the bootstrap intent for this publication and check its binding.
    pub fn bootstrap(&self) -> Result<BootstrapIntent> {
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
        Ok(intent)
    }

    /// Confirm the moved bootstrap phase after the caller has confirmed
    /// the destination identity and both parents.
    pub fn confirm_bootstrap_moved(&self, intent: &BootstrapIntent) -> Result<()> {
        use super::BootstrapPhase::{Moved, Prepared};

        let mut previous = self.bootstrap()?;
        // Matching identity and all other fields are required for an update.
        match (&previous.progress, &intent.progress) {
            (
                Prepared { identity: before } | Moved { identity: before },
                Moved { identity: after },
            ) if before == after => (),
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

fn next_epoch(epoch: Epoch) -> Result<Epoch> {
    let count = epoch.0.0.checked_add(1).ok_or(Error::EpochOverflow)?;
    Ok(Epoch(Counter(count)))
}
