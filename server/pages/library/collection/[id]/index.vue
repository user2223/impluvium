<template>
  <div class="mx-auto w-full max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
    <NuxtLink
      to="/library"
      class="inline-flex items-center gap-x-2 text-sm font-semibold text-zinc-400 hover:text-zinc-100"
    >
      <ArrowLeftIcon class="size-4" aria-hidden="true" />
      {{ $t("library.back") }}
    </NuxtLink>
    <div class="mb-6 mt-4 flex items-start justify-between gap-4">
      <h1
        class="min-w-0 break-words text-2xl font-bold font-display text-zinc-100"
      >
        {{ name }}
      </h1>
      <button
        v-if="name"
        type="button"
        class="shrink-0 rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold text-red-400 hover:bg-zinc-700"
        @click="() => (deleting = true)"
      >
        {{ $t("library.collection.delete") }}
      </button>
    </div>
    <GameBrowser :read="read">
      <template #empty>
        <p>{{ $t("library.collection.empty") }}</p>
        <NuxtLink
          to="/store"
          class="mt-1 inline-block text-blue-400 hover:text-blue-300"
        >
          {{ $t("library.toStore") }}
        </NuxtLink>
      </template>
    </GameBrowser>

    <ModalDeleteCollection
      v-if="deleting"
      :id="id"
      :name="name"
      @close="deleting = false"
      @deleted="() => navigateTo('/library')"
    />
  </div>
</template>

<script setup lang="ts">
import { ArrowLeftIcon } from "@heroicons/vue/20/solid";
import { $registryFetch } from "~/composables/request";
import { failureStatus } from "~/shared/api/error";
import type { GameListQuery } from "~/shared/api/shapes/GameListQuery";

const id = useRoute().params.id.toString();
const name = ref("");
const deleting = ref(false);

useHead({
  title: name,
});

async function read(query: GameListQuery) {
  try {
    const { body } = await $registryFetch("GET /api/v1/collection/{id}", {
      params: { id },
      query,
    });
    // Only the library has no name, and it has a page of its own.
    if (body.name === null) await navigateTo("/library", { replace: true });
    name.value = body.name ?? "";
    return body;
  } catch (failure) {
    // There is no list to show, now or after another try.
    if (failureStatus(failure) === 404)
      showError({ statusCode: 404, fatal: true });
    throw failure;
  }
}
</script>
