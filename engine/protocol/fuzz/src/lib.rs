// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Bounded, reproducible fuzzing of the protocol parsers and validators.
//!
//! Every target calls only functions of this repository's protocol crate, in
//! process. A run is a pure function of its seed, its start iteration and the
//! seed corpus, so any single execution can be replayed alone. Findings are
//! written as small text cases that the regression replay executes again.

#![forbid(unsafe_code)]

pub mod case;
pub mod corpus;
pub mod decision;
pub mod driver;
pub mod export;
pub mod generate;
pub mod mutate;
pub mod rng;
pub mod targets;
pub mod testkeys;
pub mod typed;
