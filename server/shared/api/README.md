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

`node tools/web-api/check-boundaries.mjs` rejects imports between the two contract
namespaces. Shared error handling, the error catalog and decimal helpers are
neutral modules. The transition composable and the existing browser transport
are explicit adapter points, allowed to use transition contracts and neutral
transport/session helpers. Final modules cannot import those adapters. CI also
strictly compiles every final generated module and every DTO with no emit.
