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
