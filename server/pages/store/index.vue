<template>
  <div class="mx-auto w-full max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
    <h1 class="mb-6 text-2xl font-bold font-display text-zinc-100">
      {{ $t("store.title") }}
    </h1>
    <GameBrowser :read="read">
      <template v-if="featured.length > 0" #first>
        <h2 class="mt-6 text-lg font-semibold font-display text-zinc-100">
          {{ $t("store.featured") }}
        </h2>
        <ul class="-mx-0.5 mt-3 flex gap-4 overflow-x-auto p-0.5 pb-3">
          <li v-for="game in featured" :key="game.id" class="w-44 shrink-0">
            <GameTile :game="game" />
          </li>
        </ul>
        <h2 class="mt-6 text-lg font-semibold font-display text-zinc-100">
          {{ $t("store.all") }}
        </h2>
      </template>
      <template #empty>
        <p>{{ $t("store.empty") }}</p>
        <NuxtLink
          v-if="user?.admin"
          to="/admin/library/import"
          class="mt-1 inline-block text-blue-400 hover:text-blue-300"
        >
          {{ $t("library.admin.folders.title") }}
        </NuxtLink>
      </template>
    </GameBrowser>
  </div>
</template>

<script setup lang="ts">
import type { GameCard } from "~/shared/api/shapes/GameCard";
import type { GameListQuery } from "~/shared/api/shapes/GameListQuery";

const { t } = useI18n();
const user = useUser();

useHead({
  title: t("store.title"),
});

const featured = shallowRef<GameCard[]>([]);
try {
  featured.value = (await $registryFetch("GET /api/v1/store/featured")).body;
} catch {
  // The list below says what is wrong, and works without them.
}

const read = async (query: GameListQuery) =>
  (await $registryFetch("GET /api/v1/store", { query })).body;
</script>
