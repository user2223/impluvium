<template>
  <div class="mx-auto w-full max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
    <h1
      class="border-b border-zinc-800 pb-4 text-3xl font-bold font-display text-zinc-100 break-words md:text-5xl"
    >
      {{ game.name }}
    </h1>
    <p class="mt-4 text-sm text-zinc-400">
      <time :datetime="game.added">
        {{ $t("store.added", { date: $d(new Date(game.added), "short") }) }}
      </time>
    </p>
    <p class="mt-6 max-w-prose text-zinc-400">{{ $t("store.noDownload") }}</p>
    <GameLists class="mt-8" :game="game.id" />
  </div>
</template>

<script setup lang="ts">
import { throwAccountLoadError } from "~/utils/account-load-error";

const route = useRoute();

const { body: game } = await $registryFetch("GET /api/v1/games/{id}", {
  params: { id: route.params.id.toString() },
}).catch(throwAccountLoadError);

useHead({
  title: game.name,
});
</script>
