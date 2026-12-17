<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# File-system contract

[`Tree`](../crates/platform/src/tree.rs) holds a root. Callers descend with
directory handles and one native entry name at a time. An opened handle pins
its object for checks, I/O and synchronization. Entry metadata observes a
name at the time of lookup. When a check governs handle I/O, inspect the
opened handle. Use object identities within their issuing backend. A different
identity during cache validation or recovery is `identity_changed`.
Entry and file metadata report modification time in nanoseconds since the
Unix epoch, or `None` when the backend cannot report it.

Backends must confine operations to their root and reject foreign handles.
Payload access must exclude protected metadata directories. Opening an entry
for traversal or file I/O must reject symbolic links. Builders can inspect a
link and read its stored target as data. Any parent-handle cache must be
bounded and invalidate entries whose identity changed.

Exclusive creation and atomic no-replace moves preserve occupied targets,
including links. Obtain a source binding and its metadata from
`Tree::bind_move_source` before moving. If the check used a different held
handle, compare its identity with the binding's metadata while both are held.
The move uses the bound source and the held destination parent. The backend
must validate the source binding as part of the move or exclude changes to it
throughout validation and mutation. A missing or rebound source name yields
`identity_changed`. Backends that lack either guarantee return `not_available`
before changing either name.

`Tree::replace_file` publishes a staged regular file under a destination name
in the same held parent. Pass the held current destination file to replace it,
or pass no previous handle to require a vacant name. A missing or rebound
name that disagrees with these bindings returns `identity_changed` and leaves
both names untouched. Backends without checked atomic replacement return
`not_available`. The caller synchronizes the staged file before publication
and the parent after publication.

Positioned reads and writes may be short. Callers must account for the
returned byte count before confirming a file.

## Errors and connection

An unsuccessful lookup reports `not_found` only for confirmed absence.
`permission_denied`, `already_exists`, `busy`, `disk_full`, `identity_changed`
and `not_available` remain distinct. On capacity exhaustion, including quota
failure, preserve any existing resumable state and journal.

On Linux, `RealTree::open` holds an existing root with `cap-std` and reads its
file-system type and mount ID. It leaves the root unchanged. On Windows,
`RealTree::open` returns `not_available` before accessing the supplied root.

## Linux tree and probes

The Linux tree uses held directory capabilities and single-component lookups.
It reserves `.impluvium` for control metadata and reserves the temporary probe
names. Payload lookup also checks the identity of existing control entries to
reject file-system aliases. Open file handles are checked independently of
their names and remain usable after a move. Each operation uses the supplied
parent handle directly. Available space is the number of blocks available to
the caller multiplied by the fragment size reported by `statvfs`.

Reading a multiply linked payload file reads the shared inode. Linux returns
`multiple_links` when opening a payload file for writing if the inode has
more than one hard link. It checks the held inode again before every write,
resize and mode change. This prevents a payload alias from changing control
data through any of those operations.

`RealTree::open_control_dir` opens the `.impluvium` directory of a held library
or game root and creates it exclusively if absent. It uses no-follow
lookup, checks the effective owner and permissions, and synchronizes the
control directory and then its parent. Ordinary entry lookup and iteration
hide `.impluvium`. An explicit control handle supports the ordinary tree
methods for metadata while keeping `locks` and its aliases inaccessible.
The lock API opens and manages that subtree.

`RealTree::open_bootstrap_game_control_dir` can create game control on a
held direct child of the library's bootstrap directory. It can also inspect
an existing control directory in a held game root. The bootstrap caller
confirms the directory barriers in publication order. The staged control
name is protected from ordinary lookup and iteration.

`root_mount` reports the `statfs` magic and `statx` mount ID. The
`probe_mount_boundary` lookup reports a different mount ID even for a bind
mount on the same volume. Payload lookups reject mount traversal with
`cross_device`. The Linux backend requires `openat2` and `statx` mount IDs.

`probe_root` requires a writable root. It tests a case variant of a temporary
name, the modification-time step observed when setting sample timestamps and
the ability to create a symbolic link. The timestamp result is an observation
on that mount. If both endpoints of the two-second sample read back alike,
the resolution is unknown. A probe link creation that returns `EPERM`,
`EOPNOTSUPP` or `ENOSYS` reports `symlinks = false` and preserves the other
results. Other access and cleanup errors propagate to the caller.

