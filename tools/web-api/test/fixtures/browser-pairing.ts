// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { approvePairing, claimPairing, lookupPairingCode } from "../../../../server/composables/pairing";
import type { RegistryAnswer } from "../../../../server/shared/api/client";

type Claim = RegistryAnswer<"GET /api/v1/client/auth">;
type Code = RegistryAnswer<"GET /api/v1/client/auth/code">;
type Callback = RegistryAnswer<"POST /api/v1/client/auth/callback">;
type CodeApproval = RegistryAnswer<"POST /api/v1/client/auth/code">;

export async function browserPairingTypes(
  claim: Claim,
  code: Code,
  callback: Callback,
  codeApproval: CodeApproval,
) {
  const statuses: [200, 200, 200, 204] = [
    claim.status, code.status, callback.status, codeApproval.status,
  ];
  const kinds: ["json", "text", "json", "empty"] = [
    claim.kind, code.kind, callback.kind, codeApproval.kind,
  ];
  const id: string = await lookupPairingCode("SAMPLE");
  const name: string = (await claimPairing(id)).name;
  const approval: { redirect: string; token: string } | undefined =
    await approvePairing(id, claim.body.mode);
  const empty: undefined = codeApproval.body;
  return { statuses, kinds, id, name, approval, empty };
}
