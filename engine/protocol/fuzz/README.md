<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Protocol fuzzing

`impluvium-protocol-fuzz` runs bounded, reproducible fuzzing against the
protocol crate's own parsers and validators, and compares the protected Rust
input with the independent reference reader on saved inputs. Targets call only
functions of this repository's crates, in process. The package is private and
is never part of a product build; it is a workspace member (one lock, no second
workspace) but not a default member, so nothing builds it unless selected with
`-p impluvium-protocol-fuzz`. It needs the pinned stable toolchain only: the
driver is plain Rust with no sanitizer, no nightly feature and no dependency
beyond the protocol crate, `buffa`, `serde_json` and `hex`, all already in the
lock.

## What is fuzzed

| Target | Input | Calls | Invariants beyond "no panic, bounded time and memory" |
|---|---|---|---|
| `precheck_binary`, `precheck_json` | wire bytes or JSON of any message | `scan_*`, `project_*` | deterministic; scan and projection agree; an oversized input is refused by size first |
| `typed_binary`, `typed_json` | wire bytes or JSON | `decode_binary`, `decode_json` for 27 message kinds | the typed decoder rejects exactly what the pre-check rejects, with the same reason, and accepts what it accepts |
| `api_fields` | wire bytes or JSON | `api::precheck_fields`, depot endpoint and error detail decoders | field pre-check accepts only what the raw pre-check accepts |
| `connect_json` | JSON | error body, document scan, discovery | deterministic |
| `envelope_authenticate` | a signed envelope, any payload type | `authenticate`, `pae` | an authenticated payload lies inside the input and within its limit; the signing input follows its length formula |
| `signed_roundtrip` | a payload | sign, `authenticate`, `manifest::verify` | a validly signed payload always authenticates unchanged; a signed manifest verifies exactly like its bare payload |
| `payload_validators` | a payload | manifest, descriptor, ticket and proof payload decoders | deterministic; revalidating a decoded manifest repeats its result |
| `text_validators` | text | path, symlink, Windows component, collision key, user code | deterministic |

Wrong wire types, repeated singular fields, split messages, `oneof` conflicts,
`snake_case`/`camelCase` alias pairs, map duplicates, truncated and trailing
bytes, unknown extensions and boundary lengths come from two places: the seed
corpus and the mutators. The mutators work on bytes and, for wire input, on
whole fields (duplicate, drop, swap, wrong wire type, a generated field
appended); for JSON they insert members under either spelling of a field name.
A schema-driven generator (`generate.rs`) produces mostly well-shaped inputs
with deliberate defects.

## Seeds, budgets and reproducibility

The seed corpus is read at run time from `../testdata` (the checked-in vector
and negative corpus: profile, behaviour, signed and diagnostic groups), so it
cannot drift from it. Inputs that the corpus gives only as recipes (very large
or repetitive bodies) are skipped; inputs above 64 KiB are skipped. Synthetic
seeds (every message empty, a signed empty envelope per payload type, path-like
text) and the saved cases under `regressions/` complete it.

A run executes every seed unchanged, then a fixed number of mutated inputs per
target. Each mutated execution draws only from `(seed, target, iteration)`
(SplitMix64, no platform input), so any single execution can be replayed:
`fuzz-run run --target NAME --seed S --start I --iterations 1 --no-seeds`. The default
seed is fixed in the source; the long run records the seed it used.

Budgets, all enforced by the driver after each execution and reported as findings when exceeded:
input size (64 KiB), time per execution, resident memory, and wall-clock time
per target (reaching it ends the run without a finding). Every execution runs on a
worker thread that the driver waits for at most the per-execution limit, so a
call that never returns is reported as a finding and abandoned (the run then
ends), in runs and in replay alike. A budget finding's case file records the
limits it exceeded (`max_exec_ms`, `max_rss_mib`) and replay enforces them.
`--journal FILE` writes the active case as a case file
before every execution, and the long workflow wraps the run in a hard `timeout`
and an address-space limit, so a hang leaves its case behind. The memory check
runs after every execution and in the regression replay. Signing is the expensive step, so `signed_roundtrip`
takes a tenth of the iterations.

