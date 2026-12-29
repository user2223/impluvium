// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryFetch } from "../../../../server/shared/api/client";
import { registryMultipart } from "../../../../server/shared/api/multipart";
import type {
  AdminGame,
  CatalogGame,
  UnimportedVersion,
} from "../../../../server/shared/api/shapes";

export async function catalogContracts(fetch: RegistryFetch) {
  const params = { id: "sample" };
  const game = await fetch("GET /api/v1/admin/game/{id}", { params });
  game.body satisfies AdminGame;
  game.body.released satisfies string | null;
  const changed = await fetch("PATCH /api/v1/admin/game/{id}", {
    params,
    body: { released: null, featured: true },
  });
  changed.body satisfies AdminGame;

  const mass = await fetch("GET /api/v1/admin/import/massversion");
  mass.body.map(({ versions }) => versions satisfies UnimportedVersion[]);
  const versionOrder = await fetch("PATCH /api/v1/admin/game/{id}/versions", {
    params,
    body: { versions: ["latest"] },
  });
  versionOrder.body satisfies string[];

  const uploaded = await fetch("POST /api/v1/admin/game/image", {
    body: registryMultipart("POST /api/v1/admin/game/image", { id: params.id, files: [] }),
  });
  if (uploaded.status === 200) uploaded.body satisfies CatalogGame;
  else uploaded.body satisfies undefined;

  // @ts-expect-error Registry route keys use braces.
  await fetch("GET /api/v1/admin/game/:id", { params });
  // @ts-expect-error Path arguments are required.
  await fetch("GET /api/v1/admin/game/{id}");
  // @ts-expect-error Library pagination takes query strings.
  await fetch("GET /api/v1/admin/library", { query: { skip: 1 } });
  // @ts-expect-error Only registry company actions are accepted.
  await fetch("PATCH /api/v1/admin/company/{id}/game", { params, body: { action: "developer", enabled: true, id: "game" } });
  // @ts-expect-error Rating organizations are a registry enum.
  await fetch("PATCH /api/v1/admin/game/{id}/age-ratings", { params, body: { ageRatings: [{ organization: "Other", rating: "E" }] } });
  // @ts-expect-error The preload query contains an identifier, and submissions contain a version object.
  await fetch("POST /api/v1/admin/import/version", { body: { id: "game", version: "latest", launches: [], setups: [] } });
  // @ts-expect-error Only the release date and the pictures can be cleared with null.
  await fetch("PATCH /api/v1/admin/game/{id}", { params, body: { description: null } });
}
