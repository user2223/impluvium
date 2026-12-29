<template>
  <NuxtLink
    :to="`/store/${game.id}`"
    :title="game.name"
    class="flex h-32 items-end rounded-lg bg-linear-to-br from-zinc-800 to-zinc-900 p-3 ring-1 ring-inset ring-zinc-700 transition hover:from-zinc-700 hover:ring-zinc-500 focus-visible:outline-2 focus-visible:outline-blue-600"
  >
    <span
      class="line-clamp-4 w-full break-words font-display text-lg font-bold leading-tight text-zinc-100"
    >
      {{ game.name }}
    </span>
  </NuxtLink>
</template>

<script setup lang="ts">
import type { GameCard } from "~/shared/api/shapes/GameCard";

defineProps<{ game: GameCard }>();
</script>
