import type { NewsArticle } from "~/shared/api/shapes/NewsArticle";
import type { NewsQuery } from "~/shared/api/shapes/NewsQuery";
import { retryRegistryRead } from "../utils/retry-registry-read.ts";
import { sessionContext } from "./session-context.ts";

export const useNews = () =>
  useState<NewsArticle[] | undefined>("news", () => undefined);

export const fetchNews = async (options?: {
  limit?: number;
  skip?: number;
  orderBy?: NewsQuery["order"];
  tags?: string[];
  search?: string;
}) => {
  const query: NewsQuery = {};
  if (options?.limit) query.limit = options.limit.toString();
  if (options?.skip) query.skip = options.skip.toString();
  if (options?.orderBy) query.order = options.orderBy;
  if (options?.tags?.length) query.tags = options.tags;
  if (options?.search) query.search = options.search;

  const news = useNews();
  const { signal } = sessionContext();
  const { body } = await retryRegistryRead(
    () => $registryFetch("GET /api/v1/news", { query, signal }),
    signal,
  );
  signal.throwIfAborted();
  news.value = body;
  return body;
};
