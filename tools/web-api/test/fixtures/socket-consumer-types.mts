// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { useNotifications } from "../../../../server/composables/notifications";
import type { useSystemData } from "../../../../server/composables/admin-home";
import type { RegistryFetch } from "../../../../server/shared/api/client";
import type { RegistrySocketMap } from "../../../../server/shared/api/generated/sockets";

// Minimal browser auto-imports for the strict compiler fixture.
declare global {
  function isClientRequest(): boolean;
  function useState<T>(key: string, init: () => T): { value: T };
  const $registryFetch: RegistryFetch;
}

type NotificationStream =
  RegistrySocketMap["/api/v1/notifications/ws"]["serverToClient"];
type SystemStream =
  RegistrySocketMap["/api/v1/admin/system-data/ws"]["serverToClient"];

export const notification = (id: string, title = id): NotificationStream["json"] => ({
  id,
  nonce: null,
  userId: "sample-user",
  acls: ["notifications:read"],
  created: "2026-01-02T03:04:05.000Z",
  title,
  description: "Sample notification",
  actions: ["View:/library"],
  read: false,
});

export const systemSample = {
  totalRam: Number.MAX_SAFE_INTEGER,
  freeRam: 0,
  cpuLoad: 27.5,
  cpuCores: 8,
} satisfies SystemStream["json"];

async function socketConsumers(
  fetch: RegistryFetch,
  data: ReturnType<typeof useSystemData>["value"],
  notifications: ReturnType<typeof useNotifications>["value"],
) {
  const answer = await fetch("GET /api/v1/notifications", { timeout: 15000 });
  const status: 200 = answer.status;
  const snapshot: typeof notifications = answer.body;
  const usedRam: bigint = data.totalRam - data.freeRam;
  const denied: SystemStream["text"] & NotificationStream["text"] = "unauthenticated";
  // @ts-expect-error Registry snapshots do not carry ofetch options.
  await fetch("GET /api/v1/notifications", { retry: false });
  // @ts-expect-error RAM is numeric on the wire and converted for display.
  const invalidSample: SystemStream["json"] = { ...systemSample, totalRam: "1" };
}
