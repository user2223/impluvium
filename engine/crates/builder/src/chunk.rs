// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    io,
    sync::atomic::{AtomicUsize, Ordering},
};

use impluvium_platform::tree::Tree;
use impluvium_protocol::{fastcdc, hash::Algorithm, limits};

use crate::{InputEntry, InputScan, ReadError, ReadErrorKind};

pub(crate) struct ChunkDigest {
    pub(crate) id: [u8; 32],
    pub(crate) size: u64,
}

pub(crate) struct FileContent {
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) mode: u32,
    pub(crate) hash: [u8; 32],
    pub(crate) chunks: Vec<ChunkDigest>,
}

/// Each worker reuses a read buffer and holds at most one FastCDC window.
pub(crate) struct ChunkReader {
    buffer: Vec<u8>,
    window: Vec<u8>,
}

impl ChunkReader {
    pub(crate) fn new() -> Self {
        Self {
            buffer: vec![0; 64 * 1024],
            window: Vec::new(),
        }
    }

    pub(crate) fn read<T: Tree + ?Sized>(
        &mut self,
        scan: &InputScan<'_, T>,
        entry: &InputEntry,
        index_count: &AtomicUsize,
    ) -> Result<FileContent, ReadError> {
        let metadata = entry.metadata();
        let use_fastcdc = metadata.len > fastcdc::MAX as u64;
        let window = &mut self.window;
        window.clear();
        if use_fastcdc {
            window.reserve(fastcdc::MAX);
        }

        let mut file_hash = Algorithm::Sha256.hasher();
        let mut chunks = Vec::new();
        let mut record = |id, size| -> io::Result<()> {
            if index_count.fetch_add(1, Ordering::Relaxed) >= limits::CHUNK_INDEXES {
                return Err(io::Error::other("manifest chunk index limit exceeded"));
            }
            chunks.push(ChunkDigest { id, size });
            Ok(())
        };

        scan.read_file(entry.path(), &mut self.buffer, |mut bytes| {
            file_hash.update(bytes);
            if use_fastcdc {
                while !bytes.is_empty() {
                    let (part, rest) = bytes.split_at(bytes.len().min(fastcdc::MAX - window.len()));
                    window.extend_from_slice(part);
                    bytes = rest;
                    // A short read does not end a window. Wait for MAX bytes or EOF.
                    if window.len() == fastcdc::MAX {
                        let length = fastcdc::cut(window);
                        let (chunk, _) = window.split_at(length);
                        record(Algorithm::Sha256.digest(chunk), length as u64)?;
                        window.copy_within(length.., 0);
                        window.truncate(fastcdc::MAX - length);
                    }
                }
            }
            Ok(())
        })?;

        let hash = file_hash.finish();
        let read_error = |error| ReadError {
            path: entry.path().into(),
            kind: ReadErrorKind::Consumer(error),
        };
        if use_fastcdc {
            let mut tail = window.as_slice();
            while !tail.is_empty() {
                let (chunk, rest) = tail.split_at(fastcdc::cut(tail));
                record(Algorithm::Sha256.digest(chunk), chunk.len() as u64).map_err(read_error)?;
                tail = rest;
            }
        } else if metadata.len != 0 {
            record(hash, metadata.len).map_err(read_error)?;
        }

        Ok(FileContent {
            path: entry.path().into(),
            size: metadata.len,
            mode: metadata.unix_mode.unwrap_or(0) & 0o777,
            hash,
            chunks,
        })
    }
}
