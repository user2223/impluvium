// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    num::NonZeroUsize,
};

use impluvium_platform::tree::Tree;
use impluvium_protocol::{decode::Diagnostic, path};

use crate::{
    BuildError, InputEntry, InputKind, InputScan, Inventory, InventoryError, Locator, LocatorError,
    Profile, SourceFile, VersionMetadata, manifest,
};

pub const MAX_LAYER_ROOTS: usize = 4096;

type InputCheckError = Box<dyn std::error::Error + Send + Sync>;

/// Versioned rules for the ordered source roots, starting with the base.
#[derive(Debug)]
pub struct LayerInput {
    pub version: u32,
    pub layers: Vec<LayerRules>,
}

impl LayerInput {
    pub const VERSION: u32 = 1;
}

/// Selection and deletion rules for one source root.
#[derive(Debug)]
pub struct LayerRules {
    pub root_index: u32,
    /// Select these entries and their subtrees. Ancestors are included.
    /// `None` selects the entire root and an empty list selects nothing.
    pub select: Option<Vec<String>>,
    /// Remove these paths and their subtrees after applying the selection.
    pub delete: Vec<String>,
}

impl LayerRules {
    pub fn all(root_index: u32) -> Self {
        Self {
            root_index,
            select: None,
            delete: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct LayeredBuild {
    pub manifest: Vec<u8>,
    pub locator: Locator,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum LayerError {
    UnsupportedVersion(u32),
    MissingBase,
    TooManyRoots,
    RootCountMismatch {
        rules: usize,
        roots: usize,
    },
    RootOrder {
        expected: u32,
        actual: u32,
    },
    InvalidRulePath {
        root: u32,
        path: String,
        diagnostic: Diagnostic,
    },
    DuplicatePath {
        root: u32,
        path: String,
    },
    MissingSelection {
        root: u32,
        path: String,
    },
    TypeConflict {
        root: u32,
        path: String,
    },
    Inventory {
        root: u32,
        error: InventoryError,
    },
    InputCheck {
        root: u32,
        error: InputCheckError,
    },
    Build(BuildError),
    Locator(LocatorError),
}

impl fmt::Display for LayerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported layer input version {version}")
            }
            Self::MissingBase => formatter.write_str("missing base root"),
            Self::TooManyRoots => formatter.write_str("too many layer roots"),
            Self::RootCountMismatch { rules, roots } => {
                write!(
                    formatter,
                    "layer input describes {rules} roots, received {roots}"
                )
            }
            Self::RootOrder { expected, actual } => {
                write!(
                    formatter,
                    "expected layer root index {expected}, received {actual}"
                )
            }
            Self::InvalidRulePath {
                root,
                path,
                diagnostic,
            } => {
                write!(
                    formatter,
                    "invalid path {path:?} in layer {root} ({:?})",
                    diagnostic.reason
                )
            }
            Self::DuplicatePath { root, path } => {
                write!(formatter, "duplicate path {path:?} in layer {root}")
            }
            Self::MissingSelection { root, path } => {
                write!(
                    formatter,
                    "selected path {path:?} is absent from layer {root}"
                )
            }
            Self::TypeConflict { root, path } => {
                write!(formatter, "type conflict at {path:?} in layer {root}")
            }
            Self::Inventory { root, error } => write!(formatter, "layer {root}: {error}"),
            Self::InputCheck { root, error } => write!(formatter, "layer {root}: {error}"),
            Self::Build(error) => fmt::Display::fmt(error, formatter),
            Self::Locator(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for LayerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Inventory { error, .. } => Some(error),
            Self::InputCheck { error, .. } => Some(error.as_ref()),
            Self::Build(error) => Some(error),
            Self::Locator(error) => Some(error),
            _ => None,
        }
    }
}

/// Build a complete manifest and locator using the held roots in base-first order.
/// All roots must pass final source verification before either output is returned.
pub fn build_layers<T: Tree + ?Sized>(
    roots: &[&T],
    input: &LayerInput,
    profile: Profile,
    metadata: VersionMetadata<'_>,
    workers: NonZeroUsize,
) -> Result<LayeredBuild, LayerError> {
    build_layers_checked(roots, input, profile, metadata, workers, |_| Ok(()))
}

/// Check each provisional inventory before applying selection or deletion rules.
/// Checks can read file prefixes through the same held roots and stat snapshots.
pub fn build_layers_checked<T: Tree + ?Sized>(
    roots: &[&T],
    input: &LayerInput,
    profile: Profile,
    metadata: VersionMetadata<'_>,
    workers: NonZeroUsize,
    check: impl Fn(&InputScan<'_, T>) -> Result<(), InputCheckError>,
) -> Result<LayeredBuild, LayerError> {
    check_roots(roots.len(), input)?;
    let scans = roots
        .iter()
        .zip(&input.layers)
        .map(|(&tree, rules)| {
            let scan = Inventory::begin(tree, profile).map_err(|error| LayerError::Inventory {
                root: rules.root_index,
                error,
            })?;
            check(&scan).map_err(|error| LayerError::InputCheck {
                root: rules.root_index,
                error,
            })?;
            Ok(scan)
        })
        .collect::<Result<Vec<_>, LayerError>>()?;
    let mut effective = BTreeMap::new();
    for (scan, rules) in scans.iter().zip(&input.layers) {
        apply_layer(&mut effective, scan, rules)?;
    }

    let entries: Vec<_> = effective.values().map(|source| source.entry).collect();
    let reads: Vec<_> = effective
        .values()
        .filter(|source| source.entry.kind() == &InputKind::File)
        .map(|source| (source.scan, source.entry))
        .collect();
    let content = manifest::read_files(&reads, workers).map_err(LayerError::Build)?;
    let model = manifest::assemble(&entries, content, metadata).map_err(LayerError::Build)?;
    let manifest = manifest::encode(&model, profile).map_err(LayerError::Build)?;
    let sources = effective
        .into_iter()
        .filter(|(_, source)| source.entry.kind() == &InputKind::File)
        .map(|(path, source)| {
            let metadata = source.entry.metadata();
            Ok(SourceFile {
                root_index: source.root,
                path: path.into(),
                size: metadata.len,
                mtime_ns: metadata.modified_ns.ok_or(LocatorError::InvalidFormat)?,
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(LayerError::Locator)?;
    let locator = Locator::for_manifest(roots.len() as u32, &manifest, &model, sources)
        .map_err(LayerError::Locator)?;
    for (scan, rules) in scans.into_iter().zip(&input.layers) {
        scan.finish().map_err(|error| LayerError::Inventory {
            root: rules.root_index,
            error,
        })?;
    }
    Ok(LayeredBuild { manifest, locator })
}

fn check_roots(count: usize, input: &LayerInput) -> Result<(), LayerError> {
    if input.version != LayerInput::VERSION {
        return Err(LayerError::UnsupportedVersion(input.version));
    }
    if count == 0 {
        return Err(LayerError::MissingBase);
    }
    if count > MAX_LAYER_ROOTS {
        return Err(LayerError::TooManyRoots);
    }
    if count != input.layers.len() {
        return Err(LayerError::RootCountMismatch {
            rules: input.layers.len(),
            roots: count,
        });
    }
    for (index, rules) in input.layers.iter().enumerate() {
        if rules.root_index != index as u32 {
            return Err(LayerError::RootOrder {
                expected: index as u32,
                actual: rules.root_index,
            });
        }
    }
    Ok(())
}

fn rule_paths(root: u32, paths: &[String]) -> Result<BTreeSet<&str>, LayerError> {
    let mut unique = BTreeSet::new();
    for path in paths {
        path::validate_base(path, "").map_err(|diagnostic| LayerError::InvalidRulePath {
            root,
            path: path.clone(),
            diagnostic,
        })?;
        if !unique.insert(path.as_str()) {
            return Err(LayerError::DuplicatePath {
                root,
                path: path.clone(),
            });
        }
    }
    Ok(unique)
}

fn ancestors_and_self(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |&path| {
        path.rsplit_once('/').map(|(parent, _)| parent)
    })
}

fn covered(path: &str, paths: &BTreeSet<&str>) -> bool {
    !paths.is_empty() && ancestors_and_self(path).any(|ancestor| paths.contains(ancestor))
}

struct LayerEntry<'a, 'tree, T: Tree + ?Sized> {
    root: u32,
    scan: &'a InputScan<'tree, T>,
    entry: &'a InputEntry,
}

fn apply_layer<'a, 'tree, T: Tree + ?Sized>(
    effective: &mut BTreeMap<&'a str, LayerEntry<'a, 'tree, T>>,
    scan: &'a InputScan<'tree, T>,
    rules: &LayerRules,
) -> Result<(), LayerError> {
    let root = rules.root_index;
    let entries = scan.provisional_entries();
    let delete = rule_paths(root, &rules.delete)?;
    let select = if let Some(paths) = &rules.select {
        let paths = rule_paths(root, paths)?;
        let mut ancestors = BTreeSet::new();
        for &path in &paths {
            if entries
                .binary_search_by(|entry| entry.path().cmp(path))
                .is_err()
            {
                return Err(LayerError::MissingSelection {
                    root,
                    path: path.into(),
                });
            }
            ancestors.extend(ancestors_and_self(path).skip(1));
        }
        Some((paths, ancestors))
    } else {
        None
    };

    let mut previous = None;
    for entry in entries {
        let path = entry.path();
        if previous.replace(path) == Some(path) {
            return Err(LayerError::DuplicatePath {
                root,
                path: path.into(),
            });
        }
        if let Some((paths, ancestors)) = &select
            && !ancestors.contains(path)
            && !covered(path, paths)
        {
            continue;
        }
        if let Some(older) = effective.insert(path, LayerEntry { root, scan, entry })
            && (older.entry.kind() == &InputKind::Directory)
                != (entry.kind() == &InputKind::Directory)
            && !covered(path, &delete)
        {
            return Err(LayerError::TypeConflict {
                root,
                path: path.into(),
            });
        }
    }
    if !delete.is_empty() {
        effective.retain(|path, _| !covered(path, &delete));
    }
    Ok(())
}
