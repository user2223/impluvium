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

## Manifest builder command

The `impluvium-manifest` binary builds an unsigned manifest and its locator
on Linux. `impluvium-manifest --version` prints one line containing the
executable name, semantic version, and supported manifest formats.

```sh
impluvium-manifest --root base --layer update --input version.json \
  --out version.manifest --locator version.locator --format v3 \
  --concurrency 4 --progress ndjson
```

| Option | Value |
| --- | --- |
| `--root` | Required base source directory. |
| `--layer` | Optional source directory. Repeat in order from oldest to newest. The base and layers together may have up to 4,096 roots. |
| `--input` | Required path to the versioned JSON input description, a regular file up to 32 MiB. |
| `--out` | Required new path for the unsigned manifest payload. Its parent directory must exist. |
| `--locator` | Required distinct new path for the locator. Its parent directory must exist. |
| `--format` | Required format identifier, `v3`. |
| `--concurrency` | Maximum number of concurrent file workers, from 1 through 32. The default is 1. |
| `--progress` | Optional progress format, `ndjson`. NDJSON is also the default. |

Version 1 of the input description requires the stable game and version UUIDs,
a Unix timestamp with integer seconds and nanoseconds, and one rule record per
root. The base has index 0. Selection and deletion follow the
[ordered layer rules](#ordered-layers). An omitted or null `select` selects
the whole layer. An omitted `delete` is an empty deletion list.

```json
{
  "version": 1,
  "game_id": "11111111-1111-1111-1111-111111111111",
  "version_id": "22222222-2222-2222-2222-222222222222",
  "created_at": {"seconds": 1767225600, "nanos": 0},
  "layers": [
    {"root_index": 0},
    {"root_index": 1, "select": ["bin/game"], "delete": ["bin/legacy"]}
  ]
}
```

The command rejects non-directory roots, including archives, regular files,
and root symlinks. Archive files inside a directory are ordinary file
contents. The command uses the base manifest profile. Physical roots and
source stat data stay out of the unsigned manifest.

The command checks regular files in every inventoried layer, including entries
that selection or deletion will exclude. It rejects the following inputs.

- A file named `instance.key` in any directory, regardless of letter case.
- An exact PEM begin line within the first 64 KiB. The label must contain
  `PRIVATE KEY` and consist of uppercase ASCII words separated by single spaces.
  LF, CR, and CRLF line endings are accepted.
- An unencrypted PKCS#8 DER Ed25519 private key with the standard 16-byte
  header and a total length of 48 bytes.

A raw 32-byte seed stored under another name cannot be recognised and is
treated as ordinary file content.

### Progress and results

Each stdout record is one UTF-8 JSON object followed by a newline.

| `type` | Fields |
| --- | --- |
| `progress` | `phase` is `building` while the source build starts and `publishing` before output staging starts. |
| `done` | `sha256` is the lowercase hexadecimal SHA-256 of the unsigned payload. `summary` contains `fileCount` (regular files), `totalSize` (bytes of regular-file content), and `chunkCount` (unique chunks). |
| `error` | `code` is a machine-readable reason. `message` is a bounded diagnostic. A closed pipe prevents this record. If stdout stays full, cancellation may exit without sending it. |

| Exit code | Result |
| --- | --- |
| 0 | Build completed with a `done` event, or the version query succeeded. |
| 1 | Build, output, or stdout failure (`build_failed`, `output_failed`, or `stdout_failed` when reporting is available). |
| 2 | Invalid options or input description (`invalid_options` or `invalid_description`). |
| 3 | Missing base, layer, input description, or selected entry (`missing_input`). |
| 4 | Stdout reader closed the pipe. |
| 5 | A source root was rejected as a non-directory (`invalid_root`). |
| 6 | A recognisable private key was found in a source (`private_key`). |
| 130 | SIGINT requested cancellation (`cancelled`). |
| 143 | SIGTERM requested cancellation (`cancelled`). |

SIGINT and SIGTERM cancel within five seconds unless the kernel holds
uninterruptible I/O. The command polls stdout before each write and gives
up on reporting if the reader stalls during cancellation. The command
discards staged files and rolls back any publication still in progress.
A pair that has already been fully published and synchronized can remain,
including if the stdout reader closed before receiving `done`.

### Publication and recovery

The caller supplies a dedicated pair of output names in directories it
controls. Before staging, the command checks that both names are vacant.
It writes both outputs to temporary files in their destination directories
and syncs both files. It publishes the locator with a no-replace rename and
syncs its parent directory. It then publishes the manifest with a separate
no-replace rename and syncs its parent directory before emitting `done` and
exiting 0.

The presence of the manifest at `--out` means its locator was published
first and is complete. A crash between renames can leave the locator and
temporary files without a manifest. For disk recovery, require the manifest,
hash its exact bytes, and pass that ID to `Locator::decode`. The ID check
verifies the locator binding. When running the command, require both a
complete `done` record and exit 0.

If publication fails after the locator rename, the command checks the
identity of any output it removes. If the manifest was published, the
command confirms its removal and syncs its parent before removing the
locator. Retry with fresh output names or remove failed outputs from the
caller's staging area.
