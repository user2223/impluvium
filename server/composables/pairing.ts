// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { PairingMode } from "../shared/api/shapes/PairingMode";
import { $registryFetch } from "./request";

export async function claimPairing(id: string) {
  const answer = await $registryFetch("GET /api/v1/client/auth", {
    query: { id },
    headers: { "X-Impluvium-Pairing": "claim" },
  });
  return answer.body;
}

export async function lookupPairingCode(code: string) {
  const answer = await $registryFetch("GET /api/v1/client/auth/code", {
    query: { code },
  });
  return answer.body;
}

export async function approvePairing(id: string, mode: PairingMode) {
  switch (mode) {
    case "callback": {
      const answer = await $registryFetch("POST /api/v1/client/auth/callback", {
        body: { id },
      });
      return answer.body;
    }
    case "code":
      await $registryFetch("POST /api/v1/client/auth/code", { body: { id } });
      return;
  }

  const unexpected: never = mode;
  throw new Error(`Unknown pairing mode: ${unexpected}`);
}
