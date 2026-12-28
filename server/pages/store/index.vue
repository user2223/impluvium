<template>
  <div class="mx-auto w-full max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
    <h1 class="mb-6 text-2xl font-bold font-display text-zinc-100">
      {{ $t("store.title") }}
    </h1>
    <GameBrowser :read="read">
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
import type { GameListQuery } from "~/shared/api/shapes/GameListQuery";

const { t } = useI18n();
const user = useUser();

useHead({
  title: t("store.title"),
});

const read = async (query: GameListQuery) =>
  (await $registryFetch("GET /api/v1/store", { query })).body;
</script>
