<template>
  <NuxtLink
    :to="`/store/${game.id}`"
    :title="game.name"
    class="group block rounded-lg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
  >
    <template v-if="game.cover">
      <!-- Firefox needs to know that it can wait before it learns the address. -->
      <img
        loading="lazy"
        decoding="async"
        alt=""
        :src="useObject(game.cover)"
        class="aspect-2/3 w-full rounded-lg bg-zinc-800 object-cover ring-1 ring-inset ring-zinc-700 transition group-hover:brightness-110"
      />
      <span
        class="mt-2 line-clamp-2 break-words text-sm font-medium text-zinc-100"
      >
        {{ game.name }}
      </span>
    </template>
    <span
      v-else
      class="flex aspect-2/3 items-end rounded-lg bg-linear-to-br from-zinc-800 to-zinc-900 p-3 ring-1 ring-inset ring-zinc-700 transition group-hover:from-zinc-700 group-hover:ring-zinc-500"
    >
      <span
        class="line-clamp-6 w-full break-words font-display text-lg font-bold leading-tight text-zinc-100"
      >
        {{ game.name }}
      </span>
    </span>
  </NuxtLink>
</template>

<script setup lang="ts">
import type { GameCard } from "~/shared/api/shapes/GameCard";

defineProps<{ game: GameCard }>();
</script>
