<template>
  <div>
    <form
      v-if="searched || list?.count !== 0"
      role="search"
      class="flex flex-wrap items-end gap-4"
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
      <label class="text-sm font-medium text-zinc-100">
        {{ $t("games.order") }}
        <select
          :value="wanted.sort"
          class="mt-1 block rounded-md border-0 bg-zinc-800 py-1.5 pl-3 pr-8 text-sm text-zinc-100 ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600"
          @change="(event) => sort(event)"
        >
          <option value="name">{{ $t("common.name") }}</option>
          <option value="newest">{{ $t("games.newestFirst") }}</option>
          <option value="released">{{ $t("games.releasedFirst") }}</option>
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
        {{ $t("games.tryAgain") }}
      </button>
    </div>
    <div
      v-else-if="list?.count === 0"
      class="mt-6 rounded-lg border border-zinc-800 p-6 text-center text-sm text-zinc-400"
    >
      <p v-if="searched">
        {{ $t("games.notFound", { text: searched }) }}
      </p>
      <slot v-else name="empty" />
    </div>
    <template v-else-if="list">
      <slot v-if="page === 1 && !searched" name="first" />
      <ul
        class="mt-6 grid grid-cols-[repeat(auto-fill,minmax(11rem,1fr))] gap-4"
      >
        <li v-for="game in list.results" :key="game.id">
          <GameTile :game="game" />
        </li>
      </ul>
      <ListPages
        :page="page"
        :pages="pages"
        :from="range.from"
        :to="range.to"
        :count="list.count"
        @show="(number) => turn(number)"
      />
    </template>
  </div>
</template>

<script setup lang="ts">
import type { GameList } from "~/shared/api/shapes/GameList";
import type { GameListQuery } from "~/shared/api/shapes/GameListQuery";

const { read } = defineProps<{
  /** Asks the server for a part of the games that this list is about. */
  read: (query: GameListQuery) => Promise<GameList>;
}>();

const sorts = ["name", "newest", "released"] as const;

const {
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
} = await usePagedList({
  sorts,
  read: ({ search, sort, skip, limit }) =>
    read({ ...(search && { query: search }), sort, skip, limit }),
});

function sort(event: Event) {
  const { value } = event.target as HTMLSelectElement;
  show({ sort: sorts.find((sort) => sort === value) ?? "name" });
}

function turn(number: number) {
  show({ page: number });
  window.scrollTo({ top: 0 });
}
</script>
