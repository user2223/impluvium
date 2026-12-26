<template>
  <ModalTemplate :model-value="true" @update:model-value="emit('close')">
    <template #default>
      <DialogTitle as="h3" class="text-lg font-bold font-display text-zinc-100">
        {{ $t("library.admin.sources.removeTitle", { name: source.name }) }}
      </DialogTitle>
      <template v-if="source.games > 0">
        <p class="text-sm font-bold text-zinc-200">
          {{
            $t(
              "library.admin.sources.removeGames",
              [source.games],
              source.games,
            )
          }}
        </p>
        <p class="text-sm text-zinc-400">
          {{
            $t("library.admin.sources.removeHelp", { folder: source.folder })
          }}
        </p>
        <p class="text-sm text-zinc-400">
          {{ $t("library.admin.sources.removeMoved") }}
        </p>
      </template>
      <p v-else class="text-sm text-zinc-400">
        {{ $t("library.admin.sources.removeEmpty") }}
      </p>
      <p v-if="problem" role="alert" class="text-sm text-red-600">
        {{ problem }}
      </p>
    </template>
    <template #buttons>
      <LoadingButton
        :loading="busy"
        class="bg-red-600 text-white hover:bg-red-500"
        @click="() => remove()"
      >
        {{ $t("common.remove") }}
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
import { failureStatus, failureText } from "~/shared/api/error";
import type { LibrarySource } from "~/shared/api/shapes/LibrarySource";

const props = defineProps<{ source: LibrarySource }>();
const emit = defineEmits<{ close: []; removed: [] }>();

const { t } = useI18n();
const busy = ref(false);
const problem = ref<string>();

async function remove() {
  if (busy.value) return;
  busy.value = true;
  problem.value = undefined;
  try {
    await $registryFetch("POST /api/v1/admin/library/sources/{id}/archive", {
      params: { id: props.source.id },
      timeout: 15000,
    });
    emit("removed");
  } catch (failure) {
    // It is gone, perhaps because only the last answer got lost.
    if (failureStatus(failure) === 404) emit("removed");
    else problem.value = failureText(failure, t("errors.unknown"));
  } finally {
    busy.value = false;
  }
}
</script>
