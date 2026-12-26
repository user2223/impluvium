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

export async function checkNewsTypes() {
  const { body }: { body: NewsArticle[] } = await $registryFetch("GET /api/v1/news", {
    query: { skip: "0", limit: "10" },
  });
  // @ts-expect-error Pagination is a decimal string.
  await $registryFetch("GET /api/v1/news", { query: { limit: 10 } });
  const picture = await $registryFetch("POST /api/v1/admin/news/image", { body: new Blob() });
  const published: RegistryAnswer<"POST /api/v1/admin/news"> = await $registryFetch("POST /api/v1/admin/news", {
    body: { title: "", description: "", content: "", tags: ["one"], imageObjectId: picture.body.id },
  });
  await $registryFetch("POST /api/v1/admin/news", {
    // @ts-expect-error An article without a cover says so.
    body: { title: "", description: "", content: "", tags: [] },
  });
  // @ts-expect-error By-id calls require brace params.
  await $registryFetch("DELETE /api/v1/admin/news/{id}", { path: { id: "sample" } });
  const { imageObjectId: _image, ...withoutImage } = article;
  // @ts-expect-error An article must include its nullable cover.
  const missingImage: NewsArticle = withoutImage;
  const { author: _author, ...withoutAuthor } = article;
  // @ts-expect-error An article must include its nullable author.
  const missingAuthor: NewsArticle = withoutAuthor;
  const { authorId: _authorId, ...withoutAuthorId } = article;
  // @ts-expect-error An article must include its nullable author ID.
  const missingAuthorId: NewsArticle = withoutAuthorId;
  return { list, body, published, missingImage, missingAuthor, missingAuthorId };
}
