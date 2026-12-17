// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Call-indexed I/O faults for any tree.

use std::{collections::BTreeMap, io, ops::Range, path::PathBuf, sync::Mutex};

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{EntryName, Metadata, ObjectId, Tree},
};

use crate::{
    crash::{CrashTrace, Trace},
    sim_tree::Operation,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Fault {
    /// Pass a strict prefix to the backend and return its accepted byte count.
    ShortWrite { bytes: usize },
    /// Attempt a proper, nonempty range at its original offset, then return
    /// `Io` with the range actually accepted. A backend error takes precedence.
    TornWrite { range: Range<usize> },
    /// Return `Io` before invoking the file or directory synchronization.
    FlushError,
}

/// Call indices start at zero and count write, namespace and synchronization
/// calls in the order the wrapper executes them. Read-only calls and move
/// bindings leave the index unchanged. Incompatible faults return
/// `InvalidInput` before delegation.
pub struct FaultTree<T> {
    inner: T,
    faults: BTreeMap<usize, Fault>,
    calls: Mutex<Vec<CallRecord>>,
}

struct CallRecord {
    forwarded: bool,
    description: Option<String>,
}

struct Call<'a> {
    fault: Option<&'a Fault>,
    forwarded: bool,
    accepted: Option<Range<usize>>,
}

impl Call<'_> {
    fn forward<R>(&mut self, action: impl FnOnce() -> Result<R, Error>) -> Result<R, Error> {
        self.forwarded = true;
        action()
    }
}

impl<T> FaultTree<T> {
    pub fn new(inner: T, faults: impl IntoIterator<Item = (usize, Fault)>) -> Self {
        Self {
            inner,
            faults: faults.into_iter().collect(),
            calls: Mutex::new(Vec::new()),
        }
    }

    /// Access the wrapped tree. Route mutations through the wrapper when
    /// capturing a crash trace.
    pub fn inner(&self) -> &T {
        &self.inner
    }

    pub fn into_inner(self) -> T {
        self.inner
    }

    fn mutation_call<R>(
        &self,
        method: &'static str,
        flush: bool,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.call(method, |call| match call.fault {
            None => call.forward(action),
            Some(Fault::FlushError) if flush => Err(Error::new(ErrorKind::Io)),
            Some(_) => Err(Error::new(ErrorKind::InvalidInput)),
        })
    }

    fn call<R>(
        &self,
        method: &'static str,
        action: impl FnOnce(&mut Call<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut calls = self.calls.lock().map_err(|_| Error::new(ErrorKind::Io))?;
        let index = calls.len();
        let mut call = Call {
            fault: self.faults.get(&index),
            forwarded: false,
            accepted: None,
        };
        let result = action(&mut call);
        let description = call.fault.map(|fault| {
            let outcome = result
                .as_ref()
                .map_or_else(|error| error.kind().code(), |_| "ok");
            let accepted = call
                .accepted
                .map_or_else(String::new, |range| format!(", accepted {range:?}"));
            format!("{method} injected {fault:?} at call {index}{accepted}, returned {outcome}")
        });
        calls.push(CallRecord {
            forwarded: call.forwarded,
            description,
        });
        result
    }
}

impl<T: CrashTrace> CrashTrace for FaultTree<T> {
    fn crash_trace(&self) -> Result<Trace, Error> {
        let calls = self.calls.lock().map_err(|_| Error::new(ErrorKind::Io))?;
        let mut trace = self.inner.crash_trace()?;
        // The backend can have setup calls from before it was wrapped.
        let delegated = calls.iter().filter(|call| call.forwarded).count();
        let setup = trace
            .operations
            .len()
            .checked_sub(delegated)
            .ok_or_else(|| Error::new(ErrorKind::Io))?;
        let mut effects = trace.operations.split_off(setup).into_iter();
        for call in &*calls {
            let effect = if call.forwarded {
                Some(effects.next().ok_or_else(|| Error::new(ErrorKind::Io))?)
            } else {
                None
            };
            if let Some(description) = &call.description {
                trace.operations.push(Operation::Injected {
                    description: description.clone(),
                    effect: effect.map(Box::new),
                });
            } else {
                trace.operations.extend(effect);
            }
        }
        Ok(trace)
    }
}

impl<T: Tree> FaultTree<T> {
    fn write_range(
        &self,
        call: &mut Call<'_>,
        file: &T::WriteFile,
        offset: u64,
        data: &[u8],
        range: Range<usize>,
    ) -> Result<usize, Error> {
        let bytes = data
            .get(range.clone())
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
        let start = offset
            .checked_add(range.start as u64)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
        let written = call.forward(|| self.inner.write_at(file, start, bytes))?;
        if written > bytes.len() {
            return Err(Error::new(ErrorKind::Io));
        }
        call.accepted = Some(range.start..range.start + written);
        Ok(written)
    }
}

impl<T: Tree> Tree for FaultTree<T> {
    type Dir = T::Dir;
    type File = T::File;
    type WriteFile = T::WriteFile;
    type Entries = T::Entries;
    type MoveSource = T::MoveSource;

