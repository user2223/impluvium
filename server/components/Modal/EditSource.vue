<template>
  <ModalTemplate :model-value="true" @update:model-value="emit('close')">
    <template #default>
      <DialogTitle as="h3" class="text-lg font-bold font-display text-zinc-100">
        {{
          source
            ? $t("library.admin.sources.changeTitle")
            : $t("library.admin.sources.add")
        }}
      </DialogTitle>
      <form class="mt-2 space-y-4" @submit.prevent="() => save()">
        <div>
          <label
            for="source-name"
            class="block text-sm font-medium leading-6 text-zinc-100"
          >
            {{ $t("common.name") }}
          </label>
          <input
            id="source-name"
            v-model="name"
            type="text"
            autocomplete="off"
            required
            class="mt-2 block w-full rounded-md border-0 bg-zinc-800 px-3 py-1.5 text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
          />
        </div>
        <div>
          <label
            for="source-folder"
            class="block text-sm font-medium leading-6 text-zinc-100"
          >
            {{ $t("library.admin.sources.folder") }}
          </label>
          <p id="source-folder-help" class="text-xs leading-5 text-zinc-400">
            {{
              $t("library.admin.sources.folderHelp", { dir: place.libraryDir })
            }}
          </p>
          <input
            id="source-folder"
            v-model="folder"
            type="text"
            autocomplete="off"
            spellcheck="false"
            required
            :placeholder="place.libraryDir"
            aria-describedby="source-folder-help"
            class="mt-2 block w-full rounded-md border-0 bg-zinc-800 px-3 py-1.5 font-mono text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 placeholder:text-zinc-500 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
          />
          <p v-if="source" class="mt-2 text-xs leading-5 text-zinc-400">
            {{ $t("library.admin.sources.moveHelp") }}
          </p>
        </div>
        <button type="submit" class="hidden" />
      </form>
      <p v-if="problem" role="alert" class="mt-3 text-sm text-red-600">
        {{ problem }}
      </p>
    </template>
    <template #buttons>
      <LoadingButton :loading="busy" @click="() => save()">
        {{ $t("common.save") }}
      </LoadingButton>
      <button
        type="button"
        class="inline-flex items-center rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold font-display text-white hover:bg-zinc-700"
        @click="() => emit('close')"
      >
        {{ $t("cancel") }}
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import { DialogTitle } from "@headlessui/vue";
import type { LibrarySource } from "~/shared/api/shapes/LibrarySource";
import type { LibrarySourceSaved } from "~/shared/api/shapes/LibrarySourceSaved";

/** Without a source it adds one. */
const props = defineProps<{ source?: LibrarySource; place: LibraryPlace }>();
const emit = defineEmits<{ close: []; saved: [] }>();

const { t } = useI18n();
const { ofFailure } = useSourceProblem(props.place);
const name = ref(props.source?.name ?? "");
const folder = ref(props.source?.folder ?? "");
const busy = ref(false);
const problem = ref<string>();

function inUse({ by, name }: Extract<LibrarySourceSaved, { status: "inUse" }>) {
  return {
    source: t("library.admin.sources.usedBySource", { name }),
    removedSource: t("library.admin.sources.usedByRemovedSource", { name }),
    game: t("library.admin.sources.usedByGame", { name }),
    innerSource: t("library.admin.sources.usedByInnerSource", { name }),
  }[by];
}

async function save() {
  if (busy.value) return;
  busy.value = true;
  problem.value = undefined;
  const fields = { name: name.value, folder: folder.value };
  try {
    const { body } = props.source
      ? await $registryFetch("PATCH /api/v1/admin/library/sources", {
          body: { id: props.source.id, ...fields },
          timeout: DRIVE_TIMEOUT,
        })
      : await $registryFetch("POST /api/v1/admin/library/sources", {
          body: fields,
          timeout: DRIVE_TIMEOUT,
        });
    if (body.status === "saved") emit("saved");
    else problem.value = inUse(body);
  } catch (failure) {
    problem.value = ofFailure(failure, t("library.admin.sources.nameInvalid"));
  } finally {
    busy.value = false;
  }
}
</script>
