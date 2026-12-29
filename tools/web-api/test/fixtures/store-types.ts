// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { $registryFetch } from "../../../../server/composables/request";
import type {
  FeaturedGames,
  GameDetails,
  GameListQuery,
} from "../../../../server/shared/api/shapes";

export async function storePage() {
  const query = { query: "half", sort: "newest", skip: "50", limit: "50" } satisfies GameListQuery;
  const { body } = await $registryFetch("GET /api/v1/store", { query });

  // @ts-expect-error pagination values are wire strings
  await $registryFetch("GET /api/v1/store", { query: { skip: 50 } });
  // @ts-expect-error there is one text to search for
  await $registryFetch("GET /api/v1/store", { query: { query: ["half", "life"] } });

  return { names: body.results.map(({ name }) => name), more: body.results.length < body.count };
}

export async function gamePage(id: string) {
  const { body } = await $registryFetch("GET /api/v1/games/{id}", { params: { id } });
  const { name, added, released } = body satisfies GameDetails;
  // @ts-expect-error a game may have no day of release
  released.length;
  return `${name} ${new Date(released ?? added).getFullYear()}`;
}

export async function recommended() {
  const { body } = await $registryFetch("GET /api/v1/store/featured");
  return (body satisfies FeaturedGames).map(({ name, cover }) => [name, cover ?? ""]);
}

export async function collections(name: string, gameId: string) {
  const { body: created } = await $registryFetch("POST /api/v1/collection", { body: { name } });
  const params = { id: created.id };
  const body = { id: gameId };
  const added = await $registryFetch("POST /api/v1/collection/{id}/entry", { params, body });
  const removed = await $registryFetch("DELETE /api/v1/collection/{id}/entry", { params, body });
  const saved = await $registryFetch("POST /api/v1/collection/default/entry", { body });
  const unsaved = await $registryFetch("DELETE /api/v1/collection/default/entry", { body });
  const deleted = await $registryFetch("DELETE /api/v1/collection/{id}", { params });
  const query = { query: "half", sort: "newest", skip: "50", limit: "50" } satisfies GameListQuery;
  const { body: library } = await $registryFetch("GET /api/v1/collection/default", { query });
  const { body: one } = await $registryFetch("GET /api/v1/collection/{id}", { params, query });
  const { body: all } = await $registryFetch("GET /api/v1/collection", { query: { game: gameId } });

  // @ts-expect-error the path ID and body ID live in distinct options
  await $registryFetch("POST /api/v1/collection/{id}/entry", { body });
  // @ts-expect-error the body uses the wire key id
  await $registryFetch("POST /api/v1/collection/{id}/entry", { params, body: { gameId } });
  // @ts-expect-error legacy colon route keys are excluded
  await $registryFetch("DELETE /api/v1/collection/:id", { params });
  // @ts-expect-error the library has no name of its own
  one.name.trim();

  return {
    statuses: [added.status, removed.status, saved.status, unsaved.status, deleted.status] satisfies 204[],
    title: one.name ?? "Library",
    names: [...library.results, ...one.results].map(({ name }) => name),
    lists: [all.library.hasGame, ...all.collections.map(({ hasGame }) => hasGame)],
  };
}
