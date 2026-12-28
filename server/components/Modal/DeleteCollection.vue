<template>
  <ModalTemplate :model-value="true" @update:model-value="() => close()">
    <template #default>
      <DialogTitle as="h3" class="text-lg font-bold font-display text-zinc-100">
        {{ $t("library.collection.deleteTitle", { name }) }}
      </DialogTitle>
      <p class="text-sm text-zinc-400">
        {{ $t("library.collection.deleteHelp") }}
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
        {{ $t("common.delete") }}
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
import { $registryFetch } from "~/composables/request";
import { failureStatus, failureText } from "~/shared/api/error";

const { id, name } = defineProps<{ id: string; name: string }>();
const emit = defineEmits<{ close: []; deleted: [] }>();

const { t } = useI18n();
const busy = ref(false);
const problem = ref<string>();

/** The page has to hear what became of a deletion. */
function close() {
  if (!busy.value) emit("close");
}

async function remove() {
  if (busy.value) return;
  busy.value = true;
  problem.value = undefined;
  try {
    await $registryFetch("DELETE /api/v1/collection/{id}", { params: { id } });
    emit("deleted");
  } catch (failure) {
    // It may have been deleted in another window.
    if (failureStatus(failure) === 404) emit("deleted");
    else problem.value = failureText(failure, t("errors.unknown"));
  }
  busy.value = false;
}
</script>
