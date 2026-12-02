The final browser contract is generated from the Rust application registry with
`cargo xtask api-routes`. It owns `generated/routes.ts`, `generated/inventory.json`,
`generated/sockets.ts` and `generated/index.ts`. DTO declarations come from
`shapes/`, written by `cargo xtask api-types`. Both commands support `--check`, which fails on missing,
changed or stray output without writing repairs. Generate shapes before routes.

The final map includes every registered `/api/v1` route. HEAD capability derives
from GET. Supervisor probes and top-level authentication navigation are excluded
by the typed exclusion list in the Rust exporter. Exclusions also appear in the
inventory, with reasons. Answer variants describe each successful status; empty
204/304 responses differ from JSON null, binary and streaming bodies. Multipart
inputs use FormData, while their DTO roots describe the multipart fields.
`registryMultipart(key, fields)` checks those fields against the route descriptor
before encoding them. The `files` array supplies arbitrary field names and keeps
duplicate names and wire order; it never becomes a literal `files` part.

Nitro's SPA middleware matches the registry's HTTP and WebSocket templates in
brace syntax. Its backend route inventory supplies the remaining Nitro handlers.
CI checks each inventory entry against the Nitro filesystem and Nuxt redirect
rules. The Rust route reconciliation test checks every inherited path against a
registration or an explicit classification.

The registry wrapper is `composables/request.ts`, exporting `$registryFetch`:

```ts
const answer = await $registryFetch("GET /api/v1");
// { status: 200; kind: "json"; headers: ...; body: ServerInfo }
const object = await $registryFetch("GET /api/v1/object/{id}", {
  params: { id: "sample" },
});
if (object.status === 200) object.body.slice(); // Blob
// The 304 answer has kind "empty" and no body.
```

Query fields retain their declared wire representation: repeated keys accept
arrays and CSV fields accept comma-separated strings. JSON bodies use DTOs;
forms use their declared fields; multipart uses FormData; binary uploads accept
Blob or ArrayBuffer-backed Uint8Array. The wrapper owns method, content type and
response decoding. It rejects undeclared statuses and incompatible encodings.
Declared headers remain available, with null for absent or browser-hidden values.
Streams remain ReadableStream values; binary answers use Blob. Registry requests
are never shared. Redirects use manual fetch; browsers hide these as opaque
responses, which are rejected. Authentication navigation must use browser
navigation instead of inspecting redirects through fetch.

`node tools/web-api/check-boundaries.mjs` checks source imports throughout the UI
and server directories. It resolves `~/`, `@/`, `~~/`, `@@/` and `#shared/`,
rejects unsupported API aliases and requires the registry adapters. Each area
owns its manifest in `tools/web-api/consumers/`. The `area` must match the
filename stem, and `consumers` must contain exact repository-relative UI
source paths. Entries must exist. Duplicates, traversal, glob paths and unknown
manifest fields fail validation. Auto-imported calls obey the same manifests.

Use `failureText(error, fallback)` for caught request errors and
`failureStatus(error)` for HTTP recovery decisions. Both accept unknown errors
without an ofetch class. Only validated catalog bodies supply user-facing text;
foreign responses supply a status and a validated request id. The upload modal
uses this presentation and emits a game payload only for its 200 answer.

Use `formatCount` and `formatByteSize` for decimal-string integers, `sumU64` /
`sumI64` and `subtractU64` / `subtractI64` for exact derived values, and
`percentage` for bounded numeric display values. Arithmetic stays in bigint;
totals may exceed a wire integer.
`formatBytes` also accepts decimal strings and bigint while retaining its legacy
number behavior for consumers that have not migrated. These helpers cannot
repair a backend value that was already rounded before JSON serialization.

Runtime arrays, including `authProviderValues` and `mfaMethodValues`, come from
the same Rust variant lists as serde and ts-rs. Generated exhaustiveness proofs
and equality tests reject additions and removals that leave an array stale.

CI strictly compiles every generated module, every DTO and the actual final
client, request helpers, number/multipart/upload helpers and composable with no
emit. Negative type fixtures exercise the wrapper and the checker itself.
Compiler-host overlays mutate multipart descriptors and enum unions, require
diagnostics in their named consumers, and recheck the original contracts without
changing files. HTTP tests use the actual wrapper and a node:http peer; the
signed-integer case substitutes an explicit test-only route descriptor because
no production routed DTO contains a signed 64-bit field. Settings tests preserve
absent sections and null or non-null logos; JSON-valued source options exercise
all three states of the same property in both directions. Nuxt's strict typecheck
covers the complete Vue consumers and templates. The separate UI check runs
with an empty server tree.

The backend-only `node tools/web-api/check-nitro.mjs` check compares inferred
Nitro callback return values with the final registry DTOs, including socket JSON
payloads. It compares each JSON field, its presence and its wire value domain.
Compiler-only copies infer annotated handlers from their bodies. Real handler
tests check H3 status, headers and body for the OIDC redirect, emoji SVG,
conditional object download and anonymous token lookup. Socket tests capture the
frames sent by the handlers. Every registered socket requires a payload check.

`GET /api/v1/client/auth` retains a narrow compatibility limit for its
capabilities. The Nitro declaration has three optional object configurations.
The registry admits JSON values and an optional `trackPlaytime` configuration.
The checker pins each shape independently and reports this difference.

The inventory records the desktop handlers awaiting Connect contracts, the
desktop pairing socket, the explicit object HEAD handler, the extra methods on
the inherited superlevel handler and top-level authentication navigation.
