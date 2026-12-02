// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryAnswer, RegistryFetch } from "../../../../server/shared/api/client";
import type { NewsArticle } from "../../../../server/shared/api/shapes/NewsArticle";

declare global {
  const $registryFetch: RegistryFetch;
  function useState<T>(key: string, initial: () => T): { value: T };
}

const article = {
  id: "sample",
  title: "Sample",
  description: "Summary",
  content: "Content",
  imageObjectId: null,
  publishedAt: "2026-01-01T00:00:00.000Z",
  authorId: null,
  author: null,
  tags: [],
} satisfies NewsArticle;
const list: RegistryAnswer<"GET /api/v1/news">["body"] = [article];

export async function checkNewsAndNotificationTypes() {
  const { body }: { body: NewsArticle[] } = await $registryFetch("GET /api/v1/news", {
    query: { skip: "0", limit: "10", tags: ["one"] },
  });
  const readAll: RegistryAnswer<"POST /api/v1/notifications/readall"> =
    await $registryFetch("POST /api/v1/notifications/readall");
  const clear: RegistryAnswer<"POST /api/v1/notifications/clear"> =
    await $registryFetch("POST /api/v1/notifications/clear");
  const statuses: [204, 204] = [readAll.status, clear.status];
  const empty: [undefined, undefined] = [readAll.body, clear.body];
  const read = await $registryFetch("POST /api/v1/notifications/{id}/read", {
    params: { id: "sample" },
  });
  const marked: boolean = read.body.read;

  // @ts-expect-error Pagination is a decimal string.
  await $registryFetch("GET /api/v1/news", { query: { limit: 10 } });
  // @ts-expect-error Tags are repeated values.
  await $registryFetch("GET /api/v1/news", { query: { tags: "one,two" } });
  // @ts-expect-error By-id calls require brace params.
  await $registryFetch("DELETE /api/v1/notifications/{id}", { path: { id: "sample" } });
  // @ts-expect-error Clear takes no request body.
  await $registryFetch("POST /api/v1/notifications/clear", { body: {} });
  // @ts-expect-error A 204 response cannot include JSON.
  const invalid: RegistryAnswer<"POST /api/v1/notifications/readall"> = { ...readAll, body: {} };
  const { imageObjectId: _image, ...withoutImage } = article;
  // @ts-expect-error An article must include its nullable cover.
  const missingImage: NewsArticle = withoutImage;
  const { author: _author, ...withoutAuthor } = article;
  // @ts-expect-error An article must include its nullable author.
  const missingAuthor: NewsArticle = withoutAuthor;
  const { authorId: _authorId, ...withoutAuthorId } = article;
  // @ts-expect-error An article must include its nullable author ID.
  const missingAuthorId: NewsArticle = withoutAuthorId;
  return { list, body, statuses, empty, marked, invalid, missingImage, missingAuthor, missingAuthorId };
}
