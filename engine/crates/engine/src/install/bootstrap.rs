// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::collections::HashSet;

#[cfg(target_os = "linux")]
use impluvium_platform::linux::{Directory, RealTree};
use impluvium_platform::{
    error::{Error as PlatformError, ErrorKind},
    tree::{EntryKind, EntryName, Metadata, ObjectId, Tree, sync_move_parents},
};

use crate::{
    Error, Result,
    operation::{CancellationToken, checkpoint},
    plan::{InstallPlan, TargetPlatform},
    state::{
        BootstrapAttempt, BootstrapIntent, BootstrapPhase, ChangeBinding, Digest, Epoch,
        Identifier, InstallRecord, InstallStatus, PublicationStep, RelativePath, RootProbe, Store,
        descriptor::{self, DescriptorWatermark},
        game_target_name,
        library::{GameWriter, LibraryLocks, LibraryTree, Publication, Recovery},
    },
};

pub struct BootstrapRequest<'a> {
    pub operation: Identifier,
    pub target: RelativePath,
    pub plan: &'a InstallPlan<'a>,
    pub known_descriptor: Option<&'a DescriptorWatermark>,
}

impl BootstrapRequest<'_> {
    /// Check a new installation before acquiring its game lock. Use bootstrap
    /// directly to recover an operation whose target may already exist.
    pub fn preflight_new<T: Tree>(&self, tree: &T, probe: &RootProbe) -> Result<()> {
        self.plan.descriptor().check_known(self.known_descriptor)?;
        let target = self.target_name()?;
        self.plan.check_root(probe)?;
        match tree.entry_metadata(tree.root(), &target) {
            Ok(_) => return Err(target_conflict()),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        check_space(tree, self.plan, 0)
    }

    fn target_name(&self) -> Result<EntryName> {
        let target = game_target_name(&self.target)?;
        if self.plan.platform() != TargetPlatform::Unix {
            return Err(PlatformError::new(ErrorKind::NotAvailable).into());
        }
        Ok(target)
    }
}

pub struct Bootstrapped<D> {
    pub directory: D,
    pub installation: InstallRecord,
    pub epoch: Epoch,
}

/// Run on the blocking pool with the game writer held. Keep that writer
/// held when using the returned directory for subsequent installation work.
/// Unproven staging directories are appended to `leftovers` even if recovery
/// encounters a blocking state.
#[cfg(target_os = "linux")]
pub fn bootstrap<L: LibraryLocks>(
    writer: &GameWriter<'_, '_, RealTree, L>,
    request: &BootstrapRequest<'_>,
    cancel: &CancellationToken,
    leftovers: &mut Vec<EntryName>,
) -> Result<Bootstrapped<Directory>> {
    let tree = writer.store().tree();
    Bootstrap {
        store: writer.store(),
        request,
        open_control: |game: &Directory, create| tree.open_bootstrap_game_control_dir(game, create),
        confirmed_names: true,
    }
    .run(writer, cancel, leftovers)
}

struct Bootstrap<'a, T: Tree, F> {
    store: &'a Store<'a, T>,
    request: &'a BootstrapRequest<'a>,
    open_control: F,
    confirmed_names: bool,
}

