// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { $registryFetch } from "../../../../server/composables/request";
import { formatByteSize, formatCount } from "../../../../server/shared/api/numbers";
import type {
  Collection,
  CollectionEntry,
  DefaultCollection,
  EmptyObject,
  GameResponse,
  StoreQuery,
} from "../../../../server/shared/api/shapes";

export async function storePage() {
  const query = {
    skip: "50",
    take: "50",
    tags: "action,adventure",
    platform: "Windows,Linux",
    companyActions: "published,developed",
    sort: "recent",
    order: "desc",
  } satisfies StoreQuery;
  const { body } = await $registryFetch("GET /api/v1/store", { query });

  // @ts-expect-error pagination values are wire strings
  await $registryFetch("GET /api/v1/store", { query: { skip: 50 } });
  // @ts-expect-error store filters use CSV, including when multiple values are selected
  await $registryFetch("GET /api/v1/store", { query: { tags: ["action", "adventure"] } });

  return body.results.length < body.count;
}

export async function gameDetail(id: string) {
  const { body } = await $registryFetch("GET /api/v1/games/{id}", { params: { id } });
  const { sizes, rating } = body satisfies GameResponse;
  const allowedSizes = [
    null,
    { versionId: "version", installSize: "1", downloadSize: "2" },
  ] satisfies GameResponse["sizes"];

  // @ts-expect-error a version size may be unavailable
  formatByteSize(sizes[0].installSize);
  // @ts-expect-error review counts must retain their decimal wire representation
  const numericCount: number = rating._sum.mReviewCount ?? 0;
  return {
    allowedSizes,
    sizes: sizes.filter((size) => size !== null).map((size) => formatByteSize(size.installSize)),
    reviews: formatCount(rating._sum.mReviewCount ?? "0"),
  };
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