    fn root(&self) -> &Self::Dir {
        self.inner.root()
    }

    fn open_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::Dir, Error> {
        self.inner.open_dir(parent, name)
    }

    fn create_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.mutation_call("create_dir", false, || self.inner.create_dir(parent, name))
    }

    fn read_dir(&self, dir: &Self::Dir) -> Result<Self::Entries, Error> {
        self.inner.read_dir(dir)
    }

    fn dir_id(&self, dir: &Self::Dir) -> Result<ObjectId, Error> {
        self.inner.dir_id(dir)
    }

    fn dir_metadata(&self, dir: &Self::Dir) -> Result<Metadata, Error> {
        self.inner.dir_metadata(dir)
    }

    fn entry_metadata(&self, parent: &Self::Dir, name: &EntryName) -> Result<Metadata, Error> {
        self.inner.entry_metadata(parent, name)
    }

    fn read_link(&self, parent: &Self::Dir, name: &EntryName) -> Result<PathBuf, Error> {
        self.inner.read_link(parent, name)
    }

    fn open_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::File, Error> {
        self.inner.open_file(parent, name)
    }

    fn open_file_for_write(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
    ) -> Result<Self::WriteFile, Error> {
        self.inner.open_file_for_write(parent, name)
    }

    fn create_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::WriteFile, Error> {
        self.mutation_call("create_file", false, || {
            self.inner.create_file(parent, name)
        })
    }

    fn file_metadata(&self, file: &Self::File) -> Result<Metadata, Error> {
        self.inner.file_metadata(file)
    }

    fn read_at(&self, file: &Self::File, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        self.inner.read_at(file, offset, buffer)
    }

    fn write_at(&self, file: &Self::WriteFile, offset: u64, data: &[u8]) -> Result<usize, Error> {
        self.call("write_at", |call| match call.fault {
            None => call.forward(|| self.inner.write_at(file, offset, data)),
            Some(Fault::ShortWrite { bytes }) if *bytes < data.len() => {
                self.write_range(call, file, offset, data, 0..*bytes)
            }
            Some(Fault::TornWrite { range }) if !range.is_empty() && range.len() < data.len() => {
                let count = self.write_range(call, file, offset, data, range.clone())?;
                let start = range.start;
                let end = start + count;
                Err(Error::from_io(
                    ErrorKind::Io,
                    io::Error::other(format!("torn write accepted bytes {start}..{end}")),
                ))
            }
            Some(_) => Err(Error::new(ErrorKind::InvalidInput)),
        })
    }

    fn set_len(&self, file: &Self::WriteFile, len: u64) -> Result<(), Error> {
        self.mutation_call("set_len", false, || self.inner.set_len(file, len))
    }

    fn set_unix_mode(&self, file: &Self::WriteFile, mode: u32) -> Result<(), Error> {
        self.mutation_call("set_unix_mode", false, || {
            self.inner.set_unix_mode(file, mode)
        })
    }

    fn sync_file(&self, file: &Self::WriteFile) -> Result<(), Error> {
        self.mutation_call("sync_file", true, || self.inner.sync_file(file))
    }

    fn sync_dir(&self, dir: &Self::Dir) -> Result<(), Error> {
        self.mutation_call("sync_dir", true, || self.inner.sync_dir(dir))
    }

    fn bind_move_source(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
    ) -> Result<(Self::MoveSource, Metadata), Error> {
        self.inner.bind_move_source(parent, name)
    }

    fn move_no_replace(
        &self,
        source: &Self::MoveSource,
        destination_parent: &Self::Dir,
        destination: &EntryName,
    ) -> Result<(), Error> {
        self.mutation_call("move_no_replace", false, || {
            self.inner
                .move_no_replace(source, destination_parent, destination)
        })
    }

    fn remove_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.mutation_call("remove_file", false, || {
            self.inner.remove_file(parent, name)
        })
    }

    fn replace_file(
        &self,
        parent: &Self::Dir,
        source: &EntryName,
        staged: &Self::File,
        destination: &EntryName,
        previous: Option<&Self::File>,
    ) -> Result<(), Error> {
        self.mutation_call("replace_file", false, || {
            self.inner
                .replace_file(parent, source, staged, destination, previous)
        })
    }

    fn remove_file_checked(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
        file: &Self::File,
    ) -> Result<(), Error> {
        self.mutation_call("remove_file_checked", false, || {
            self.inner.remove_file_checked(parent, name, file)
        })
    }

    fn remove_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.mutation_call("remove_dir", false, || self.inner.remove_dir(parent, name))
    }

    fn free_space(&self, dir: &Self::Dir) -> Result<u64, Error> {
        self.inner.free_space(dir)
    }
}
