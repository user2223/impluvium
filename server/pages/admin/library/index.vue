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
        {{ $t("games.search") }}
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
        {{ $t("games.order") }}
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
            {{ $t("games.newestFirst") }}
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
                <NuxtLink
                  :to="`/admin/library/${game.id}`"
                  class="text-blue-400 hover:text-blue-300"
                >
                  {{ game.name }}
                </NuxtLink>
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
      <ListPages
        :page="page"
        :pages="pages"
        :from="range.from"
        :to="range.to"
        :count="list.count"
        @show="(number) => show({ page: number })"
      />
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
import type { AdminLibraryEntry } from "~/shared/api/shapes/AdminLibraryEntry";
import { throwAccountLoadError } from "~/utils/account-load-error";

const { t } = useI18n();

useHead({
  title: t("library.admin.gameLibrary"),
});

definePageMeta({
  layout: "admin",
});

const place = await fetchLibrarySources().catch(throwAccountLoadError);

const {
  wanted,
  show,
  list,
  page,
  pages,
  range,
  problem,
  load,
  typed,
  type,
  search,
} = await usePagedList({
  sorts: ["name", "added"],
  sources: place.sources.map(({ id }) => id),
  read: async ({ search, sort, source, skip, limit }) => {
    const { body } = await $registryFetch("GET /api/v1/admin/library", {
      query: {
        ...(search && { query: search }),
        ...(source && { source }),
        sort,
        order: sort === "added" ? "desc" : "asc",
        skip,
        limit,
      },
    });
    return body;
  },
});

const chosen = (event: Event) => (event.target as HTMLSelectElement).value;

const removing = ref<AdminLibraryEntry>();
/** A removed game may have been one without its folder. */
const round = ref(0);

async function removed() {
  removing.value = undefined;
  round.value += 1;
  await load();
}
</script>