impl<T, F> Bootstrap<'_, T, F>
where
    T: LibraryTree,
    F: Fn(&T::Dir, bool) -> std::result::Result<T::Dir, PlatformError>,
{
    fn run<L: LibraryLocks>(
        &self,
        writer: &GameWriter<'_, '_, T, L>,
        cancel: &CancellationToken,
        leftovers: &mut Vec<EntryName>,
    ) -> Result<Bootstrapped<T::Dir>> {
        checkpoint(cancel)?;
        let plan = self.request.plan;
        if writer.game() != &plan.binding().release.game {
            return Err(Error::BindingMismatch);
        }
        let target = self.request.target_name()?;
        let status =
            writer.bootstrap_status(&self.request.operation, &plan.binding().release.instance)?;
        let library = status.snapshot.library;
        if let Some(stage) = writer.bootstrap_dir()? {
            self.report_leftovers(&stage, &library.library_id, leftovers)?;
        }
        let previous = status.intent?;
        let marker = status.marker?;
        if previous.as_ref().is_some_and(|intent| {
            intent.target != self.request.target || &intent.install != plan.binding()
        }) {
            return Err(Error::BindingMismatch);
        }
        if marker.as_ref().is_some_and(|marker| {
            previous
                .as_ref()
                .is_none_or(|intent| marker.binding != change_binding(intent))
        }) {
            return Err(Error::ChangeDeferred);
        }
        let mut intent = match previous {
            Some(intent) => {
                plan.check_root(&library.root_probe)?;
                intent
            }
            None => {
                self.request
                    .preflight_new(self.store.tree(), &library.root_probe)?;
                self.reserve(writer, library.library_id, None, cancel)?
            }
        };
        let stage = writer.bootstrap_dir()?.ok_or(Error::BindingMismatch)?;
        if matches!(intent.progress, BootstrapPhase::Reserved) {
            if marker.is_some() {
                return Err(Error::BindingMismatch);
            }
            intent = self.prepare(writer, &stage, &target, intent, cancel, leftovers)?;
        }
        let (epoch, id) =
            self.publish(writer, &stage, &target, &intent, marker.is_some(), cancel)?;
        let directory = self.open_owned(self.store.tree().root(), &target, id, &intent)?;
        Ok(Bootstrapped {
            directory,
            installation: install_record(&intent),
            epoch,
        })
    }

    fn reserve<L: LibraryLocks>(
        &self,
        writer: &GameWriter<'_, '_, T, L>,
        library_id: Identifier,
        previous: Option<&BootstrapAttempt>,
        cancel: &CancellationToken,
    ) -> Result<BootstrapIntent> {
        let operation = &self.request.operation;
        let operation_id = operation.as_str();
        let predecessor = previous.map_or("", |previous| previous.attempt.as_str());
        let plan = self.request.plan;
        let stage = writer.bootstrap_dir()?;
        let mut sequence = 0u64;
        loop {
            checkpoint(cancel)?;
            let attempt =
                Digest::sha256(format!("{operation_id}:{predecessor}:{sequence}").as_bytes());
            let intent = BootstrapIntent {
                library_id: library_id.clone(),
                attempt: BootstrapAttempt {
                    operation: operation.clone(),
                    attempt: Identifier::new(attempt.to_string())?,
                },
                source: Identifier::new(format!("stage-{attempt}"))?,
                target: self.request.target.clone(),
                install: plan.binding().clone(),
                progress: BootstrapPhase::Reserved,
            };
            if let Some(stage) = &stage
                && self
                    .metadata(stage, &EntryName::new(intent.source.as_str())?)?
                    .is_some()
            {
                sequence = sequence.checked_add(1).ok_or(Error::SizeLimit)?;
                continue;
            }
            let admission = previous
                .is_none()
                .then_some((plan.descriptor(), self.request.known_descriptor));
            writer.reserve_bootstrap(&intent, admission, cancel)?;
            return Ok(intent);
        }
    }

    fn prepare<L: LibraryLocks>(
        &self,
        writer: &GameWriter<'_, '_, T, L>,
        stage: &T::Dir,
        target: &EntryName,
        mut intent: BootstrapIntent,
        cancel: &CancellationToken,
        leftovers: &mut Vec<EntryName>,
    ) -> Result<BootstrapIntent> {
        let tree = self.store.tree();
        let plan = self.request.plan;
        let descriptor = plan.descriptor();
        let cached_metadata =
            descriptor.bytes().len() as u64 + self.store.record_size(descriptor.watermark())?;
        let mut source = EntryName::new(intent.source.as_str())?;
        let source_entry = self.metadata(stage, &source)?;
        if self.metadata(tree.root(), target)?.is_some() {
            if source_entry.is_some_and(|entry| entry.kind == EntryKind::Directory) {
                report(leftovers, source);
            }
            return Err(if source_entry.is_some() {
                Error::BindingMismatch
            } else {
                target_conflict()
            });
        }
        let existing = match source_entry {
            Some(entry) if entry.kind == EntryKind::Directory => {
                let game = tree.open_dir(stage, &source)?;
                if tree.dir_id(&game)? != entry.id {
                    return Err(identity_changed());
                }
                match self.read_marker(&game) {
                    Ok(Some(record)) if record == install_record(&intent) => Some(game),
                    Ok(Some(_)) => {
                        report(leftovers, source);
                        return Err(Error::BindingMismatch);
                    }
                    Ok(None) | Err(Error::InvalidMetadata(_)) => {
                        report(leftovers, source.clone());
                        // The next reservation still needs its own intent write.
                        check_space(tree, plan, cached_metadata)?;
                        intent = self.reserve(
                            writer,
                            intent.library_id.clone(),
                            Some(&intent.attempt),
                            cancel,
                        )?;
                        source = EntryName::new(intent.source.as_str())?;
                        None
                    }
                    Err(error) => {
                        report(leftovers, source);
                        return Err(error);
                    }
                }
            }
            Some(_) => return Err(Error::BindingMismatch),
            None => None,
        };
        checkpoint(cancel)?;
        let reserved_metadata = cached_metadata + self.store.record_size(&intent)?;
        let record = install_record(&intent);
        let (game, control) = if let Some(game) = existing {
            let control = (self.open_control)(&game, false)?;
            self.check_documents(&control, &intent)?;
            let staged_metadata = plan.manifest().bytes().len() as u64
                + descriptor.bytes().len() as u64
                + self.store.record_size(&record)?;
            check_space(tree, plan, reserved_metadata + staged_metadata)?;
            (game, control)
        } else {
            check_space(tree, plan, reserved_metadata)?;
            // A visible reservation may have survived a failed parent flush.
            writer.try_write_bootstrap(&intent)?;
            tree.create_dir(stage, &source)?;
            let game = tree.open_dir(stage, &source)?;
            let control = (self.open_control)(&game, true)?;
            (game, control)
        };
        descriptor::write_manifest(self.store, &control, &intent.install, plan.manifest())?;
        descriptor::write_snapshot(self.store, &control, &intent.install, descriptor)?;
        let name = EntryName::new("install.json")?;
        match self.store.read::<InstallRecord>(&control, &name)? {
            None => self.store.write(&control, &name, &record)?,
            Some(found) if found == record => {
                if self.store.confirm::<InstallRecord>(&control, &name)? != record {
                    return Err(Error::BindingMismatch);
                }
            }
            Some(_) => return Err(Error::BindingMismatch),
        }
        tree.sync_dir(&control)?;
        tree.sync_dir(&game)?;
        tree.sync_dir(stage)?;
        let id = tree.dir_id(&game)?;
        if self.metadata(stage, &source)?.map(|entry| entry.id) != Some(id) {
            return Err(identity_changed());
        }
        checkpoint(cancel)?;
        intent.progress = BootstrapPhase::Prepared {
            identity: id.into(),
        };
        writer.try_write_bootstrap(&intent)?;
        Ok(intent)
    }

    fn publish<L: LibraryLocks>(
        &self,
        writer: &GameWriter<'_, '_, T, L>,
        stage: &T::Dir,
        target: &EntryName,
        intent: &BootstrapIntent,
        recovering: bool,
        cancel: &CancellationToken,
    ) -> Result<(Epoch, ObjectId)> {
        let tree = self.store.tree();
        let root = tree.root();
        let source = EntryName::new(intent.source.as_str())?;
        let (id, moved) = match intent.progress {
            BootstrapPhase::Prepared { identity } => (ObjectId::from(identity), false),
            BootstrapPhase::Moved { identity } => (ObjectId::from(identity), true),
            BootstrapPhase::Reserved => return Err(Error::BindingMismatch),
        };
        let at_source = self.metadata(stage, &source)?;
        let at_target = self.metadata(root, target)?;
        let binding = change_binding(intent);
        match (at_source, at_target) {
            (Some(source_entry), None) if !moved && source_entry.id == id => {
                self.check_owned_documents(stage, &source, id, intent)?;
                let (bound, metadata) = tree.bind_move_source(stage, &source)?;
                if metadata.kind != EntryKind::Directory || metadata.id != id {
                    return Err(identity_changed());
                }
                tree.sync_dir(stage)?;
                tree.sync_dir(root)?;
                let publish = |publication: &Publication<'_, T>| {
                    if publication.bootstrap()? != *intent {
                        return Err(Error::BindingMismatch);
                    }
                    tree.move_no_replace(&bound, root, target)?;
                    self.confirm_move(publication, stage, target, intent, id)
                };
                let epoch = if recovering {
                    writer.try_recover(&binding, cancel, |publication| {
                        publish(publication)?;
                        Ok(Recovery::Published)
                    })?
                } else {
                    writer.try_publish(&binding, cancel, publish)?
                };
                Ok((epoch, id))
            }
            (None, Some(target_entry)) if target_entry.id == id => {
                self.check_owned_documents(root, target, id, intent)?;
                let epoch = if recovering {
                    writer.try_recover(&binding, cancel, |publication| {
                        self.confirm_move(publication, stage, target, intent, id)?;
                        Ok(Recovery::Published)
                    })?
                } else if moved {
                    sync_move_parents(tree, stage, root)?;
                    self.open_owned(root, target, id, intent)?;
                    writer.confirm_bootstrap_closed(intent)?
                } else {
                    writer.try_publish(&binding, cancel, |publication| {
                        self.confirm_move(publication, stage, target, intent, id)
                    })?
                };
                Ok((epoch, id))
            }
            (Some(source_entry), Some(_)) if !moved && source_entry.id == id => {
                self.check_owned_documents(stage, &source, id, intent)?;
                if !self.confirmed_names || !self.is_foreign(root, target, id, intent)? {
                    return Err(Error::BindingMismatch);
                }
                if recovering {
                    writer.try_recover(&binding, cancel, |publication| {
                        if publication.bootstrap()? != *intent {
                            return Err(Error::BindingMismatch);
                        }
                        self.open_owned(stage, &source, id, intent)?;
                        if !self.is_foreign(root, target, id, intent)? {
                            return Err(Error::BindingMismatch);
                        }
                        Ok(Recovery::BootstrapTargetConflict)
                    })?;
                } else {
                    writer.confirm_bootstrap_closed(intent)?;
                }
                Err(target_conflict())
            }
            (Some(_), None) | (None, Some(_)) => Err(identity_changed()),
            _ => Err(Error::BindingMismatch),
        }
    }

    fn confirm_move(
        &self,
        publication: &Publication<'_, T>,
        stage: &T::Dir,
        target: &EntryName,
        intent: &BootstrapIntent,
        id: ObjectId,
    ) -> Result<()> {
        if publication.bootstrap()? != *intent {
            return Err(Error::BindingMismatch);
        }
        let tree = self.store.tree();
        sync_move_parents(tree, stage, tree.root())?;
        if self
            .metadata(stage, &EntryName::new(intent.source.as_str())?)?
            .is_some()
        {
            return Err(Error::BindingMismatch);
        }
        self.open_owned(tree.root(), target, id, intent)?;
        let mut moved = intent.clone();
        moved.progress = BootstrapPhase::Moved {
            identity: id.into(),
        };
        publication.confirm_bootstrap_moved(&moved)
    }

    fn open_owned(
        &self,
        parent: &T::Dir,
        name: &EntryName,
        id: ObjectId,
        intent: &BootstrapIntent,
    ) -> Result<T::Dir> {
        let tree = self.store.tree();
        let game = tree.open_dir(parent, name)?;
        if tree.dir_id(&game)? != id || self.read_marker(&game)? != Some(install_record(intent)) {
            return Err(identity_changed());
        }
        Ok(game)
    }

    fn is_foreign(
        &self,
        parent: &T::Dir,
        name: &EntryName,
        id: ObjectId,
        intent: &BootstrapIntent,
    ) -> Result<bool> {
        let Some(entry) = self.metadata(parent, name)? else {
            return Ok(false);
        };
        if entry.id == id {
            return Ok(false);
        }
        if entry.kind != EntryKind::Directory {
            return Ok(true);
        }
        let tree = self.store.tree();
        let game = tree.open_dir(parent, name)?;
        if tree.dir_id(&game)? != entry.id {
            return Err(identity_changed());
        }
        Ok(self.read_marker(&game)?.is_none_or(|record| {
            let same_operation = record
                .bootstrap
                .is_some_and(|attempt| attempt.operation == intent.attempt.operation);
            let same_generation = record.binding.release == intent.install.release
                && record.binding.generation == intent.install.generation;
            !same_operation && !same_generation
        }))
    }

    fn read_marker(&self, game: &T::Dir) -> Result<Option<InstallRecord>> {
        match (self.open_control)(game, false) {
            Ok(control) => self.store.read(&control, &EntryName::new("install.json")?),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn check_documents(&self, control: &T::Dir, intent: &BootstrapIntent) -> Result<()> {
        let plan = self.request.plan;
        if descriptor::read_manifest(self.store, control)? != plan.manifest().bytes()
            || descriptor::read_snapshot(self.store, control, &intent.install)?
                != plan.descriptor().bytes()
        {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }

    fn check_owned_documents(
        &self,
        parent: &T::Dir,
        name: &EntryName,
        id: ObjectId,
        intent: &BootstrapIntent,
    ) -> Result<()> {
        let game = self.open_owned(parent, name, id, intent)?;
        let control = (self.open_control)(&game, false)?;
        self.check_documents(&control, intent)
    }

    fn metadata(&self, parent: &T::Dir, name: &EntryName) -> Result<Option<Metadata>> {
        match self.store.tree().entry_metadata(parent, name) {
            Ok(entry) => Ok(Some(entry)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn report_leftovers(
        &self,
        stage: &T::Dir,
        library_id: &Identifier,
        leftovers: &mut Vec<EntryName>,
    ) -> Result<()> {
        let tree = self.store.tree();
        let names = tree
            .read_dir(stage)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut referenced = HashSet::new();
        for name in &names {
            let Some(operation) = name
                .as_os_str()
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
            else {
                continue;
            };
            // An unreadable intent cannot prove ownership of a directory.
            if let Ok(Some(intent)) = self.store.read::<BootstrapIntent>(stage, name)
                && intent.library_id == *library_id
                && intent.attempt.operation.as_str() == operation
            {
                let source = EntryName::new(intent.source.as_str())?;
                if matches!(self.source_is_proven(stage, &source, &intent), Ok(true)) {
                    referenced.insert(source);
                }
            }
        }
        for name in names {
            if !referenced.contains(&name)
                && self.metadata(stage, &name).is_ok_and(|entry| {
                    entry.is_some_and(|entry| entry.kind == EntryKind::Directory)
                })
            {
                report(leftovers, name);
            }
        }
        Ok(())
    }

    fn source_is_proven(
        &self,
        stage: &T::Dir,
        source: &EntryName,
        intent: &BootstrapIntent,
    ) -> Result<bool> {
        let tree = self.store.tree();
        let expected = match intent.progress {
            BootstrapPhase::Reserved => None,
            BootstrapPhase::Prepared { identity } => Some(ObjectId::from(identity)),
            BootstrapPhase::Moved { .. } => return Ok(false),
        };
        let game = tree.open_dir(stage, source)?;
        if let Some(id) = expected
            && tree.dir_id(&game)? != id
        {
            return Ok(false);
        }
        Ok(self.read_marker(&game)? == Some(install_record(intent)))
    }
}

fn report(leftovers: &mut Vec<EntryName>, name: EntryName) {
    if !leftovers.contains(&name) {
        leftovers.push(name);
    }
}

fn check_space<T: Tree>(tree: &T, plan: &InstallPlan<'_>, written_metadata: u64) -> Result<()> {
    if tree.free_space(tree.root())? < plan.required_bytes_after(0, written_metadata)? {
        return Err(PlatformError::new(ErrorKind::DiskFull).into());
    }
    Ok(())
}

fn change_binding(intent: &BootstrapIntent) -> ChangeBinding {
    ChangeBinding {
        instance: intent.install.release.instance.clone(),
        game: intent.install.release.game.clone(),
        publication: PublicationStep::Bootstrap {
            attempt: intent.attempt.clone(),
        },
    }
}

fn install_record(intent: &BootstrapIntent) -> InstallRecord {
    InstallRecord {
        binding: intent.install.clone(),
        status: InstallStatus::Installing,
        bootstrap: Some(intent.attempt.clone()),
    }
}

fn target_conflict() -> Error {
    PlatformError::new(ErrorKind::AlreadyExists).into()
}

fn identity_changed() -> Error {
    PlatformError::new(ErrorKind::IdentityChanged).into()
}

#[cfg(test)]
mod tests;
