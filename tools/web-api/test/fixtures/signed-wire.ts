// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { DecI64 } from "../../../../server/shared/api/dec64";
import type { WireRoute } from "../../../../server/shared/api/request";

/** Explicit signed-field fixture: no production routed DTO currently has a DecI64 field. */
export interface SignedWireFixture {
  value: DecI64;
}

export const signedMinimum: SignedWireFixture = { value: "-9223372036854775808" };

/** Only the loader for this fixture substitutes this map; production routes stay generated. */
export const registryRoutes = {
  "POST /api/v1/test/signed": {
    method: "POST",
    path: "/api/v1/test/signed",
    params: [],
    query: { codec: "url-encoded", fields: [] },
    request: { codec: "json" },
    answers: [{ status: 200, kind: "json", headers: [] }],
  },
} as const satisfies Record<string, WireRoute>;
