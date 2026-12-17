<!--
SPDX-FileCopyrightText: 2026 the impluvium contributors
SPDX-License-Identifier: 0BSD
-->

# Local state formats

Local state is uncompressed. JSON metadata files contain a numeric `format`
and a `data` value. The current format is `1`. Readers bound the input before
decoding, reject incomplete records and validate the binding to the file's
purpose. Writers read and validate an existing file before replacing it.
Unknown versions and unreadable records remain byte-identical.

Integers with a 64-bit or 128-bit range use unsigned decimal strings. The
canonical representation has digits only, with no leading zero except for
`"0"`. A digest is 64 lowercase hexadecimal digits. Metadata identifiers
have 1 to 128 lowercase ASCII letters, digits or hyphens and must be portable
entry names. Signed game and version identifiers use the protocol's UUID
validation. Relative paths are UTF-8 paths in the protocol's base profile.
Backends check the native names and identify the opened objects.

| Location | Data in format 1 | Maximum size |
| --- | --- | --- |
| Library `.impluvium/library.json` | `library_id` and `root_probe` with case sensitivity, optional timestamp resolution in nanoseconds, symlink support and OS-specific mount data. | 64 KiB |
| Library `.impluvium/epoch` | Counter as a decimal string, starting at `"0"`. | 128 bytes |
| Library `.impluvium/change.json` | `binding` with instance, game and publication step, and `before` with the epoch observed at marker creation. A bootstrap step binds the operation and attempt. An installation step binds the generation, status, and target name directly under the library root. Its `installation_digest` is the SHA-256 digest of the serialized installation record without the format wrapper. | 64 KiB |
| Library `.impluvium/bootstrap/<operation>.json` | Library ID, operation and attempt, source name within the same bootstrap directory, destination name, installation binding and phase. The `prepared` and `moved` phases carry a directory identity. The initial phase is `reserved`. | 64 KiB |
| Library `.impluvium/descriptors/<instance>/<game>/<version>/high-water.json` | Release key, manifest ID, descriptor revision, descriptor envelope digest and payload digest. | 64 KiB |
| Game `.impluvium/install.json` | Installation binding, content status and optional bootstrap operation and attempt. The binding includes instance, game, version, manifest ID, generation, descriptor revision and descriptor envelope digest. | 64 KiB |
| Game `.impluvium/preserve/<attempt>.json` | Regular target path, generation, attempt, predecessor and phase. The save phases bind the rest path and original object identity. The `bound` phase records the new object identity. | 64 KiB |
| Game `.impluvium/preserve/heads/<path_digest>.json` | Target path, generation and exactly one active attempt. The name is the SHA-256 digest of the target's relative UTF-8 path. | 64 KiB |
| `config.json` | Download settings. The default is four concurrent requests and a 256 MiB buffer. Both settings are positive 32-bit integers. | 64 KiB |

The installation statuses are `installing`, `ready`, `setup_pending`,
`setup_failed`, `applying`, `removing` and `broken`. The installation record
and config contain no credentials. Platform data uses an `os` tag. The Linux
root probe records a mount ID and file system magic value. Object identity
records carry `volume` and `object` as decimal strings. Validate these
against held objects before acting on recovery evidence.

A preserve intent starts in `save_pending` or `create_armed`. A confirmed
save changes `save_pending` to `saved` with the same rest binding. A confirmed
creation changes `create_armed` to `bound`. A new attempt names its predecessor
and may become active after the intent and its parent directory are
synchronized. A reader checks the full path and generation against both the
head and its referenced intent. A retained predecessor or an unreferenced
intent supplies evidence for the responsible writer. File moves and creation
require the separate installation and recovery protocol.

## Signed envelopes

The game stores the original signed bytes in `.impluvium/manifest` and
`.impluvium/descriptors/<digest>.envelope`. The library also stores original
descriptor envelopes at each release under the same digest-based filename.
The existing protocol parser sets the envelope limits and verifies signatures,
payloads and context. The manifest ID hashes the original manifest payload.
The local envelope digest hashes the whole received envelope. The descriptor
payload digest identifies the signed content at a revision across envelopes
with different signatures.

