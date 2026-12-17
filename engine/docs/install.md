# First-install planning and bootstrap

The planner takes a verified manifest, its verified release descriptor, the
installation generation and the target platform. It binds the release,
manifest ID and descriptor snapshot to the generation. The plan includes
regular files, symlinks, explicit empty directories and implicit parent
directories in path order. Windows installation rejects symlink entries.
The planner resolves symlink targets lexically from the link's parent and
rejects targets with a protected component.
The root probe supplies the symlink and case-sensitivity checks for the
installation filesystem.

The space estimate includes payload bytes, an allowance of 4 KiB per planned
entry, fixed control metadata, one manifest envelope and two descriptor
envelopes. The reserve is the greater of 256 MiB or one percent of those
remaining writes. Any credit for existing payload requires confirmed ownership.
All bootstrap space checks use zero payload credit. After reservation,
the check budgets only the remaining metadata writes.

For a new operation, run the preflight against the library root and probe,
then acquire the exclusive game writer. Bootstrap rereads the intent, open
marker and library snapshot under the short library lock and repeats the
preflight for a new reservation. An installation or retained intent for the
same instance and game blocks another operation even at a vacant target.
The descriptor admission compares the incoming snapshot against both the
caller's known state and the locked local high-water record. A resumed
operation uses its original verified manifest
and descriptor bytes. A newer accepted descriptor remains pending for that
installation.

Reservations, resume, and both publication steps check ownership under the
game and library locks. A retained intent and an installed game represent
the same owner only when the installed directory matches the intent's
target and identity. An installation publication also checks the generation
in the installed record.

Supply the installation record and its `VerifiedDescriptor` to
`GameWriter::try_publish_installation`. Prepare the directory and its control
metadata through bootstrap first. Before opening the marker, the library
checks the cached descriptor against the verified descriptor and requires
the record to preserve the published bootstrap provenance. A first record
at the target has no provenance from this API. Target names whose collision
key begins with the `.impluvium` collision key are reserved. The library
matches the installation target by the directory identity from native lookup.

Use `try_recover_installation` with the original binding, record, and verified
descriptor after an interruption. After writing the record, the library checks
for a sole owner before it advances the epoch or clears the change marker.
A duplicate created through a direct filesystem write leaves both records
and the marker in place and requires manual repair.

## Publication

A durable `reserved` intent selects an unused name in the library's
`.impluvium/bootstrap` directory. Only then can bootstrap exclusively create
the staged game directory. It stores the verified original envelopes and
writes `install.json` with `installing` and the operation and attempt IDs.
It confirms the files, the inner directories, the staged game directory and
the staging parent. The `prepared` intent then durably binds the held
directory identity.

Under the game and library locks, the publisher durably opens a matching
`change.json` and moves the bound directory to a vacant name immediately under
the library root. The move is atomic and non-replacing. The staged game
directory holds only bootstrap metadata at the time of the move. Bootstrap
then confirms the destination and source parents, checks the destination
identity and installation marker, and durably records `moved`. The library
protocol confirms the epoch increment, removes the change marker and confirms
its parent. The returned directory and the held game writer are the starting
point for payload work.

## Recovery

Source means the staged directory named in the intent. Target means the
destination named in the same intent. A matching installation marker binds the
release, generation, manifest, descriptor snapshot, operation and attempt.

| Intent and observed names | Recovery |
| --- | --- |
| `reserved`, both absent | Confirm the reservation and create that attempt's source exclusively. |
| `reserved`, source has the complete matching marker and target is absent | Check and confirm the stored documents and metadata, then bind the held source as `prepared`. |
| `reserved`, source has a missing or incomplete marker and target is absent | Report and preserve the source. Reserve a fresh attempt and stage separately. |
| `prepared`, matching source and absent target | Confirm the intent and required parents, then perform the bound move under the change marker. |
| `prepared`, source absent and target matches the identity and installation marker | Confirm both parents and publish `moved` through the library protocol. |
| `moved`, only the matching target exists | Resume with the existing binding after confirming any pending change marker and barriers. |
| `prepared`, matching change marker, unchanged bound source and provably foreign target | Where the platform proves the attempt published nothing, durably remove just the matching marker and report a target conflict. The source, target, intent and epoch are preserved. |
| Multiple retained intents claim the same instance and game | Report `game_already_owned` and preserve all claims, directories, and the change marker state. |
| Both names exist with ambiguous evidence, or an identity or binding has changed | Preserve the directories and any open change marker. Report a blocking error. |
| `prepared` or `moved`, both names absent, or an unreadable or invalid intent | Report a blocking error and preserve the available evidence. |

The bootstrap result reports retained staging directories by name. This
includes reserved sources with incomplete installation markers and
directories lacking a readable intent that references them. Discovery
reports these names even when a corrupt intent or an open marker blocks
recovery. Completed intents also remain in the control directory. A foreign
change marker defers publication. A recoverable conflict frees other games
to publish after the responsible writer confirms marker removal. An
ambiguous conflict keeps the marker open and publication deferred.

The implementation uses Linux's held-directory and no-replace semantics.
The conflict recovery relies on the filesystem's directory barriers and on
writers cooperating with the library and game locks. A platform with
weaker name durability can leave an ambiguous attempt blocked.

See [local formats](formats.md) and [the filesystem contract](filesystem.md).
