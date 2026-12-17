<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Builder inputs

The builder inventories one held source root at a time. It opens directories
through held parent handles without following symbolic links and lists entries
in ascending order by their root-relative UTF-8 path bytes. The inventory
includes directories and regular files. Each hardlink name is a separate file
entry.

The [protocol path rules](../protocol/spec/paths.md) apply to every entry.
The base profile rejects invalid UTF-8 and invalid relative paths. For Windows
targets the Windows profile also rejects invalid components and collisions,
including collisions between ancestor directories. The builder reads a
symlink's stored target as data. Non-UTF-8 targets, malformed targets and
targets that escape the root lexically are rejected. Windows publication
warns about symlinks, and Windows installation rejects them. Special file
types, including FIFOs, sockets and devices, are rejected.

The builder records object identity and modification time for the held root
and every entry. It rechecks directory snapshots through their handles after
listing and checks both the link and its parent around each symlink target
read. A detected change blocks the inventory. A source must report
modification times for the root and every entry.

The builder checks a listed file's identity, size and modification time
before and after reading it. The read must deliver exactly the listed size
and reach end of file. Consumers keep their output provisional until
`InputScan::finish` succeeds. This final pass resolves names again from the
held root, checks files and directories through opened handles, and rechecks
symlink targets. A change within one filesystem timestamp tick can go
undetected when the observed metadata stays the same.
Because every entry is confirmed unchanged since it was listed, a successful
inventory describes the source tree as it was when the final pass began;
later changes count as changes after the build.

Any rejection blocks the version. An inventory failure returns a bounded
report with root-relative paths, reasons and the count of additional
rejections. A failed inventory or read never yields a partial version.

## Unsigned manifest

`build_manifest` takes a source tree, a validation profile, stable version
metadata, and a positive worker count. It streams regular files through
`InputScan` and limits concurrent file reads to that count. Each worker uses a
read buffer and holds at most one 1 MiB chunking window. File bodies are
discarded as they are hashed. The builder assembles, validates, and encodes the
payload only after `InputScan::finish` verifies the source.

The builder hashes whole files and chunks with SHA-256. An empty file has the
SHA-256 hash of empty content and no chunk index. A nonempty file up to and
including 1 MiB gets one chunk whose ID equals its whole-file hash. Larger
files use FastCDC v2020 at normalization level 1 with a 64 KiB minimum,
256 KiB target average, and 1 MiB maximum. Chunks stay within file boundaries.
Consumers use the recorded chunk indexes and sizes to recover those boundaries.

The builder follows the [manifest producer rules](../protocol/spec/manifest.md#8-producer-rules-and-determinism).
It sorts entries by their original UTF-8 path bytes and records empty
directories. It sorts the deduplicated chunk table by raw ID bytes before
assigning file indexes, which remain in file order. The caller supplies
`created_at` as part of the stable version metadata. Given the same paths,
file contents, link targets, permission bits, and version metadata, traversal
order and worker count leave the manifest bytes and chunk IDs identical.

## Ordered layers

`build_layers` takes held source roots in order from oldest to newest. Root
index 0 is the base. The versioned `LayerInput` description has a `version`
of 1 and one `LayerRules` record for each root, in that same order. Each record
has a zero-based `root_index`, an optional `select` list, and a `delete` list.
A build accepts up to 4,096 roots and requires a base and a record for every
root. The caller opens the roots and binds the indexes to their physical
sources.

Selection and deletion use exact root-relative paths under the base path
rules. Duplicate paths within either list are errors. An absent selection
list selects the whole root. An empty selection list selects nothing. Each
selected path must exist in its root. Selecting a directory includes its
subtree. Selecting a nested entry includes its ancestor directories.

The builder adds and replaces selected entries before applying that layer's
deletions. Directories merge by path and newer entries provide the metadata
for matching paths. A deletion removes the named path and its entire
subtree, including additions from the current layer. Deleting a path that
is already absent has no effect. Replacing a directory with a file or
symlink, or replacing a file or symlink with a directory, is a conflict
unless a deletion covers the conflicting path. To keep the new type,
delete the old path in an earlier layer and add the replacement in a later
one. The assembled tree must also pass the selected manifest profile.

The builder inventories every root with the selected profile, including
unselected and shadowed entries, and reads each effective file from its
providing root. The manifest describes the complete effective tree. Root
indexes and source stat snapshots appear only in the locator. Both
outputs remain provisional until every root passes final inventory
verification.

## Locator version 1

The locator binds physical sources to one manifest by the SHA-256 ID of
the exact unsigned payload bytes. Consumers supply the expected manifest
ID when decoding and hold the source roots in their original order.
The caller uses its source catalog to bind each root index to the
corresponding physical layer and version.

The binary format uses little-endian integers. Records are contiguous and
the stream ends after the last chunk record.

| Section | Fields in order |
| --- | --- |
| Header | Eight bytes `IMPLLOC\0`, version `u32`, 32-byte manifest ID, root count `u32`, source count `u32`, chunk count `u32` |
| Source file | Root index `u32`, path byte length `u32`, size `u64`, modification time `i128`, then the UTF-8 path bytes |
| Chunk | 32-byte SHA-256 chunk ID, source index `u32`, byte offset `u64`, byte length `u32` |

Modification time is the inventory's exact signed nanosecond value since
the Unix epoch. Root and source indexes are zero-based. Sources are
effective regular files, including empty files, and their paths are
unique and sorted by original UTF-8 bytes. Chunks are unique and sorted
by raw ID bytes. Each chunk has one location. For shared chunks the
builder chooses the first source path in byte order and its earliest
occurrence in that file.

The decoder limits an encoded locator to 512 MiB, 4,096 roots, 2,000,000
sources, and 4,000,000 chunks. Source paths are limited to 4,096 bytes
and follow the base path rules. Chunk lengths range from 1 byte to 1 MiB
and each chunk span must fit within its source's recorded size. Invalid
indexes, unordered or duplicate records, truncated records, and trailing
bytes fail decoding.

Decoding checks the format, bounds, and expected manifest ID in the header.
Consumers pass trusted builder output and rely on the builder for coverage
of the manifest's chunk table.

`Locator::resolve` opens the source through `Tree` without following
symlinks. It checks the source size and exact modification time before
reading and rechecks the file and path after reading. Every returned
chunk matches the requested SHA-256 ID, even if a source directory moves
during resolution. A detected source change returns
`ResolveError::LibraryChanged`, which callers can map to `LIBRARY_CHANGED`.
