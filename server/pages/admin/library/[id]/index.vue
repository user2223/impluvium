<template>
  <div class="max-w-4xl">
    <div class="gap-4 sm:flex sm:items-start sm:justify-between">
      <div class="min-w-0">
        <h1 class="text-xl font-semibold text-zinc-100 break-words">
          {{ game.name }}
        </h1>
        <dl class="mt-2 flex flex-wrap gap-x-6 gap-y-1 text-sm text-zinc-400">
          <div class="flex min-w-0 gap-x-2">
            <dt>{{ $t("library.admin.overview.source") }}</dt>
            <dd class="text-zinc-300 break-words">{{ game.sourceName }}</dd>
          </div>
          <div class="flex min-w-0 gap-x-2">
            <dt>{{ $t("library.admin.sources.folder") }}</dt>
            <dd class="font-mono text-zinc-300 break-all">{{ game.folder }}</dd>
          </div>
        </dl>
      </div>
      <NuxtLink
        :to="`/store/${game.id}`"
        class="mt-4 inline-block shrink-0 rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold text-white shadow-sm hover:bg-zinc-700 sm:mt-0"
      >
        {{ $t("library.admin.openStore") }}
      </NuxtLink>
    </div>

    <!-- What is on its way can no longer be changed. -->
    <form class="mt-8 space-y-6" :inert="saving" @submit.prevent="() => save()">
      <div>
        <label
          for="game-name"
          class="block text-sm font-medium leading-6 text-zinc-100"
        >
          {{ $t("common.name") }}
        </label>
        <input
          id="game-name"
          v-model="draft.name"
          type="text"
          autocomplete="off"
          required
          maxlength="200"
          class="mt-2 block w-full rounded-md border-0 bg-zinc-800 px-3 py-1.5 text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
        />
      </div>
      <div>
        <label
          for="game-line"
          class="block text-sm font-medium leading-6 text-zinc-100"
        >
          {{ $t("library.admin.edit.line") }}
        </label>
        <p id="game-line-help" class="text-xs leading-5 text-zinc-400">
          {{ $t("library.admin.edit.lineHelp") }}
        </p>
        <input
          id="game-line"
          v-model="draft.shortDescription"
          type="text"
          autocomplete="off"
          maxlength="300"
          aria-describedby="game-line-help"
          class="mt-2 block w-full rounded-md border-0 bg-zinc-800 px-3 py-1.5 text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
        />
      </div>
      <div class="flex flex-wrap items-end gap-x-10 gap-y-6">
        <label class="text-sm font-medium leading-6 text-zinc-100">
          {{ $t("library.admin.edit.released") }}
          <input
            v-model="draft.released"
            type="date"
            max="9999-12-31"
            class="mt-2 block rounded-md border-0 bg-zinc-800 px-3 py-1.5 text-zinc-100 shadow-sm scheme-dark ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
          />
        </label>
        <label
          class="flex items-center gap-x-2 pb-1.5 text-sm font-medium leading-6 text-zinc-100"
        >
          <input
            v-model="draft.featured"
            type="checkbox"
            class="size-4 rounded border-zinc-700 bg-zinc-800 text-blue-600 focus:ring-blue-600"
          />
          {{ $t("library.admin.edit.featured") }}
        </label>
      </div>
      <div>
        <label
          for="game-text"
          class="block text-sm font-medium leading-6 text-zinc-100"
        >
          {{ $t("library.admin.edit.text") }}
        </label>
        <MarkdownEditor
          id="game-text"
          v-model="draft.description"
          :maxlength="100000"
          class="mt-2"
        />
      </div>

      <p v-if="problem" role="alert" class="text-sm text-red-500">
        {{ problem }}
      </p>
      <LoadingButton
        type="submit"
        class="inline-flex w-full shadow-sm sm:w-auto"
        :loading="saving"
        :disabled="!changed"
      >
        {{ changed ? $t("common.save") : $t("common.saved") }}
      </LoadingButton>
    </form>
  </div>
</template>

<script setup lang="ts">
import { failureText, readFailure } from "~/shared/api/error";
import type { AdminGame } from "~/shared/api/shapes/AdminGame";
import type { AdminGamePatch } from "~/shared/api/shapes/AdminGamePatch";
import { throwAccountLoadError } from "~/utils/account-load-error";

definePageMeta({
  layout: "admin",
});

const route = useRoute();
const { t } = useI18n();
const params = { id: route.params.id.toString() };

const { body } = await $registryFetch("GET /api/v1/admin/game/{id}", {
  params,
}).catch(throwAccountLoadError);
const game = shallowRef(body);

useHead({
  title: () => game.value.name,
});

/** What the form shows of a game. An empty day is none. */
const entered = (game: AdminGame) => ({
  name: game.name,
  shortDescription: game.shortDescription,
  description: game.description,
  released: game.released ?? "",
  featured: game.featured,
});
const draft = ref(entered(game.value));

/** Only what is different, so that others can change the rest meanwhile. */
const changes = computed(() => {
  const before = entered(game.value);
  const now = draft.value;
  return {
    ...(now.name !== before.name && { name: now.name }),
    ...(now.shortDescription !== before.shortDescription && {
      shortDescription: now.shortDescription,
    }),
    ...(now.description !== before.description && {
      description: now.description,
    }),
    ...(now.released !== before.released && { released: now.released || null }),
    ...(now.featured !== before.featured && { featured: now.featured }),
  } satisfies AdminGamePatch;
});
const changed = computed(() => Object.keys(changes.value).length > 0);

const saving = ref(false);
const problem = ref<string>();

function explained(failure: unknown) {
  const reading = readFailure(failure);
  const field =
    reading?.kind === "api" ? reading.error.fields?.at(0) : undefined;
  if (field?.code === "own_picture") {
    return t("library.admin.edit.ownPicture");
  }
  if (field?.field === "name") return t("library.admin.folders.nameInvalid");
  return failureText(failure, t("errors.unknown"));
}

async function save() {
  if (saving.value || !changed.value) return;
  saving.value = true;
  problem.value = undefined;
  try {
    const answer = await $registryFetch("PATCH /api/v1/admin/game/{id}", {
      params,
      body: changes.value,
    });
    game.value = answer.body;
    draft.value = entered(answer.body);
  } catch (failure) {
    problem.value = explained(failure);
  } finally {
    saving.value = false;
  }
}

useUnsavedWork({
  isUnsaved: () => changed.value,
  question: t("library.admin.edit.leave"),
});
</script>
