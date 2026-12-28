// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { $registryFetch } from "../../../../server/composables/request";
import type {
  Collection,
  CollectionEntry,
  DefaultCollection,
  EmptyObject,
  GameCard,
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
  const { name, added } = body satisfies GameCard;
  return `${name} ${new Date(added).getFullYear()}`;
}

export async function collectionMutations(name: string, gameId: string) {
  const { body: collection } = await $registryFetch("POST /api/v1/collection", {
    body: { name },
  });
  const params = { id: collection.id };
  const body = { id: gameId };
  const added = await $registryFetch("POST /api/v1/collection/{id}/entry", { params, body });
  const removed = await $registryFetch("DELETE /api/v1/collection/{id}/entry", { params, body });
  const saved = await $registryFetch("POST /api/v1/collection/default/entry", { body });
  const unsaved = await $registryFetch("DELETE /api/v1/collection/default/entry", { body });
  const library = await $registryFetch("GET /api/v1/collection/default");

  // @ts-expect-error the path ID and body ID live in distinct options
  await $registryFetch("POST /api/v1/collection/{id}/entry", { body });
  // @ts-expect-error the body uses the wire key id
  await $registryFetch("POST /api/v1/collection/{id}/entry", { params, body: { gameId } });
  // @ts-expect-error legacy colon route keys are excluded
  await $registryFetch("DELETE /api/v1/collection/:id", { params });

  return {
    collection: collection satisfies Collection,
    entry: added.body satisfies CollectionEntry,
    library: library.body satisfies DefaultCollection,
    empty: [removed.body, saved.body, unsaved.body] satisfies EmptyObject[],
  };
}
