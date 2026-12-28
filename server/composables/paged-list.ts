// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { failureText } from "../shared/api/error";

/** The server gives no more than this at once. */
const PART = 50;

interface Listed {
  results: unknown[];
  count: number;
}

/** What to show. The names are those in the address. */
interface Wanted<Sort extends string> {
  search: string;
  sort: Sort;
  /** Empty for everything. */
  source: string;
  page: number;
}

/** The part of a list to ask for, in the words of the server. */
interface ListPart<Sort extends string> {
  search: string;
  sort: Sort;
  source: string;
  skip: string;
  limit: string;
}

interface Options<Sort extends string, List extends Listed> {
  /** The first one counts without another choice. */
  sorts: readonly [Sort, ...Sort[]];
  /** The sources to choose from, where there is such a filter. */
  sources?: readonly string[];
  read: (part: ListPart<Sort>) => Promise<List>;
}

/**
 * A list with a search, an order and pages. The address alone says what to
 * show, so going back shows it again.
 */
export async function usePagedList<Sort extends string, List extends Listed>({
  sorts,
  sources = [],
  read,
}: Options<Sort, List>) {
  const { t } = useI18n();
  const route = useRoute();
  const router = useRouter();
  const { path } = route;

  const wanted = computed<Wanted<Sort>>(() => {
    const asked = (name: string) => route.query[name]?.toString() ?? "";
    const source = asked("source");
    return {
      search: asked("search"),
      sort: sorts.find((sort) => sort === asked("sort")) ?? sorts[0],
      // A source that was removed since must not filter without being seen.
      source: sources.includes(source) ? source : "",
      page: Math.max(1, Math.trunc(Number(asked("page"))) || 1),
    };
  });

  /** Another list begins on its first page. */
  function show(
    change: Partial<Wanted<Sort>>,
    how: "push" | "replace" = "push",
  ) {
    // Another page may be on its way already, and the address belongs to that.
    if (router.currentRoute.value.path !== path) return;
    const { search, sort, source, page } = {
      ...wanted.value,
      page: 1,
      ...change,
    };
    void router[how]({
      query: {
        ...(search && { search }),
        ...(source && { source }),
        ...(sort !== sorts[0] && { sort }),
        ...(page > 1 && { page: String(page) }),
      },
    });
  }

  const list = shallowRef<List>();
  /** The search and the page that the list shows, while others may be on their way. */
  const searched = ref("");
  const page = ref(1);
  const pages = computed(() => Math.ceil((list.value?.count ?? 0) / PART));
  /** The numbers of the first and the last entry on the page. */
  const range = computed(() => {
    const before = (page.value - 1) * PART;
    const shown = list.value?.results.length ?? 0;
    return { from: before + 1, to: before + shown };
  });
  const problem = ref<string>();

  /** Only the answer to the last question counts. */
  let latest = 0;

  async function load() {
    const request = ++latest;
    const { page: asked, ...part } = wanted.value;
    problem.value = undefined;
    try {
      const answer = await read({
        ...part,
        skip: String((asked - 1) * PART),
        limit: String(PART),
      });
      if (request !== latest) return;
      if (answer.results.length === 0 && answer.count > 0) {
        // The last entry of the last page is gone.
        show({ page: Math.ceil(answer.count / PART) }, "replace");
        return;
      }
      list.value = answer;
      searched.value = part.search;
      page.value = asked;
    } catch (failure) {
      if (request !== latest) return;
      // Entries that do not belong to the question would be misleading.
      list.value = undefined;
      problem.value = failureText(failure, t("errors.unknown"));
    }
  }

  const typed = ref(wanted.value.search);
  let typing: ReturnType<typeof setTimeout> | undefined;

  watch(wanted, (now) => {
    if (route.path !== path) return;
    // Going back must not be undone by what was still being typed.
    clearTimeout(typing);
    typed.value = now.search;
    void load();
  });

  function search() {
    clearTimeout(typing);
    if (typed.value === wanted.value.search) void load();
    else show({ search: typed.value }, "replace");
  }

  function type() {
    // What is still on its way belongs to the text before.
    latest += 1;
    clearTimeout(typing);
    typing = setTimeout(search, 250);
  }

  onUnmounted(() => {
    latest += 1;
    clearTimeout(typing);
  });

  await load();
  return {
    wanted,
    show,
    list,
    searched,
    page,
    pages,
    range,
    problem,
    load,
    typed,
    type,
    search,
  };
}
