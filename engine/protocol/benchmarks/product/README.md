<!--
SPDX-FileCopyrightText: 2026 the impluvium contributors
SPDX-License-Identifier: 0BSD
-->

# Manifest verification benchmark

This benchmark exercises the binary manifest download acceptance path. The
Rust worker feeds 64 KiB file blocks through the client's bounded response
collector, then calls `CheckedBody::manifest`. Wall time covers reading the
blocks, collecting the input, scanning the envelope, verifying Ed25519,
checking and projecting the payload, decoding, validating the base manifest
profile and checking the ID over the original payload. The fixtures supply
pinned content trust and the requested ID before timing starts. TLS, HTTP
transport, chunk retrieval and installation are outside the measurement.
Linux `VmHWM` is each fresh worker's peak RSS from startup through its
verification batch, including the input buffer and any decode copies or
indexes.

## Reproduce a run

Use a 64-bit Linux machine with six available logical CPUs and the repository's
pinned Rust toolchain and Node version. Use a quiet physical machine or a
dedicated Linux guest with a quiet host. Prepare the locked dependencies ahead
of time as described in the [CI instructions](../../../../tools/ci/README.md),
then run offline from the final, clean source checkout. Keep sufficient disk
space for the build and about 2 GiB of generated envelopes, and enough memory
headroom for the worker to exceed the acceptance budget if necessary.

Select six logical CPUs using the machine's CPU affinity. The following uses
CPUs 0 through 5 as an example and writes a fresh output directory under the
ignored Cargo target tree.

```sh
bench=engine/protocol/benchmarks/product
mkdir -p target
taskset --cpu-list 0-5 node "$bench/run.mjs" target/manifest-measurement
```

The driver uses rustup to locate the pinned Cargo and rustc and performs a
locked, offline release build for the native target in a fresh build tree. It
uses its own compiler wrapper to record optimization, debug assertion and
incremental compilation settings. The driver forces `CARGO_INCREMENTAL=0`.
A final run requires matching release profiles and compiler invocations for
the example, client library and protocol library, with incremental compilation
disabled. Prepare the dependency cache in a Cargo home without a configuration
file. Cargo home or ancestor configuration, non-alias repository Cargo settings
and ambient build overrides, including any value of `CARGO_INCREMENTAL`, make
the run diagnostic. The report records
the configuration scope and digest, override names, source and executable
digests, tool versions, target, artifact profiles and features, CPU model and
flags, affinity and sibling topology, governor and maximum frequency where
exposed, kernel, RAM and visible cgroup v2 limits. The local `rustc.jsonl` log
contains raw compiler arguments and can contain local paths.

Each case runs five times in fresh processes. A read-through before each
repetition verifies the envelope digest and warms the file cache. Each worker
repeats verification until the batch spans at least 500 ms. It reports the
slowest individual verification, the batch peak RSS and counts of consecutive
identical verdicts. The driver checks that those counts account for every
iteration and that every verdict matches the fixture.

The driver samples Linux CPU counters three times at one-second intervals
before starting each worker. During verification the worker captures its own
start and finish counters, with checkpoints every 300 ms. The driver requires
the worker's timestamps to agree with the reported batch duration, allows up
to 2 ms for each boundary capture, and rejects sampling gaps over 550 ms. It
charges observed activity to the covered verification time. Each sample must
show at most 2% external activity both on the allowed CPUs and system-wide.
I/O wait and steal count as activity. Process reads bracket the system
counters so the calculation subtracts only verifier ticks observed inside
the sample. A sample normally requires 120 allowed-CPU ticks. A shorter
closing interval requires advancing counters and zero external activity on
its own. Missing or unusable accounting makes the run diagnostic.
For a qualified run the CPU affinity and available parallelism must both
report six CPUs, and the visible cgroup v2 hierarchy through its mounted root
must allow six CPUs' worth of time. The gate uses the monitoring scope Linux exposes and the
operator provides the quiet physical host.

