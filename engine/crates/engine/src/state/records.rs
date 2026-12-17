// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use impluvium_platform::tree::{EntryName, Tree};
use impluvium_protocol::path::collision_key;
use serde::{Deserialize, Serialize};

use super::{Counter, Digest, Identifier, LocalRecord, ObjectIdentity, RelativePath, Store};
use crate::{Error, Result};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryRecord {
    pub library_id: Identifier,
    pub root_probe: RootProbe,
}

impl LocalRecord for LibraryRecord {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootProbe {
    pub case_sensitive: bool,
    pub timestamp_resolution_ns: Option<Counter>,
    pub symlinks: bool,
    pub platform: PlatformProbe,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "os", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlatformProbe {
    Linux {
        mount_id: Counter,
        filesystem_magic: u32,
    },
}

#[cfg(target_os = "linux")]
impl From<impluvium_platform::linux::RootProbe> for RootProbe {
    fn from(probe: impluvium_platform::linux::RootProbe) -> Self {
        Self {
            case_sensitive: probe.case_sensitive,
            timestamp_resolution_ns: probe.timestamp_resolution_ns.map(Counter),
            symlinks: probe.symlinks,
            platform: PlatformProbe::Linux {
                mount_id: Counter(probe.mount.id),
                filesystem_magic: probe.mount.filesystem_magic,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Epoch(pub Counter);

impl LocalRecord for Epoch {
    const MAX_BYTES: usize = 128;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseKey {
    pub instance: Identifier,
    pub game: Identifier,
    pub version: Identifier,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorSnapshot {
    pub revision: Counter,
    pub envelope_digest: Digest,
}

impl DescriptorSnapshot {
    pub(super) fn validate(&self) -> Result<()> {
        if self.revision.0 == 0 {
            return Err(Error::InvalidMetadata("zero descriptor revision"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallBinding {
    pub release: ReleaseKey,
    pub manifest_id: Digest,
    pub generation: Identifier,
    pub descriptor: DescriptorSnapshot,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapAttempt {
    pub operation: Identifier,
    pub attempt: Identifier,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum PublicationStep {
    Bootstrap {
        attempt: BootstrapAttempt,
    },
    Installation {
        generation: Identifier,
        /// Destination name directly under the library root.
        target: RelativePath,
        status: InstallStatus,
    },
}

impl PublicationStep {
    pub(super) fn validate(&self) -> Result<()> {
        if let Self::Installation { target, .. } = self {
            game_target_name(target)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeBinding {
    pub instance: Identifier,
    pub game: Identifier,
    pub publication: PublicationStep,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRecord {
    pub binding: ChangeBinding,
    pub before: Epoch,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_digest: Option<Digest>,
}

impl LocalRecord for ChangeRecord {
    fn validate(&self) -> Result<()> {
        self.binding.publication.validate()?;
        if self.installation_digest.is_some()
            != matches!(
                self.binding.publication,
                PublicationStep::Installation { .. }
            )
        {
            return Err(Error::InvalidMetadata(
                "invalid change record installation digest",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum BootstrapPhase {
    Reserved,
    Prepared { identity: ObjectIdentity },
    Moved { identity: ObjectIdentity },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapIntent {
    pub library_id: Identifier,
    pub attempt: BootstrapAttempt,
    /// Name within the library's protected bootstrap staging directory.
    pub source: Identifier,
    /// Destination name directly under the library root.
    pub target: RelativePath,
    pub install: InstallBinding,
    pub progress: BootstrapPhase,
}

impl LocalRecord for BootstrapIntent {
    fn validate(&self) -> Result<()> {
        game_target_name(&self.target)?;
        self.install.descriptor.validate()
    }
}

pub(crate) fn game_target_name(target: &RelativePath) -> Result<EntryName> {
    let target = target.as_str();
    if target.contains('/') || collision_key(target).starts_with(&collision_key(".impluvium")) {
        return Err(Error::InvalidMetadata("invalid game target"));
    }
    Ok(EntryName::new(target)?)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallStatus {
    Installing,
    Ready,
    SetupPending,
    SetupFailed,
    Applying,
    Removing,
    Broken,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRecord {
    pub binding: InstallBinding,
    pub status: InstallStatus,
    pub bootstrap: Option<BootstrapAttempt>,
}

impl LocalRecord for InstallRecord {
    fn validate(&self) -> Result<()> {
        self.binding.descriptor.validate()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestBinding {
    pub path: RelativePath,
    pub identity: ObjectIdentity,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum PreservePhase {
    SavePending { rest: RestBinding },
    Saved { rest: RestBinding },
    CreateArmed,
    Bound { identity: ObjectIdentity },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreserveIntent {
    pub target: RelativePath,
    pub generation: Identifier,
    pub attempt: Identifier,
    pub predecessor: Option<Identifier>,
    pub progress: PreservePhase,
}

impl LocalRecord for PreserveIntent {
    fn validate(&self) -> Result<()> {
        if self.predecessor.as_ref() == Some(&self.attempt) {
            return Err(Error::InvalidMetadata("intent is its own predecessor"));
        }
        if self
            .target
            .as_str()
            .split('/')
            .any(|name| name.eq_ignore_ascii_case(".impluvium"))
        {
            return Err(Error::InvalidMetadata("protected target path"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreserveHead {
    pub target: RelativePath,
    pub generation: Identifier,
    pub attempt: Identifier,
}

impl LocalRecord for PreserveHead {}

impl PreserveIntent {
    pub fn read<T: Tree>(
        store: &Store<'_, T>,
        preserve: &T::Dir,
        attempt: &Identifier,
    ) -> Result<Option<Self>> {
        let name = EntryName::new(format!("{}.json", attempt.as_str()))?;
        let intent: Option<Self> = store.read(preserve, &name)?;
        if intent
            .as_ref()
            .is_some_and(|intent| &intent.attempt != attempt)
        {
            return Err(Error::BindingMismatch);
        }
        Ok(intent)
    }

    /// Publish or update an intent. The caller implements the phase transitions
    /// and holds the game lock.
    pub fn write<T: Tree>(&self, store: &Store<'_, T>, preserve: &T::Dir) -> Result<()> {
        use PreservePhase::{Bound, CreateArmed, SavePending, Saved};

        if let Some(previous) = Self::read(store, preserve, &self.attempt)? {
            if previous.target != self.target
                || previous.generation != self.generation
                || previous.predecessor != self.predecessor
            {
                return Err(Error::BindingMismatch);
            }
            match (&previous.progress, &self.progress) {
                (before, after) if before == after => (),
                (SavePending { rest: before }, Saved { rest: after }) if before == after => (),
                (CreateArmed, Bound { .. }) => (),
                _ => return Err(Error::BindingMismatch),
            }
        } else if !matches!(&self.progress, SavePending { .. } | CreateArmed) {
            return Err(Error::BindingMismatch);
        }
        store.write(
            preserve,
            &EntryName::new(format!("{}.json", self.attempt.as_str()))?,
            self,
        )
    }
}

impl PreserveHead {
    pub fn read<T: Tree>(
        store: &Store<'_, T>,
        preserve: &T::Dir,
        heads: &T::Dir,
        target: &RelativePath,
        generation: &Identifier,
    ) -> Result<Option<PreserveIntent>> {
        let Some(head) = Self::read_reference(store, heads, target, generation)? else {
            return Ok(None);
        };
        Ok(Some(head.intent(store, preserve)?))
    }

    /// Make a previously published and confirmed intent active.
    pub fn write<T: Tree>(
        &self,
        store: &Store<'_, T>,
        preserve: &T::Dir,
        heads: &T::Dir,
    ) -> Result<()> {
        let active = Self::read(store, preserve, heads, &self.target, &self.generation)?;
        let attempt = EntryName::new(format!("{}.json", self.attempt.as_str()))?;
        let intent: PreserveIntent = store.confirm(preserve, &attempt)?;
        self.check_intent(&intent)?;
        let name = EntryName::new(format!("{}.json", self.target.digest()))?;
        if let Some(active) = &active
            && active.attempt == self.attempt
        {
            let confirmed: Self = store.confirm(heads, &name)?;
            if &confirmed != self {
                return Err(Error::BindingMismatch);
            }
            return Ok(());
        }
        if intent.predecessor.as_ref() != active.as_ref().map(|previous| &previous.attempt) {
            return Err(Error::BindingMismatch);
        }
        store.write(heads, &name, self)
    }

    fn read_reference<T: Tree>(
        store: &Store<'_, T>,
        heads: &T::Dir,
        target: &RelativePath,
        generation: &Identifier,
    ) -> Result<Option<Self>> {
        let name = EntryName::new(format!("{}.json", target.digest()))?;
        let head: Option<Self> = store.read(heads, &name)?;
        if head
            .as_ref()
            .is_some_and(|head| &head.target != target || &head.generation != generation)
        {
            return Err(Error::BindingMismatch);
        }
        Ok(head)
    }

    fn intent<T: Tree>(&self, store: &Store<'_, T>, preserve: &T::Dir) -> Result<PreserveIntent> {
        let intent =
            PreserveIntent::read(store, preserve, &self.attempt)?.ok_or(Error::BindingMismatch)?;
        self.check_intent(&intent)?;
        Ok(intent)
    }

    fn check_intent(&self, intent: &PreserveIntent) -> Result<()> {
        if intent.target != self.target
            || intent.generation != self.generation
            || intent.attempt != self.attempt
        {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }
}
