// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Saving inputs for the differential check. The files are the single source
//! of both readers' decisions, so a disagreement can be replayed from them
//! later without the generator. Layout: `binary/<Message>/<digest>.bin`,
//! `json/<Message>/<digest>.bin`, `envelope/<payload type>/<digest>.bin`.

use crate::{
    case::{Case, Input},
    corpus, decision, driver,
    rng::{Rng, name_id},
    testkeys,
};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Options {
    pub seed: u64,
    /// Mutated inputs per input class, in addition to the seeds.
    pub mutated: u64,
    pub max_input: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            seed: 0x1317_2026_1128,
            mutated: 0,
            max_input: corpus::MAX_INPUT,
        }
    }
}

fn write(root: &Path, class: &str, name: &str, bytes: &[u8]) -> Result<bool, String> {
    let directory = root.join(class).join(name);
    std::fs::create_dir_all(&directory).map_err(|e| format!("{}: {e}", directory.display()))?;
    let path = directory.join(decision::file_name(bytes));
    if path.exists() {
        return Ok(false);
    }
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

fn purpose(case: &Case) -> usize {
    usize::from(case.variant & 7) % testkeys::PURPOSES.len()
}

/// Save one case in the layout; payloads are signed first. Returns whether a file was added.
pub fn save_case(root: &Path, case: &Case) -> Result<bool, String> {
    match case.input {
        Input::Binary => write(root, "binary", case.kind.name(), &case.payload),
        Input::Json => write(root, "json", case.kind.name(), &case.payload),
        Input::Envelope => {
            let name = testkeys::PURPOSES[purpose(case)];
            write(root, "envelope", name, &case.payload)
        }
        Input::Payload => {
            let purpose = purpose(case);
            match testkeys::sign(purpose, &case.payload) {
                Some(signed) => write(root, "envelope", testkeys::PURPOSES[purpose], &signed),
                None => Ok(false),
            }
        }
        Input::Text => Ok(false),
    }
}

/// Write the seeds and, deterministically, mutated variants. Returns the number of files added.
pub fn export(root: &Path, options: &Options) -> Result<usize, String> {
    let seeds = corpus::all_seeds(options.max_input)?;
    let mut added = 0;
    for case in &seeds {
        added += usize::from(save_case(root, case)?);
    }
    for input in [Input::Binary, Input::Json, Input::Envelope, Input::Payload] {
        let class: Vec<Case> = seeds
            .iter()
            .filter(|case| case.input == input)
            .cloned()
            .collect();
        if class.is_empty() {
            continue;
        }
        let stream = name_id(&format!("export-{}", input.name()));
        for iteration in 0..options.mutated {
            let mut rng = Rng::for_execution(options.seed, stream, iteration);
            let case = driver::mutated_case(&mut rng, &class, options.max_input);
            added += usize::from(save_case(root, &case)?);
        }
    }
    Ok(added)
}
