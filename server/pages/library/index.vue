<template>
  <div class="mx-auto w-full max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
    <h1 class="text-2xl font-bold font-display text-zinc-100">
      {{ $t("userHeader.links.library") }}
    </h1>

    <h2 class="mt-8 text-lg font-semibold font-display text-zinc-100">
      {{ $t("library.collection.collections") }}
    </h2>
    <ul class="mt-4 grid grid-cols-[repeat(auto-fill,minmax(14rem,1fr))] gap-4">
      <li v-for="{ id, name, games } in collections" :key="id">
        <NuxtLink
          :to="`/library/collection/${id}`"
          class="block h-full rounded-lg bg-zinc-800/50 p-4 hover:bg-zinc-800 focus-visible:outline-2 focus-visible:outline-blue-600"
        >
          <span class="block break-words font-semibold text-zinc-100">
            {{ name }}
          </span>
          <span class="mt-1 block text-sm text-zinc-400">
            {{ $t("library.gameCount", [games], games) }}
          </span>
        </NuxtLink>
      </li>
      <li>
        <button
          type="button"
          class="flex h-full w-full items-center gap-x-2 rounded-lg border-2 border-dashed border-zinc-700 p-4 font-semibold text-zinc-400 hover:border-zinc-500 hover:text-zinc-300"
          @click="() => (creating = true)"
        >
          <PlusIcon class="size-5" aria-hidden="true" />
          {{ $t("library.collection.create") }}
        </button>
      </li>
    </ul>

    <h2 class="mb-4 mt-10 text-lg font-semibold font-display text-zinc-100">
      {{ $t("library.addGames") }}
    </h2>
    <GameBrowser :read="read">
      <template #empty>
        <p>{{ $t("library.noGames") }}</p>
        <NuxtLink
          to="/store"
          class="mt-1 inline-block text-blue-400 hover:text-blue-300"
        >
          {{ $t("library.toStore") }}
        </NuxtLink>
      </template>
    </GameBrowser>

    <ModalCreateCollection
      v-if="creating"
      @close="creating = false"
      @created="(id) => navigateTo(`/library/collection/${id}`)"
    />
  </div>
</template>

<script setup lang="ts">
import { PlusIcon } from "@heroicons/vue/20/solid";
import { $registryFetch } from "~/composables/request";
import type { GameListQuery } from "~/shared/api/shapes/GameListQuery";
import { throwAccountLoadError } from "~/utils/account-load-error";

const { t } = useI18n();

useHead({
  title: t("userHeader.links.library"),
});

const creating = ref(false);

const read = async (query: GameListQuery) =>
  (await $registryFetch("GET /api/v1/collection/default", { query })).body;

const {
  body: { collections },
} = await $registryFetch("GET /api/v1/collection").catch(throwAccountLoadError);
</script>
