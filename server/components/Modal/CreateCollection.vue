<template>
  <ModalTemplate :model-value="true" @update:model-value="() => close()">
    <template #default>
      <DialogTitle as="h3" class="text-lg font-bold font-display text-zinc-100">
        {{ $t("library.collection.create") }}
      </DialogTitle>
      <p class="text-sm text-zinc-400">
        {{ $t("library.collection.createDesc") }}
      </p>
      <form @submit.prevent="() => create()">
        <label class="block text-sm font-medium text-zinc-100">
          {{ $t("common.name") }}
          <input
            v-model="name"
            type="text"
            maxlength="100"
            autocomplete="off"
            class="mt-1 block w-full rounded-md border-0 bg-zinc-800 px-3 py-1.5 text-sm text-zinc-100 ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600"
          />
        </label>
      </form>
      <p v-if="problem" role="alert" class="text-sm text-red-600">
        {{ problem }}
      </p>
    </template>
    <template #buttons>
      <LoadingButton
        :loading="busy"
        :disabled="!name.trim()"
        @click="() => create()"
      >
        {{ $t("common.create") }}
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
import { failureText } from "~/shared/api/error";

const emit = defineEmits<{ close: []; created: [id: string] }>();

const { t } = useI18n();
const name = ref("");
const busy = ref(false);
const problem = ref<string>();

/** The page has to hear of a collection that is on its way. */
function close() {
  if (!busy.value) emit("close");
}

async function create() {
  if (busy.value || !name.value.trim()) return;
  busy.value = true;
  problem.value = undefined;
  try {
    const { body } = await $registryFetch("POST /api/v1/collection", {
      body: { name: name.value },
    });
    emit("created", body.id);
  } catch (failure) {
    problem.value = failureText(failure, t("errors.unknown"));
  }
  busy.value = false;
}
</script>
