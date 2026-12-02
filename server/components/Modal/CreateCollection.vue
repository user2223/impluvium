<template>
  <ModalTemplate v-model="open">
    <template #default>
      <div>
        <DialogTitle as="h3" class="text-lg font-medium leading-6 text-white">
          {{ $t("library.collection.create") }}
        </DialogTitle>
        <p class="mt-1 text-zinc-400 text-sm">
          {{ $t("library.collection.createDesc") }}
        </p>
      </div>
      <div class="mt-2">
        <form @submit.prevent="() => createCollection()">
          <input
            v-model="collectionName"
            type="text"
            :placeholder="$t('library.collection.namePlaceholder')"
            class="block w-full rounded-md border-0 bg-zinc-800 py-1.5 text-white shadow-sm ring-1 ring-inset ring-zinc-700 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
          />
          <button class="hidden" type="submit" />
        </form>
      </div>
    </template>

    <template #buttons="{ close }">
      <LoadingButton
        :loading="createCollectionLoading"
        :disabled="!collectionName"
        class="w-full sm:w-fit"
        @click="() => createCollection()"
      >
        {{ $t("common.create") }}
      </LoadingButton>
      <button
        ref="cancelButtonRef"
        type="button"
        class="mt-3 inline-flex w-full justify-center rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-800 hover:bg-zinc-900 sm:mt-0 sm:w-auto"
        @click="() => close()"
      >
        {{ $t("cancel") }}
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import { ref } from "vue";
import { DialogTitle } from "@headlessui/vue";
import { $registryFetch } from "~/composables/request";
import { sessionContext } from "~/composables/session-context";
import { failureMessage, readFailure } from "~/shared/api/error";

const props = defineProps<{
  gameId?: string;
}>();

const emit = defineEmits<{
  created: [collectionId: string];
}>();

const open = defineModel<boolean>({ required: true });

const collectionName = ref("");
const createCollectionLoading = ref(false);
const collections = await useCollections();

async function createCollection() {
  if (!collectionName.value || createCollectionLoading.value) return;

  const { signal } = sessionContext();
  let failureTitle = "Failed to create collection";
  try {
    createCollectionLoading.value = true;

    // Create the collection
    const { body: response } = await $registryFetch("POST /api/v1/collection", {
      body: { name: collectionName.value },
    });

    // Add the game if provided
    if (props.gameId) {
      failureTitle = "Failed to add game to collection";
      const { body: entry } = await $registryFetch(
        "POST /api/v1/collection/{id}/entry",
        {
          params: { id: response.id },
          body: { id: props.gameId },
        },
      );
      response.entries.push(entry);
    }

    collections.value.push(response);

    // Reset and emit
    collectionName.value = "";
    open.value = false;

    emit("created", response.id);
  } catch (error) {
    if (
      !signal.aborted &&
      !(error instanceof DOMException && error.name === "AbortError")
    ) {
      createModal(
        ModalType.Notification,
        {
          title: failureTitle,
          description: failureMessage(readFailure(error)),
        },
        (_, close) => close(),
      );
    }
    throw error;
  } finally {
    createCollectionLoading.value = false;
  }
}
</script>
