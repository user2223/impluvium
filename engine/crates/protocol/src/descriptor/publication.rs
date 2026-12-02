// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use crate::{
    decode::{Diagnostic, Reason, error},
    ids::ManifestId,
    limits::{DEPENDENCY_PATH_EDGES, DEPENDENCY_VERSIONS},
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Dependency projection of a structurally checked descriptor. The caller supplies
/// one current descriptor per version, from one consistent publication snapshot.
#[derive(Clone, Copy, Debug)]
pub struct PublishedRelease<'a> {
    pub manifest_id: ManifestId,
    pub requires: &'a [String],
}
#[derive(Debug, Eq, PartialEq)]
pub struct PublicationFailure<'a> {
    pub version_id: &'a str,
    pub diagnostic: Diagnostic,
}

/// Check the hypothetical replacement and all reverse-reachable published roots.
/// Storage and atomic publication are the caller's responsibility.
///
/// After ordering the snapshot, graph-wide passes are O(V + E). Each affected
/// closure is also visited up to the version cap plus one, with a bounded
/// number of outgoing edges per structurally checked descriptor.
pub fn validate_publication<'a>(
    version_id: &'a str,
    next: PublishedRelease<'a>,
    published: &BTreeMap<&'a str, PublishedRelease<'a>>,
) -> Result<Vec<&'a str>, PublicationFailure<'a>> {
    let mut snapshot = published.clone();
    snapshot.insert(version_id, next);
    let names: Vec<_> = snapshot.keys().copied().collect();
    let releases: Vec<_> = snapshot.values().copied().collect();
    let indexes: HashMap<_, _> = names.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    let n = names.len();
    let mut reverse = vec![Vec::new(); n];
    let mut degree = vec![0usize; n];
    let mut missing = vec![false; n];
    for (i, release) in releases.iter().enumerate() {
        for required in release.requires {
            if let Some(&j) = indexes.get(required.as_str()) {
                reverse[j].push(i);
                degree[i] += 1;
            } else {
                missing[i] = true;
            }
        }
    }
    // Missing descendants take precedence over the remaining closure checks.
    let mut queue: VecDeque<_> = (0..n).filter(|&i| missing[i]).collect();
    while let Some(i) = queue.pop_front() {
        for &parent in &reverse[i] {
            if !missing[parent] {
                missing[parent] = true;
                queue.push_back(parent);
            }
        }
    }
    let root = indexes[version_id];
    let mut affected = vec![false; n];
    affected[root] = true;
    queue.push_back(root);
    while let Some(i) = queue.pop_front() {
        for &parent in &reverse[i] {
            if !affected[parent] {
                affected[parent] = true;
                queue.push_back(parent);
            }
        }
    }
    // Removing leaves leaves exactly cycles and their ancestors. During removal,
    // each acyclic closure is summarized once; nine IDs suffice to prove > eight.
    let mut manifests: Vec<Vec<ManifestId>> =
        releases.iter().map(|r| vec![r.manifest_id]).collect();
    let mut longest_paths = vec![0usize; n];
    queue.extend((0..n).filter(|&i| degree[i] == 0));
    while let Some(i) = queue.pop_front() {
        let path_through_leaf = longest_paths[i] + 1;
        for &parent in &reverse[i] {
            longest_paths[parent] = longest_paths[parent].max(path_through_leaf);
            // Distinct indexes: an edge to itself cannot be a removed leaf.
            for k in 0..manifests[i].len() {
                let id = manifests[i][k];
                if manifests[parent].len() < 9 && !manifests[parent].contains(&id) {
                    manifests[parent].push(id);
                }
            }
            degree[parent] -= 1;
            if degree[parent] == 0 {
                queue.push_back(parent);
            }
        }
    }
    let closure_too_large = |root: usize| {
        let mut seen = HashSet::from([root]);
        let mut pending = vec![root];
        while let Some(i) = pending.pop() {
            for required in releases[i].requires {
                let child = indexes[required.as_str()];
                if seen.insert(child) {
                    if seen.len() > DEPENDENCY_VERSIONS {
                        return true;
                    }
                    pending.push(child);
                }
            }
        }
        false
    };
    let mut checked = Vec::new();
    for i in std::iter::once(root).chain((0..n).filter(|&i| i != root && affected[i])) {
        checked.push(names[i]);
        let reason = if missing[i] {
            Some(Reason::dependency_not_found)
        } else if degree[i] != 0 {
            Some(Reason::dependency_cycle)
        } else if closure_too_large(i) || longest_paths[i] > DEPENDENCY_PATH_EDGES {
            Some(Reason::dependency_graph_too_large)
        } else if manifests[i].len() > 8 {
            Some(Reason::ticket_set_too_large)
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(PublicationFailure {
                version_id: names[i],
                diagnostic: error(reason, ""),
            });
        }
    }
    Ok(checked)
}