The Linux threat model is cooperative. Every impluvium process honors the
advisory locks. The control directory is assumed to be modified only by
impluvium. RealTree guarantees source bindings, lock exclusivity and
preservation of foreign files on errors against concurrent RealTree users in
any process. A process running as the same user can bypass advisory locking
and swap a name between an identity check and the following name-based
operation. Such changes are outside the guarantee. RealTree rechecks identity
where it holds both handles and stops when it detects a different object.

Checked moves use `renameat2` with `RENAME_NOREPLACE` and the held parent
descriptors. The source binding pins the original entry, including a symbolic
link itself. The backend checks the name against that object while holding the
same directory `flock` used by RealTree operations that can remove or move the
source. A missing or rebound source reports `identity_changed`. Moves require
a supported local source directory owned by the effective user with group and
other write permissions disabled.

Checked replacement takes the same nonblocking namespace lock on the held
parent. RealTree verifies both regular file bindings and uses replacing
`renameat` for an existing destination. When a vacant destination is
required, `renameat2` with `RENAME_NOREPLACE` also protects against a concurrent
exclusive create or incoming move. RealTree holds the namespace lock through
the rename. The same cooperative threat model applies to both bindings.

Checked removal uses the same namespace lock to verify that the name still
refers to the held regular file. A missing or rebound name reports
`identity_changed` without unlinking anything. The caller synchronizes the
parent after removal.

## Linux locks

Game locks are stored as `<game-id>.lock` under `.impluvium/locks`. The same
directory holds a separate `library` lock. The lock guard owns the descriptor.
Dropping a game, library or namespace guard explicitly releases its lock in
the acquiring process, even if a subprocess still holds an inherited descriptor
before exec. After abrupt termination, the kernel releases the lock when
the last descriptor for the locked open file description closes. Lock files
remain in place across release and recovery.

Both shared and exclusive `flock` acquisition are nonblocking. An incompatible
lock reports `busy`. Writers take the game lock exclusively, and launchers can
hold it in shared mode. The library lock protects short library metadata
operations. Release the configuration lock after reading its snapshot, then
take the game lock before the library lock when both are needed.

The lock file opens with close-on-exec, no-follow, nonblocking and
no-controlling-terminal flags. New lock files use mode `0600` before applying
the process umask. Only regular files can serve as locks. After acquiring the
lock, RealTree compares the locked descriptor with the current entry in the
held lock directory. A mismatch releases the descriptor and retries
acquisition, up to three attempts. A holder can call `LockGuard::check_identity`
again. A missing or replaced entry reports `identity_changed` and the caller
must stop relying on that guard.

The root, control and lock directories must be owned by the effective user and
have group and other write permissions disabled. Control and lock directories
must stay on the root mount. The backend rejects NFS, SMB/CIFS, AFS, OCFS2 and
FUSE there based on the `statfs` file-system type.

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
assumption pending native flush API verification. The weak Windows profile
allows recent names to be lost even after a successful directory flush.
Recovery may block and report this limit when it lacks evidence that the
required names survived.

## Crash simulation

`SimTree` exposes mutations immediately and records name changes in a single
journal in call order across all directories. After a crash, a prefix of that
journal survives. On Linux, a successful directory flush confirms the latest
change to that directory's entries and every earlier journal entry. A rename
is a single entry affecting both parent directories. The weak Windows profile
allows any prefix from the durable starting image, regardless of directory
flushes. Filesystems that reorder name changes without a journal, such as FAT
and exFAT, are outside this model.

Both profiles replay file contents, length and permissions through each file's
last successful flush in call order. Later effects on that file may survive in
any order or be lost, and writes can survive as byte ranges. Crash replay
resets simulated modification times to zero.

Enumeration pairs every allowed name prefix with the file outcomes at each
mutating call. It visits all interior interruption points for writes of up
to 16 bytes. Longer writes use the first, last and a seeded interior
interruption point. When a write has at most 16 accepted bytes, replay
explores every surviving range. Larger accepted writes can be lost, survive
in full or survive as one sampled partial range.
Each case records the model version, seed, profile, call history, surviving
journal length, persisted effects and visible tree. Restarting a case gives
recovery a fresh tree with that durable state. The trace includes injected
calls, even when the fault wrapper returns an error before invoking the backend.
