<template>
  <div>
    <div class="sm:flex sm:items-center">
      <div class="sm:flex-auto">
        <h1 class="text-base font-semibold text-zinc-100">
          {{ $t("library.admin.gameLibrary") }}
        </h1>
        <p class="mt-2 text-sm text-zinc-400">
          {{ $t("library.admin.overview.intro") }}
        </p>
      </div>
      <div class="mt-4 flex gap-3 sm:ml-16 sm:mt-0 sm:flex-none">
        <NuxtLink
          to="/admin/library/sources"
          class="block rounded-md bg-zinc-800 px-3 py-2 text-center text-sm font-semibold text-white shadow-sm hover:bg-zinc-700"
        >
          {{ $t("library.admin.sources.sources") }}
        </NuxtLink>
        <NuxtLink
          to="/admin/library/import"
          class="block rounded-md bg-blue-600 px-3 py-2 text-center text-sm font-semibold text-white shadow-sm hover:bg-blue-500 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
        >
          {{ $t("library.admin.folders.title") }}
        </NuxtLink>
      </div>
    </div>

    <ul class="mt-4 space-y-3 empty:hidden">
      <SourceNotice
        v-for="source in place.sources"
        :key="`${source.id} ${round}`"
        :source="source"
        :place="place"
      />
    </ul>

    <form
      role="search"
      class="mt-6 flex flex-wrap items-end gap-4"
      @submit.prevent="() => search()"
    >
      <label class="grow text-sm font-medium text-zinc-100 sm:max-w-sm">
        {{ $t("library.admin.overview.search") }}
        <input
          v-model="typed"
          type="search"
          autocomplete="off"
          class="mt-1 block w-full rounded-md border-0 bg-zinc-800 px-3 py-1.5 text-sm text-zinc-100 ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600"
          @input="() => type()"
        />
      </label>
      <label
        v-if="place.sources.length > 1"
        class="text-sm font-medium text-zinc-100"
      >
        {{ $t("library.admin.overview.source") }}
        <select
          :value="wanted.source"
          class="mt-1 block max-w-60 rounded-md border-0 bg-zinc-800 py-1.5 pl-3 pr-8 text-sm text-zinc-100 ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600"
          @change="(event) => show({ source: chosen(event) })"
        >
          <option value="">
            {{ $t("library.admin.overview.allSources") }}
          </option>
          <option v-for="{ id, name } in place.sources" :key="id" :value="id">
            {{ name }}
          </option>
        </select>
      </label>
      <label class="text-sm font-medium text-zinc-100">
        {{ $t("library.admin.overview.order") }}
        <select
          :value="wanted.sort"
          class="mt-1 block rounded-md border-0 bg-zinc-800 py-1.5 pl-3 pr-8 text-sm text-zinc-100 ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600"
          @change="
            (event) =>
              show({ sort: chosen(event) === 'added' ? 'added' : 'name' })
          "
        >
          <option value="name">{{ $t("common.name") }}</option>
          <option value="added">
            {{ $t("library.admin.overview.newestFirst") }}
          </option>
        </select>
      </label>
    </form>

    <div v-if="problem" role="alert" class="mt-6 text-sm">
      <p class="text-red-600">{{ problem }}</p>
      <button
        type="button"
        class="mt-1 text-blue-400 hover:text-blue-300"
        @click="() => load()"
      >
        {{ $t("library.admin.sources.checkAgain") }}
      </button>
    </div>
    <p
      v-else-if="list?.count === 0"
      class="mt-6 rounded-lg border border-zinc-800 p-6 text-center text-sm text-zinc-400"
    >
      {{
        wanted.search || wanted.source
          ? $t("common.noResults")
          : $t("library.admin.overview.none")
      }}
    </p>
    <template v-else-if="list">
      <div
        class="mt-6 overflow-x-auto rounded-lg border border-zinc-800 bg-zinc-900 shadow"
      >
        <table class="min-w-full divide-y divide-zinc-700">
          <thead>
            <tr
              class="bg-zinc-800/50 text-left text-sm font-semibold text-zinc-100"
            >
              <th scope="col" class="py-3.5 pl-4 pr-3 sm:pl-6">
                {{ $t("common.name") }}
              </th>
              <th scope="col" class="px-3 py-3.5">
                {{ $t("library.admin.overview.source") }}
              </th>
              <th scope="col" class="px-3 py-3.5">
                {{ $t("library.admin.sources.folder") }}
              </th>
              <th scope="col" class="px-3 py-3.5">
                {{ $t("library.admin.overview.added") }}
              </th>
              <th scope="col" class="relative py-3.5 pl-3 pr-4 sm:pr-6">
                <span class="sr-only">{{ $t("actions") }}</span>
              </th>
            </tr>
          </thead>
          <tbody class="divide-y divide-zinc-800">
            <tr
              v-for="game in list.results"
              :key="game.id"
              class="align-top text-sm text-zinc-400"
            >
              <td
                class="py-3 pl-4 pr-3 font-medium text-zinc-100 break-words sm:pl-6"
              >
                {{ game.name }}
              </td>
              <td class="px-3 py-3 break-words">{{ game.sourceName }}</td>
              <td class="px-3 py-3 font-mono break-all">{{ game.folder }}</td>
              <td class="whitespace-nowrap px-3 py-3">
                <time :datetime="game.added">
                  {{ $d(new Date(game.added), "short") }}
                </time>
              </td>
              <td class="whitespace-nowrap py-3 pl-3 pr-4 text-right sm:pr-6">
                <button
                  type="button"
                  class="font-medium text-red-400 hover:text-red-300"
                  @click="() => (removing = game)"
                >
                  {{ $t("common.remove") }}
                  <span class="sr-only">
                    {{ $t("chars.srComma", [game.name]) }}
                  </span>
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <nav class="mt-4 flex items-center justify-between text-sm text-zinc-400">
        <button
          type="button"
          class="rounded-md bg-zinc-800 px-3 py-1.5 font-semibold text-zinc-100 enabled:hover:bg-zinc-700 disabled:opacity-40"
          :disabled="shownPage <= 1"
          @click="() => show({ page: shownPage - 1 })"
        >
          {{ $t("library.admin.nav.backPagination") }}
        </button>
        <p>
          {{
            $t("library.admin.overview.range", {
              from: (shownPage - 1) * PAGE + 1,
              to: (shownPage - 1) * PAGE + list.results.length,
              count: list.count,
            })
          }}
        </p>
        <button
          type="button"
          class="rounded-md bg-zinc-800 px-3 py-1.5 font-semibold text-zinc-100 enabled:hover:bg-zinc-700 disabled:opacity-40"
          :disabled="shownPage >= pages"
          @click="() => show({ page: shownPage + 1 })"
        >
          {{ $t("library.admin.nav.nextPagination") }}
        </button>
      </nav>
    </template>

    <ModalRemoveGame
      v-if="removing"
      :game="removing"
      @close="removing = undefined"
      @removed="() => removed()"
    />
  </div>
