The final browser contract is generated from the Rust application registry with
`cargo xtask api-routes`. It owns `generated/routes.ts`, `generated/inventory.json`
and `generated/index.ts`. DTO declarations come only from `shapes/`, written by
`cargo xtask api-types`. Both commands support `--check`, which fails on missing,
changed or stray output without writing repairs. Generate shapes before routes.

The final map includes every registered `/api/v1` route. HEAD capability derives
from GET. Supervisor probes and top-level authentication navigation are excluded
by the typed exclusion list in the Rust exporter. Exclusions also appear in the
inventory, with reasons. Answer variants describe each successful status; empty
204/304 responses differ from JSON null, binary and streaming bodies. Multipart
inputs use FormData, while their DTO roots describe the multipart fields.

`transition/` retains the Nitro-derived map, client, request helpers, upload types
and UI aliases. Its generator and semantic comparison live in
`tools/web-api/transition/`. The transition composable is
`composables/transition-request.ts`; it keeps the existing `$apiFetch` name and
behavior. UI imports, SPA middleware matching and inherited-route reconciliation
use this map until their consumers migrate. There is no lookup fallback or union
between the maps.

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
rejects unsupported API aliases, requires the adapters to exist and forbids
imports across API namespaces. Only ApplicationLogo and the default layout may
consume the final API; neither may import the transition API. Auto-imported fetch
calls obey the same allowlist. Shared error handling, the error catalog, decimal
helpers, request fingerprints and the browser transport are neutral modules.
The transport preserves transition normalization through its existing entry
point and exposes a separate registry entry point without normalization.

CI strictly compiles every generated module, every DTO and the actual final
client, request helpers and composable with no emit. Negative type fixtures
exercise the wrapper and the checker itself. Nuxt's strict typecheck covers the
complete Vue consumers and templates; the separate UI check retains its empty
server tree. The Nitro comparison checks server information against the registry
DTO in both directions before the final consumers use that handler.
