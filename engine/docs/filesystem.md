<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# File-system contract

[`Tree`](../crates/platform/src/tree.rs) holds a root. Callers descend with
directory handles and one native entry name at a time. An opened handle pins
its object for checks, I/O and synchronization. Entry metadata observes a
name at the time of lookup. When a check governs handle I/O, inspect the
opened handle. Use object identities within their issuing backend. A different
identity during cache validation or recovery is `identity_changed`.

Backends must confine operations to their root and reject foreign handles.
Payload access must exclude protected metadata directories. Opening an entry
for traversal or file I/O must reject symbolic links. Builders can inspect a
link and read its stored target as data. A native backend must bound the
parent-handle cache and invalidate entries whose identity changed.

Exclusive creation and atomic no-replace moves preserve occupied targets,
including links. Obtain a source binding and its metadata from
`Tree::bind_move_source` before moving. If the check used a different held
handle, compare its identity with the binding's metadata while both are held.
The move uses the bound source and the held destination parent. The backend
must validate the source binding as part of the move or exclude changes to it
throughout validation and mutation. A missing or rebound source name yields
`identity_changed`. Backends that lack either guarantee return `not_available`
before changing either name.

Positioned reads and writes may be short. Callers must account for the
returned byte count before confirming a file.

## Errors and connection

An unsuccessful lookup reports `not_found` only for confirmed absence.
`permission_denied`, `already_exists`, `busy`, `disk_full`, `identity_changed`
and `not_available` remain distinct. On capacity exhaustion, including quota
failure, preserve any existing resumable state and journal.

`RealTree::open` currently returns `not_available` before opening, probing or
modifying the root, including on Linux. Native support requires root probes
for file-system type, case sensitivity, timestamp resolution, symbolic links
and mount boundaries. The Linux backend is expected to use `cap-std` for
capability-based directory access and nonblocking exclusive `flock` for write
operations. Lock contention reports `busy`. Control and lock directories must
reside on a local file system. NFS, SMB/CIFS, AFS, OCFS2 and FUSE are excluded
there. Lock files remain in place across release and recovery.

## Durable confirmation

A mutation may be visible before it is durable. Confirm each step only after
all of its required barriers succeed.

1. Finish writing and setting the final file metadata. Synchronize both on
   the writable handle. For a newly published name, also synchronize its
   parent directory.
2. Synchronize new directories from the innermost child out through the
   existing ancestor. Complete these barriers before a move that needs those
   directories to exist durably.
3. After a move, synchronize the destination parent and the source parent.
   A single directory synchronization suffices when they are the same
   object. When removing a name, synchronize its parent.

A failed file or directory synchronization leaves the step unconfirmed,
even if a previous barrier succeeded. Stop before any later destructive
operation or successful completion. Recovery acquires the required lock,
reads the actual objects again and repeats any missing barriers. Preserve
unrecognized or unreadable intent records. Keep locks held while a blocked
flush or any other associated writer is still running.

## Platform assumptions

On Linux the contract assumes that a successful directory `fsync`
(`Tree::sync_dir`) makes the relevant names durable on the supported file
system. A file flush covers the file's data and final metadata. Directory
barriers cover name changes. Tests on tmpfs can establish operation and
process-crash behavior. A power-loss guarantee depends on the underlying
file system, storage and successful barriers.

The common model treats durability of confirmed Windows names as an
assumption pending native flush API verification. The weaker loss-and-reordering
model allows names to be lost or reordered even after a successful directory
flush. Recovery may block and report this limit when it lacks evidence that
the required names survived.
