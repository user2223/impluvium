// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{ffi::OsString, num::NonZeroUsize, path::PathBuf};

use impluvium_builder::MAX_LAYER_ROOTS;

use super::{FORMAT, report::Failure};

const MAX_WORKERS: usize = 32;

#[derive(Debug)]
pub(super) struct Options {
    pub roots: Vec<PathBuf>,
    pub input: PathBuf,
    pub manifest: PathBuf,
    pub locator: PathBuf,
    pub workers: NonZeroUsize,
}

impl Options {
    pub fn parse(args: &[OsString]) -> Result<Self, Failure> {
        let mut base = None;
        let mut layers = Vec::new();
        let mut input = None;
        let mut manifest = None;
        let mut locator = None;
        let mut format = None;
        let mut concurrency = None;
        let mut progress = None;
        for pair in args.chunks(2) {
            let [flag, value] = pair else {
                return Err(Failure::options("each option requires a value"));
            };
            if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
                return Err(Failure::options("each option requires a value"));
            }
            let item = match flag.to_str() {
                Some("--root") => &mut base,
                Some("--layer") => {
                    if layers.len() == MAX_LAYER_ROOTS - 1 {
                        return Err(Failure::options("too many layer roots"));
                    }
                    layers.push(PathBuf::from(value.as_os_str()));
                    continue;
                }
                Some("--input") => &mut input,
                Some("--out") => &mut manifest,
                Some("--locator") => &mut locator,
                Some("--format") => &mut format,
                Some("--concurrency") => &mut concurrency,
                Some("--progress") => &mut progress,
                _ => return Err(Failure::options("unrecognized option")),
            };
            if item.replace(value).is_some() {
                return Err(Failure::options("option was supplied more than once"));
            }
        }
        if format.is_none_or(|value| value != FORMAT) {
            return Err(Failure::options("expected --format v3"));
        }
        if progress.is_some_and(|value| value != "ndjson") {
            return Err(Failure::options("only NDJSON progress is supported"));
        }
        let workers = if let Some(value) = concurrency {
            value
                .to_str()
                .and_then(|value| value.parse::<NonZeroUsize>().ok())
                .filter(|value| value.get() <= MAX_WORKERS)
                .ok_or_else(|| {
                    Failure::options("concurrency must be an integer from 1 through 32")
                })?
        } else {
            NonZeroUsize::MIN
        };
        let base = base.ok_or_else(|| Failure::missing("missing --root"))?;
        let input = input.ok_or_else(|| Failure::missing("missing --input"))?;
        let manifest = manifest.ok_or_else(|| Failure::options("missing --out"))?;
        let locator = locator.ok_or_else(|| Failure::options("missing --locator"))?;
        Ok(Self {
            roots: std::iter::once(PathBuf::from(base.as_os_str()))
                .chain(layers)
                .collect(),
            input: PathBuf::from(input.as_os_str()),
            manifest: PathBuf::from(manifest.as_os_str()),
            locator: PathBuf::from(locator.as_os_str()),
            workers,
        })
    }
}
