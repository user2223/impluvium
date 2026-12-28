<template>
  <section class="max-w-prose">
    <template v-if="lists">
      <button
        type="button"
        :aria-pressed="lists.library.hasGame"
        :disabled="busy"
        class="inline-flex items-center gap-x-2 rounded-md px-4 py-2 font-semibold text-white disabled:opacity-60"
        :class="
          lists.library.hasGame
            ? 'bg-zinc-800 enabled:hover:bg-zinc-700'
            : 'bg-blue-600 enabled:hover:bg-blue-500'
        "
        @click="() => change(undefined, !lists?.library.hasGame)"
      >
        {{
          lists.library.hasGame ? $t("library.inLib") : $t("library.addToLib")
        }}
        <CheckIcon
          v-if="lists.library.hasGame"
          class="size-5"
          aria-hidden="true"
        />
        <PlusIcon v-else class="size-5" aria-hidden="true" />
      </button>

      <fieldset class="mt-6">
        <legend class="text-sm font-semibold text-zinc-100">
          {{ $t("library.collection.collections") }}
        </legend>
        <ul class="mt-2 flex flex-wrap gap-2 empty:hidden">
          <li v-for="{ id, name, hasGame } in lists.collections" :key="id">
            <label
              class="flex items-center gap-x-2 rounded-md bg-zinc-800 px-3 py-1.5 text-sm text-zinc-100 hover:bg-zinc-700"
            >
              <input
                type="checkbox"
                :checked="hasGame"
                :disabled="busy"
                class="rounded-sm border-zinc-600 bg-zinc-900 text-blue-600"
                @click.prevent="() => change(id, !hasGame)"
              />
              <span class="break-words">{{ name }}</span>
            </label>
          </li>
        </ul>
        <button
          type="button"
          :disabled="busy"
          class="mt-3 text-sm text-blue-400 hover:text-blue-300"
          @click="() => (creating = true)"
        >
          {{ $t("library.collection.addToNew") }}
        </button>
      </fieldset>
    </template>
    <p v-if="problem" role="alert" class="mt-3 text-sm text-red-600">
      {{ problem }}
      <button
        v-if="!lists"
        type="button"
        class="ml-2 text-blue-400 hover:text-blue-300"
        @click="() => load()"
      >
        {{ $t("games.tryAgain") }}
      </button>
    </p>
    <ModalCreateCollection
      v-if="creating"
      @close="creating = false"
      @created="(id) => created(id)"
    />
  </section>
</template>

<script setup lang="ts">
import { CheckIcon, PlusIcon } from "@heroicons/vue/24/solid";
import { $registryFetch } from "~/composables/request";
import { failureText } from "~/shared/api/error";
import type { CollectionOverview } from "~/shared/api/shapes/CollectionOverview";

const { game } = defineProps<{
  /** The id of the game that goes into the lists or out of them. */
  game: string;
}>();

const { t } = useI18n();
const lists = ref<CollectionOverview>();
const busy = ref(false);
const creating = ref(false);
const problem = ref<string>();

/** What the server says counts, also after a change that failed. */
async function read() {
  try {
    const { body } = await $registryFetch("GET /api/v1/collection", {
      query: { game },
    });
    lists.value = body;
  } catch (failure) {
    // Old marks would be misleading. Without them there is another try.
    lists.value = undefined;
    throw failure;
  }
}

async function run(steps: () => Promise<void>) {
  if (busy.value) return;
  busy.value = true;
  problem.value = undefined;
  try {
    await steps();
  } catch (failure) {
    problem.value = failureText(failure, t("errors.unknown"));
  }
  busy.value = false;
}

const load = () => run(read);

/** Without a collection it is about the library. */
async function send(collection: string | undefined, wanted: boolean) {
  const body = { id: game };
  if (collection === undefined) {
    await (wanted
      ? $registryFetch("POST /api/v1/collection/default/entry", { body })
      : $registryFetch("DELETE /api/v1/collection/default/entry", { body }));
    return;
  }
  const options = { params: { id: collection }, body };
  await (wanted
    ? $registryFetch("POST /api/v1/collection/{id}/entry", options)
    : $registryFetch("DELETE /api/v1/collection/{id}/entry", options));
}

const change = (collection: string | undefined, wanted: boolean) =>
  run(async () => {
    try {
      await send(collection, wanted);
    } finally {
      await read();
    }
  });

async function created(id: string) {
  creating.value = false;
  await change(id, true);
}

await load();
</script>