Toolchain pin: the stable toolchain of the repository's `rust-toolchain.toml`.
No fuzzing engine is pinned because none is used. Coverage-guided fuzzing with
libFuzzer would need a nightly toolchain, a sanitizer and a separate manifest
outside the lock; it can be added later as a second front end that calls the
same target functions in `src/targets.rs`.

## Commands

```sh
cargo test --locked --offline -p impluvium-protocol-fuzz
cargo run --locked --release -p impluvium-protocol-fuzz --bin fuzz-run -- list
cargo run --locked --release -p impluvium-protocol-fuzz --bin fuzz-run -- run \
  --seed 7 --iterations 100000 --findings /work/fuzz/findings
cargo run --locked --release -p impluvium-protocol-fuzz --bin fuzz-run -- replay \
  engine/protocol/fuzz/regressions/*.case
```

Exit status: 0 without findings, 1 with findings, 2 for a usage or input error.

## Blocking checks

The `cargo test` run above is part of the blocking CI. It contains the start
run (every target, the whole seed corpus and 1,500 mutated inputs under a fixed
seed and the default budgets) and the regression replay. The Node self-tests of
the differential tools run beside it.

## Findings become regression cases

A finding is written as a small case file (`--findings DIRECTORY`):

```text
target: precheck_binary
input: binary
kind: Envelope
variant: 0
hex: 0a01610a0162
```

A case file may add an `expect:` line (`accept` or `reject REASON [FIELD]`) for
the pre-check, envelope and path targets; the replay then also asserts that
decision, so a regression that starts accepting a bad input fails. To close a
finding, fix the defect and move the case file into `regressions/`. `tests/fuzz_regressions.rs` replays every file there, so the
case stays closed. Case files are named for their target, stay small, and
contain no secrets or private data (inputs come from the checked-in corpus and
the generators only).

## Differential check against the reference reader

The protected Rust input and the independent TypeScript reference reader
(`../conformance/reference`) must give the same decision on the same bytes:
accept or reject, reason, field and the semantic result. Both read saved
inputs, so a disagreement can be replayed without the generator:

```sh
fuzz-run export DIRECTORY --seed S --mutated N   # seeds and N mutated inputs per class
diff-dump DIRECTORY > rust-decisions.jsonl       # protected Rust input
node differential/reference-decisions.mjs DIRECTORY > reference-decisions.jsonl   # Node 24
node differential/compare-decisions.mjs rust-decisions.jsonl reference-decisions.jsonl \
  --known differential/known-differences.json
```

Layout of saved inputs: `binary/<Message>/<digest>.bin`,
`json/<Message>/<digest>.bin`, `envelope/<payload type>/<digest>.bin`
(payload types `manifest`, `descriptor`, `ticket`, `session`, `pairing`).
Stages: `binary` and `json` compare the raw profile and the projected field
values; `envelope` compares authentication under the fixed synthetic keys
(`differential/keys.json`, seeds only, both sides derive the public keys) and
the payload's raw profile; `document` compares full manifest verification
(base profile) including the number of warnings. Inputs above 64 KiB are
skipped by both sides, and a decision marked `skipped` is counted, not
compared (a manifest is skipped by the reference side only when its validation reaches
the BLAKE3 hash and the reference's own dependency is not installed). An unreadable input directory is an error and a comparison of zero decisions
fails. A reference reader that throws anything
but a rejection shows up as a `crash` difference.

`differential/known-differences.json` lists disagreements accepted on purpose;
it is empty. The differential run is not part of the blocking CI (the short
blocking run is Rust only); the optional workflow `fuzz.yml` runs it with the
longer fuzz run.

## Optional long run

`.gitea/workflows/fuzz.yml` runs weekly and by hand, never on pushes or pull
requests. Job `fuzz` builds in release mode, runs every target with the given
iteration count (address space capped), exports saved inputs and the Rust
decisions. Job `differential` runs the reference reader and the comparison on
the same files. Findings, saved inputs, decisions and the comparison are kept
as artifacts for 14 days. Neither job blocks anything.
