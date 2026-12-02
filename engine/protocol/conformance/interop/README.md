<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Binary and ProtoJSON interoperability

This private workspace package exercises the checked-in buffa and protobuf-es
outputs. It is a test tool. It does not implement signing, ticket issuance or
security validation in TypeScript. Web UI DTOs continue to use the server's
ts-rs bridge. The independent reference reader has its own imports, runner and
corpus checks; this package never imports it.

In the prepared build container, from the repository root:

```sh
pnpm install --frozen-lockfile --ignore-scripts \
  --filter "{./engine/protocol/ts}..." \
  --filter "{./engine/protocol/conformance/interop}..." --fail-if-no-match
pnpm -C engine/protocol/ts run build
pnpm -C engine/protocol/conformance/interop run typecheck
pnpm -C engine/protocol/conformance/interop run build
pnpm -C engine/protocol/conformance/interop run test
```

The test runner builds the protocol crate's `protocol-interop` example with
`--locked --offline`. It records Cargo's reported executable in the ignored
`dist/peer.json`, supporting custom Cargo target directories. All Rust
libraries and dev dependencies already belong to that crate. The example
has `test = false` and adds no Rust test-harness cases or dependency edges.

The suite defines 44 Node tests:

- 16 matrix tests cover each writer and reader combination (Rust→Rust,
  Rust→TS, TS→Rust, TS→TS), each save codec and each receiver codec.
  Each test covers 32 fixtures, for 512 fixture routes. The reader receives
  the writer's original artifact and performs the codec conversion for
  mixed routes. Each reader also checks copies of general artifacts with
  hand-built unknown fields.
- 17 shared-corpus tests: all 3,625 cases in the indexed `profile-*`,
  `diagnostic-profile` and `large-limits` shards, with fixed staged outcomes
  and diagnostics.
- Four tests cover duplicate rejection, enum filtering and preservation,
  generated representations, and typed ErrorInfo in a Connect wrapper.
- Seven corpus tests check acceptance, repeated field order and preservation,
  duplicate JSON keys, and invalid timestamp, Base64, integer and scalar output.

Fixtures cover uint64 maximum, values above 2^53, empty/nonempty bytes,
Timestamp minimum and maximum with nanoseconds and a pre-epoch fraction,
message absence and present defaults, every event oneof member, maps and
unknown enum numbers. The enum test combines each enum policy with an
unknown optional field in both codecs. The raw corpus covers unknown fields and
enum names/numbers, duplicate singulars, split submessages, repeated/packed
segments sharing budgets, oneof conflicts including null, duplicate logical
map keys, escaped JSON duplicates/aliases, wrong wire types and malformed
unknown fields. No raw input is rebuilt with a normal serializer.

The peer invokes the public protected Rust reader on the original input.
For raw corpus scans it checks the projection before decoding. The protected
TypeScript read uses the projection's binary view, which contains known
fields with the profile's enum rules. Rejected inputs expose no view.
The matrix also exercises the ordinary protobuf-es codec on the accepted
serialized artifact. The duplicate fixtures compare decoder calls with a
valid control in both protected readers. A Rust unit test observes the actual
ErrorInfo decoding entry point and checks that later wrapper errors prevent
the call.

The 1,778 corpus cases explicitly classified as prechecks stop at that
substage, including the largest element-boundary probes; they do not allocate
millions of general message objects. The remaining 1,847 scan cases check
fixed projection semantics or rejection diagnostics. For every accepted
scan, Rust and TypeScript serializer values are checked before comparison
with the pinned semantics. Output checks cover UTC calendar dates and
fractional precision, padded Base64, exact integer tokens, and declared
value types. Case and decoder counts come from the pinned shards.

General message comparisons use parsed ProtoJSON semantics; object/map key
order is immaterial, while list order, presence, bytes, enum values and
integer decimal strings matter. The five fixed golden signed envelopes and
their five fixed payloads from `signed-inputs.json` are compared byte for byte
at binary emission and again after decoding. Envelope payloads, key identifiers
and signatures remain opaque. Separate payload fixtures check the exact serializer
output. This suite never verifies a signature over reserialized payloads.
Projections are decode views and never replace original signature or
identity bytes.

All npm edges are pinned in the manifest. The root pnpm lock records the
interop importer and its workspace link to the protocol package. CI uses
the frozen installation and checks the installed licence graph. No new
registry package versions or Rust dependency edges are required.
