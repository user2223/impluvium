// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryFetch } from "../../../server/shared/api/client";
import { registryRoutes } from "../../../server/shared/api/generated";
import type { ServerInfo } from "../../../server/shared/api/shapes/ServerInfo";

declare const fetchRegistry: RegistryFetch;
declare const sharedBytes: Uint8Array<SharedArrayBuffer>;

async function registryCalls() {
  const info = await fetchRegistry("GET /api/v1");
  const status: 200 = info.status;
  const kind: "json" = info.kind;
  const body: ServerInfo = info.body;
  const contentType: string | null = info.headers["Content-Type"];
  const object = await fetchRegistry("GET /api/v1/object/{id}", { params: { id: "sample" } });
  if (object.status === 304) {
    const kind: "empty" = object.kind;
    // @ts-expect-error Empty answers have no body.
    object.body.slice();
  } else {
    const kind: "binary" = object.kind;
    const body: Blob = object.body;
    const etag: string | null = object.headers.ETag;
  }
  const stream = await fetchRegistry("GET /api/v1/emoji/{codepoint}", { params: { codepoint: "1f600" } });
  const reader: ReadableStreamDefaultReader<Uint8Array> = stream.body.getReader();
  await fetchRegistry("GET /api/v1/store", { query: { query: "one,two" } });
  await fetchRegistry("POST /api/v1/admin/company/{id}/icon", { params: { id: "sample" }, body: new FormData() });
  await fetchRegistry("POST /api/v1/admin/settings/logo", { body: new Uint8Array([1, 2]) });
  await fetchRegistry("POST /api/v1/auth/oidc/logout", { body: { logout_token: "sample" } });
  const pairingCode = await fetchRegistry("GET /api/v1/client/auth/code", { query: { code: "SAMPLE" } });
  const clientId: string = pairingCode.body;
  const answerKind: "text" = pairingCode.kind;
  const claimHead: false = registryRoutes["GET /api/v1/client/auth"].head;
  await fetchRegistry("GET /api/v1/client/auth", {
    query: { id: clientId }, headers: { "X-Impluvium-Pairing": "claim" },
  });
  // @ts-expect-error Registry templates use braces.
  await fetchRegistry("GET /api/v1/object/:id", { params: { id: "sample" } });
  // @ts-expect-error Required path parameters cannot be omitted.
  await fetchRegistry("GET /api/v1/object/{id}");
  // @ts-expect-error A JSON body is required even when its fields are optional.
  await fetchRegistry("PATCH /api/v1/admin/game/{id}", { params: { id: "sample" } });
  // @ts-expect-error A route without a request body forbids one.
  await fetchRegistry("GET /api/v1", { body: {} });
  // @ts-expect-error CSV query fields retain their wire string.
  await fetchRegistry("GET /api/v1/store", { query: { query: ["one", "two"] } });
  // @ts-expect-error Multipart transport requires FormData.
  await fetchRegistry("POST /api/v1/admin/company/{id}/icon", { params: { id: "sample" }, body: { image: "sample" } });
  // @ts-expect-error Raw binary uploads do not accept JSON descriptors.
  await fetchRegistry("POST /api/v1/admin/settings/logo", { body: { data: [1, 2] } });
  // @ts-expect-error Browser uploads require ArrayBuffer-backed bytes.
  await fetchRegistry("POST /api/v1/admin/settings/logo", { body: sharedBytes });
  // @ts-expect-error The method cannot be overridden.
  await fetchRegistry("GET /api/v1", { method: "POST" });
  // @ts-expect-error No free return-type parameter or alternate route map.
  await fetchRegistry<ServerInfo>("GET /api/v1");
}
