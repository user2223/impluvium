// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Pure planning for a new installation from verified release documents.

use std::collections::{BTreeMap, HashSet};

use impluvium_protocol::{
    decode::{Diagnostic, Reason},
    manifest::{Chunk, Entry, EntryType},
    path::{self, WindowsVariant},
};

use crate::{
    Error, Result,
    state::{
        Identifier, InstallBinding, RootProbe,
        descriptor::{VerifiedDescriptor, VerifiedManifest},
    },
};

const MIN_RESERVE: u64 = 256 * 1024 * 1024;
const ENTRY_METADATA: u64 = 4096;
const CONTROL_BLOCKS: u64 = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetPlatform {
    Unix,
    Windows,
}

#[derive(Clone, Copy, Debug)]
pub enum PlannedEntry<'a> {
    Directory { mode: Option<u32> },
    File(&'a Entry),
    Symlink(&'a str),
}

pub struct InstallPlan<'a> {
    manifest: &'a VerifiedManifest<'a>,
    descriptor: &'a VerifiedDescriptor<'a>,
    binding: InstallBinding,
    platform: TargetPlatform,
    entries: BTreeMap<&'a str, PlannedEntry<'a>>,
    metadata_bytes: u64,
    has_symlinks: bool,
}

impl<'a> InstallPlan<'a> {
    pub fn new(
        manifest: &'a VerifiedManifest<'a>,
        descriptor: &'a VerifiedDescriptor<'a>,
        generation: Identifier,
        platform: TargetPlatform,
    ) -> Result<Self> {
        let model = manifest.model();
        let watermark = descriptor.watermark();
        if watermark.manifest_id != manifest.id()
            || watermark.release.game.as_str() != model.game_id.as_str()
            || watermark.release.version.as_str() != model.version_id.as_str()
        {
            return Err(Error::BindingMismatch);
        }
        let mut entries = BTreeMap::new();
        let mut has_symlinks = false;
        for entry in &model.entries {
            if entry.path.split('/').any(protected_name) {
                return Err(Error::InvalidMetadata("protected payload path"));
            }
            let mut path = entry.path.as_str();
            while let Some((parent, _)) = path.rsplit_once('/') {
                if entries.contains_key(parent) {
                    break;
                }
                entries.insert(parent, PlannedEntry::Directory { mode: None });
                path = parent;
            }
            let planned = match entry.r#type.to_i32() {
                kind if kind == EntryType::Regular as i32 => PlannedEntry::File(entry),
                kind if kind == EntryType::Directory as i32 => PlannedEntry::Directory {
                    mode: Some(entry.mode),
                },
                kind if kind == EntryType::Symlink as i32 => {
                    if protected_symlink_target(&entry.path, &entry.symlink_target) {
                        return Err(Error::InvalidMetadata("protected payload path"));
                    }
                    has_symlinks = true;
                    PlannedEntry::Symlink(&entry.symlink_target)
                }
                _ => return Err(Error::InvalidMetadata("unknown manifest entry type")),
            };
            entries.insert(entry.path.as_str(), planned);
        }
        if platform == TargetPlatform::Windows {
            path::validate_windows(&model.entries, WindowsVariant::Installation)?;
        }
        // Account for payload entries, the control records and both original
        // envelopes (the descriptor is also held in the library cache).
        let metadata_bytes = (entries.len() as u64 + CONTROL_BLOCKS) * ENTRY_METADATA
            + manifest.bytes().len() as u64
            + 2 * descriptor.bytes().len() as u64;
        let plan = Self {
            manifest,
            descriptor,
            binding: InstallBinding {
                release: watermark.release.clone(),
                manifest_id: manifest.id(),
                generation,
                descriptor: watermark.snapshot.clone(),
            },
            platform,
            entries,
            metadata_bytes,
            has_symlinks,
        };
        plan.required_bytes(0)?;
        Ok(plan)
    }

    pub fn binding(&self) -> &InstallBinding {
        &self.binding
    }

    /// Includes implicit directories, ordered before their descendants.
    pub fn entries(&self) -> &BTreeMap<&'a str, PlannedEntry<'a>> {
        &self.entries
    }

    pub fn chunks(&self) -> &[Chunk] {
        &self.manifest.model().chunks
    }

    pub fn payload_bytes(&self) -> u64 {
        self.manifest.model().total_size
    }

    pub fn metadata_bytes(&self) -> u64 {
        self.metadata_bytes
    }

    /// Credit is limited to already confirmed payload bytes owned by this
    /// installation. The reserve is one percent of remaining work rounded up,
    /// with a minimum of 256 MiB.
    pub fn required_bytes(&self, confirmed_payload: u64) -> Result<u64> {
        self.required_bytes_after(confirmed_payload, 0)
    }

    pub(crate) fn required_bytes_after(
        &self,
        confirmed_payload: u64,
        written_metadata: u64,
    ) -> Result<u64> {
        let payload = self
            .payload_bytes()
            .checked_sub(confirmed_payload)
            .ok_or(Error::BindingMismatch)?;
        let metadata = self
            .metadata_bytes
            .checked_sub(written_metadata)
            .ok_or(Error::BindingMismatch)?;
        let writes = payload.checked_add(metadata).ok_or(Error::SizeLimit)?;
        writes
            .checked_add(MIN_RESERVE.max(writes.div_ceil(100)))
            .ok_or(Error::SizeLimit)
    }

    pub fn check_root(&self, probe: &RootProbe) -> Result<()> {
        if self.has_symlinks && !probe.symlinks {
            return Err(Diagnostic {
                reason: Reason::unsupported_symlink,
                field: "Entry.type",
            }
            .into());
        }
        if self.platform == TargetPlatform::Unix && !probe.case_sensitive {
            let mut keys = HashSet::new();
            for entry in self.entries.keys() {
                if !keys.insert(path::collision_key(entry)) {
                    return Err(Error::InvalidMetadata("case-folded payload path collision"));
                }
            }
        }
        Ok(())
    }

    pub fn platform(&self) -> TargetPlatform {
        self.platform
    }

    pub fn manifest(&self) -> &VerifiedManifest<'_> {
        self.manifest
    }

    pub fn descriptor(&self) -> &VerifiedDescriptor<'_> {
        self.descriptor
    }
}

fn protected_symlink_target(path: &str, target: &str) -> bool {
    let mut resolved: Vec<_> = path
        .rsplit_once('/')
        .into_iter()
        .flat_map(|(parent, _)| parent.split('/'))
        .collect();
    for component in target.split('/') {
        match component {
            "." => {}
            ".." => {
                let _ = resolved.pop();
            }
            _ => resolved.push(component),
        }
    }
    resolved.into_iter().any(protected_name)
}

fn protected_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(".impluvium")
        || name
            .get(..".impluvium-probe-".len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(".impluvium-probe-"))
}