The driver retains completed debug, busy, incomplete and partial runs with
`quality: "diagnostic"` and machine-readable reasons. `quality: "final"`
requires a complete clean release run with debug assertions disabled and
quiet, usable samples throughout. The separate `passed` field checks each
verdict and resource budget. Boundary cases annotated with `precheck` also
require the expected diagnostic directly from the wire scanner. This check
works on the raw envelope or authenticated manifest payload after CPU and RSS
sampling. Each budget uses the maximum over all five repetitions. A failed
check or a requested final run that cannot qualify
writes its report before exiting with status 1.

The generator smoke needs only Node's built-in modules. The short product
smoke uses the worker and produces a diagnostic report.

```sh
node --test "$bench/product.test.mjs"
node "$bench/models.mjs" target/manifest-fixtures smoke paths-at
node "$bench/run.mjs" target/manifest-smoke --case smoke --repetitions 1 --debug
```

`models.mjs` accepts case IDs from the table below and writes one signed
envelope per case and an `inputs.json` receipt with fixed shapes and SHA-256
digests. All inputs are generated locally from project-owned synthetic data.
Paths are sorted deterministically. Digest labels and sizes model references
without shipping file contents. The million-entry model uses four 4 KiB
chunks per entry and reuses the chunk table across files. Long paths in the
largest model use known path bytes to reach the payload boundary. The synthetic
Ed25519 seeds are public and are only for these fixtures. The `smoke` case
exercises optional unknown fields in 17 entries plus a small top-level flood.

## Measurement cases

| Case IDs | Intended check |
| --- | --- |
| `million` | 1,000,000 entries, 250,000 distinct chunks, 4,000,000 references. Accept within 5 s and 1 GiB peak RSS. |
| `largest` | 2,000,000 entries, 4,000,000 distinct chunks, 16,000,000 references and 536,870,912 payload bytes. Accept within 30 s and 3 GiB peak RSS. |
| `entries-over`, `chunks-over`, `references-over` | Reject one more than each element limit. The reference counter is shared across entries and packed and unpacked occurrences. |
| `payload-over`, `envelope-over` | Reject a payload one byte above 512 MiB and a complete body one byte above the envelope limit, respectively. |
| `paths-at`, `path-over`, `target-over`, `component-over` | Accept a path and symlink target of 4,096 bytes with 255-byte components. Reject a one-byte excess for each limit. |
| `chunk-min`, `chunk-zero`, `chunk-max`, `chunk-over` | Accept sizes of 1 and 16,777,216 bytes. Reject 0 and 16,777,217. |
| `features-at`, `features-over`, `feature-bytes-over` | Reach semantic feature rejection for 64 names of 128 bytes. Reject the 65th feature and a 129-byte name at the parser. |
| `metadata-at`, `metadata-over`, `signatures-at`, `signatures-over` | Accept 16 KiB of metadata and eight signature entries with one trusted key. Reject a one-byte or one-entry excess. |
| `signature-invalid`, `id-mismatch` | Reject an invalid signature before parsing a malformed payload. Reject an otherwise valid envelope when the requested ID differs. |
| `unknown-flood`, `unknown-malformed` | Accept eight million unknown top-level fields and one million nested extensions within 768 MiB peak RSS. Reject an invalid tag after eight million well-formed unknown fields. |

## Public data

`results/index.json` lists published measurements. For a qualified run,
publish the unmodified `result.json` as
`results/runs/YYYY-MM-DDTHHMMSSZ-REVISION.json` using the report's UTC start
time, and add its relative file path, full
`sourceRevision`, `resultSha256` and `passed` to the index. The report contains
the generator and result format versions, per-case fixture receipts,
measurement settings, build and machine metadata, per-repetition wall
nanoseconds, batch duration, iteration and verdict counts, RSS bytes, CPU
samples and observed wire-precheck verdicts. Keep the generated envelopes, build
tree and raw compiler log local. The receipt digests let another
operator check regenerated inputs before rerunning.

The [hash and chunk archive](../hashchunk/results/index.json) contains timings
for an earlier provisional schema. This measurement collection starts empty.
