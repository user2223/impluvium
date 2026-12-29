<!-- eslint-disable vue/no-v-html -->
<template>
  <div class="mx-auto w-full max-w-7xl px-4 py-10 sm:px-6 lg:px-8">
    <img
      v-if="game.banner"
      :src="useObject(game.banner)"
      alt=""
      class="mb-8 h-48 w-full rounded-xl bg-zinc-800 object-cover md:h-80"
    />
    <div class="gap-8 sm:flex">
      <img
        v-if="game.cover"
        :src="useObject(game.cover)"
        alt=""
        class="mb-6 aspect-2/3 w-40 shrink-0 self-start rounded-lg bg-zinc-800 object-cover ring-1 ring-inset ring-zinc-700 md:w-56"
      />
      <div class="min-w-0 grow">
        <h1
          class="border-b border-zinc-800 pb-4 text-3xl font-bold font-display text-zinc-100 break-words md:text-5xl"
        >
          {{ game.name }}
        </h1>
        <p
          v-if="game.shortDescription"
          class="mt-4 max-w-prose text-lg text-zinc-300 break-words"
        >
          {{ game.shortDescription }}
        </p>
        <ul class="mt-4 flex flex-wrap gap-x-6 gap-y-1 text-sm text-zinc-400">
          <li v-if="game.released">
            <time :datetime="game.released">
              {{ $t("store.released", { date: day(game.released) }) }}
            </time>
          </li>
          <li>
            <time :datetime="game.added">
              {{
                $t("store.added", { date: $d(new Date(game.added), "short") })
              }}
            </time>
          </li>
          <li v-if="user?.admin">
            <NuxtLink
              :to="`/admin/library/${game.id}`"
              class="text-blue-400 hover:text-blue-300"
            >
              {{ $t("common.edit") }}
            </NuxtLink>
          </li>
        </ul>
        <p class="mt-6 max-w-prose text-zinc-400">
          {{ $t("store.noDownload") }}
        </p>
        <GameLists class="mt-8" :game="game.id" />
      </div>
    </div>
    <GameGallery
      v-if="game.images.length > 0"
      class="mt-10"
      :pictures="game.images"
    />
    <section v-if="game.description" class="mt-10">
      <h2 class="text-xl font-semibold font-display text-zinc-100">
        {{ $t("store.about") }}
      </h2>
      <div
        class="prose prose-invert prose-a:text-blue-400 mt-4 max-w-prose break-words"
        v-html="description"
      />
    </section>
  </div>
</template>

<script setup lang="ts">
import { micromark } from "micromark";
import { throwAccountLoadError } from "~/utils/account-load-error";

const route = useRoute();
const { d } = useI18n();
const user = useUser();

const { body: game } = await $registryFetch("GET /api/v1/games/{id}", {
  params: { id: route.params.id.toString() },
}).catch(throwAccountLoadError);

// By default micromark leaves out HTML and links that run a script.
const description = micromark(game.description);

/** A day has no time zone. Another one than UTC could show the day before. */
const day = (value: string) =>
  d(new Date(value), { key: "short", timeZone: "UTC" });

useHead({
  title: game.name,
});
</script>
