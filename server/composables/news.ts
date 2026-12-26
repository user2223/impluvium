import type { NewsArticle } from "~/shared/api/shapes/NewsArticle";
import type { NewsQuery } from "~/shared/api/shapes/NewsQuery";
import { retryRegistryRead } from "../utils/retry-registry-read.ts";
import { sessionContext } from "./session-context.ts";

/** The server gives the articles in parts of this size, the newest first. */
const part = 10;

/** The articles that are loaded, without a gap. */
export const useNews = () =>
  useState<NewsArticle[] | undefined>("news", () => undefined);

/** Whether there may be older articles than the loaded ones. */
export const useOlderNews = () => useState<boolean>("older-news", () => false);

async function read(skip: number) {
  const query: NewsQuery = { limit: part.toString() };
  if (skip) query.skip = skip.toString();
  const { signal } = sessionContext();
  const { body } = await retryRegistryRead(
    () => $registryFetch("GET /api/v1/news", { query, signal }),
    signal,
  );
  signal.throwIfAborted();
  return body;
}

export async function fetchNews() {
  const news = useNews();
  const older = useOlderNews();
  const articles = await read(0);
  news.value = articles;
  older.value = articles.length === part;
}

/**
 * Adds the next older articles. An article that was published in the meantime
 * moves the parts, so the first ones may be known already.
 */
export async function fetchOlderNews() {
  const news = useNews();
  const older = useOlderNews();
  const articles = await read(news.value?.length ?? 0);
  const loaded = news.value ?? [];
  const known = new Set(loaded.map(({ id }) => id));
  news.value = [...loaded, ...articles.filter(({ id }) => !known.has(id))];
  older.value = articles.length === part;
}
