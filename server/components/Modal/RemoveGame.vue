<template>
  <ModalTemplate :model-value="true" @update:model-value="() => close()">
    <template #default>
      <DialogTitle as="h3" class="text-lg font-bold font-display text-zinc-100">
        {{ $t("library.admin.overview.removeTitle", { name: game.name }) }}
      </DialogTitle>
      <p class="text-sm text-zinc-400">
        {{ $t("library.admin.overview.removeHelp", { folder: game.folder }) }}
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
        :disabled="busy"
        @click="() => close()"
      >
        {{ $t("cancel") }}
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import { DialogTitle } from "@headlessui/vue";
import { failureStatus, failureText } from "~/shared/api/error";
import type { AdminLibraryEntry } from "~/shared/api/shapes/AdminLibraryEntry";

const props = defineProps<{ game: AdminLibraryEntry }>();
const emit = defineEmits<{ close: []; removed: [] }>();

const { t } = useI18n();
const busy = ref(false);
const problem = ref<string>();

/** The list has to hear what became of a removal. */
function close() {
  if (!busy.value) emit("close");
}

async function remove() {
  if (busy.value) return;
  busy.value = true;
  problem.value = undefined;
  try {
    await $registryFetch("POST /api/v1/admin/game/{id}/archive", {
      params: { id: props.game.id },
      timeout: 15000,
    });
    emit("removed");
  } catch (failure) {
    // Its source may have been removed meanwhile.
    if (failureStatus(failure) === 404) emit("removed");
    else problem.value = failureText(failure, t("errors.unknown"));
  } finally {
    busy.value = false;
  }
}
</script>