Under the library lock, acceptance checks both the caller's known state and
the local high-water mark. A marker from another game defers acceptance
before any descriptor directories or files are created. A lower revision,
same-revision payload change or manifest binding change fails. The accepted
envelope and its parent are synchronized before the atomically replaced
high-water mark. An envelope left behind by an interrupted update cannot
raise the floor on its own.

A generation uses the descriptor revision and digest recorded in
`install.json`. A newer accepted revision is available for a later explicit
adoption. Resuming a generation requires its original bound envelope, digest,
manifest binding and revision. The resume check authenticates that snapshot
independently of the network revision floor.

## Baseline

The uncompressed game `.impluvium/baseline` is a stream of UTF-8 JSON records,
each terminated by LF. The first object contains `format` and
`manifest_envelope_digest`. Each subsequent `entry` object records a relative
path, optional low nine Unix mode bits, source version and file kind. File
entries carry a decimal size, hash algorithm and digest. Directory entries
carry no content data. A symlink entry records its relative target.

Files are sorted strictly by UTF-8 path bytes. A final `complete` object
contains the decimal entry count and SHA-256 over the exact header and entry
lines, including their line endings. The footer has its own LF. A reader may
visit entries provisionally and confirms the index only on matching the
expected envelope digest, count, footer digest and EOF. The limits are
64 KiB per line, 2,000,000 entries and 32 GiB per stream. The writer streams
into a new file and publishes it only after writing the footer and
synchronizing the file.

If publication fails or is cancelled before the move, the store removes a
staging name only while it still refers to the staged file.

## Library publication

The configuration lock is released after reading a snapshot. A writer holds
the game lock before the short library lock. Initializing a library uses the
library lock alone. The epoch is durably initialized before the winning
library ID is published. A competing initializer retries a busy lock outside
the lock and reads the confirmed ID. Readers check for interruption under the
library lock and leave an open marker and epoch untouched.

A publisher validates the current state and confirms its change marker before
invoking the publication step. An unrelated marker defers publication and
remains byte-identical. Recovery of a matching marker holds the game and
library locks, rechecks identities and state, and repeats missing
synchronization. After the publication's barriers, the writer confirms
`before + 1` with checked arithmetic, removes the marker and synchronizes its
parent. If recovery already observes `before + 1`, it repeats the epoch
barriers without advancing again. A bootstrap target conflict can clear only
its matching marker, with an unchanged epoch, when the writer proves that
this attempt published nothing.

For an installation publication or recovery, the library checks for
conflicting owners before writing the record at the bound target. Native
lookup of the target identifies its directory. Before opening the marker,
the library checks for an existing game control directory, the cached
envelope matching the verified descriptor, and unchanged bootstrap
provenance. Recovery repeats these checks and checks the supplied record
against the marker's digest.
After the write, the bound target must contain the sole installation record
for that instance and game, with the published generation. Otherwise the
writer preserves the marker and epoch. Conflicts caused by writes outside
the API require manual repair. An installation change record that lacks a
target, status, or record digest stays in place and blocks publication.

See [first-install planning and bootstrap](install.md) for the phase
transitions, recovery and leftover reporting.

All state I/O uses held tree handles. Publication requires trusted control
directory access and checked atomic replacement for existing records. On
Linux, `RealTree::open_control_dir` opens the metadata directory and
`Tree::replace_file` checks the staged and destination bindings. The publisher
synchronizes the staged file and its parent. Moves between directories
synchronize both parents, with any new directory hierarchy synchronized
from inside out ahead of the move. See the platform assumptions in
[the filesystem contract](filesystem.md).

## Steam map fixture

`steam-map.json` uses the JSON format 1 wrapper and has a 64 KiB limit.
Each mapping in `data.entries` contains an instance ID, game ID, an OS-tagged
platform with installation type, and nullable unsigned 32-bit `app_id` and
`shortcut_id` fields. Exactly one ID is set per mapping. The fixtures show a
Linux Flatpak app mapping and a Windows native shortcut mapping. Runtime
Steam integration is outside this format contract.