</template>

<script setup lang="ts">
import { failureText } from "~/shared/api/error";
import type { AdminLibraryEntry } from "~/shared/api/shapes/AdminLibraryEntry";
import type { AdminLibraryResponse } from "~/shared/api/shapes/AdminLibraryResponse";
import { throwAccountLoadError } from "~/utils/account-load-error";

const PAGE = 50;

const { t } = useI18n();
const route = useRoute();
const router = useRouter();

useHead({
  title: t("library.admin.gameLibrary"),
});

definePageMeta({
  layout: "admin",
});

const place = await fetchLibrarySources().catch(throwAccountLoadError);

interface Wanted {
  search: string;
  /** Empty for all sources. */
  source: string;
  sort: "name" | "added";
  page: number;
}

/** The address alone says what to show, so going back shows it again. */
const wanted = computed<Wanted>(() => {
  const asked = (name: string) => route.query[name]?.toString() ?? "";
  const source = asked("source");
  return {
    search: asked("search"),
    // A source that was removed since must not filter without being seen.
    source: place.sources.some(({ id }) => id === source) ? source : "",
    sort: asked("sort") === "added" ? "added" : "name",
    page: Math.max(1, Math.trunc(Number(asked("page"))) || 1),
  };
});

const chosen = (event: Event) => (event.target as HTMLSelectElement).value;

/** Another list begins on its first page. */
function show(change: Partial<Wanted>, how: "push" | "replace" = "push") {
  const { search, source, sort, page } = {
    ...wanted.value,
    page: 1,
    ...change,
  };
  void router[how]({
    query: {
      ...(search && { search }),
      ...(source && { source }),
      ...(sort !== "name" && { sort }),
      ...(page > 1 && { page: String(page) }),
    },
  });
}

const list = ref<AdminLibraryResponse>();
/** The page that the list shows, while another one may be on its way. */
const shownPage = ref(1);
const pages = computed(() => Math.ceil((list.value?.count ?? 0) / PAGE));
const problem = ref<string>();

/** Only the answer to the last question counts. */
let latest = 0;

async function load() {
  const request = ++latest;
  const { search, source, sort, page } = wanted.value;
  problem.value = undefined;
  try {
    const { body } = await $registryFetch("GET /api/v1/admin/library", {
      query: {
        skip: String((page - 1) * PAGE),
        limit: String(PAGE),
        sort,
        order: sort === "added" ? "desc" : "asc",
        ...(search && { query: search }),
        ...(source && { source }),
      },
    });
    if (request !== latest) return;
    if (body.results.length === 0 && body.count > 0) {
      // The last game of the last page is gone.
      show({ page: Math.ceil(body.count / PAGE) }, "replace");
      return;
    }
    list.value = body;
    shownPage.value = page;
  } catch (failure) {
    if (request !== latest) return;
    // Games that do not belong to the question would be misleading.
    list.value = undefined;
    problem.value = failureText(failure, t("errors.unknown"));
  }
}

const typed = ref(wanted.value.search);
let typing: ReturnType<typeof setTimeout> | undefined;

watch(wanted, (now, before) => {
  if (now.search !== before.search) typed.value = now.search;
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

onUnmounted(() => clearTimeout(typing));

const removing = ref<AdminLibraryEntry>();
/** A removed game may have been one without its folder. */
const round = ref(0);

async function removed() {
  removing.value = undefined;
  round.value += 1;
  await load();
}

await load();
</script>
