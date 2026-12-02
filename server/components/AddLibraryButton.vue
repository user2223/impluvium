<template>
  <div
    class="inline-flex w-full group hover:scale-105 transition-all duration-200"
  >
    <LoadingButton
      :loading="isLibraryLoading"
      :style="'none'"
      class="transition w-full inline-flex items-center justify-center h-full gap-x-2 rounded-none rounded-l-md bg-white/10 hover:bg-white/20 text-zinc-100 backdrop-blur px-5 py-3 active:scale-95"
      @click="() => toggleLibrary()"
    >
      {{ inLibrary ? $t("library.inLib") : $t("library.addToLib") }}
      <CheckIcon v-if="inLibrary" class="-mr-0.5 h-5 w-5" aria-hidden="true" />
      <PlusIcon v-else class="-mr-0.5 h-5 w-5" aria-hidden="true" />
    </LoadingButton>

    <!-- Collections dropdown -->
    <Menu as="div" class="relative">
      <MenuButton
        as="div"
        class="transition cursor-pointer inline-flex items-center rounded-r-md h-full ml-[2px] bg-white/10 hover:bg-white/20 backdrop-blur py-3.5 px-2 justify-center focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white/20"
      >
        <ChevronDownIcon class="h-5 w-5 text-white" aria-hidden="true" />
      </MenuButton>
      <transition
        enter-active-class="transition ease-out duration-100"
        enter-from-class="transform opacity-0 scale-95"
        enter-to-class="transform opacity-100 scale-100"
        leave-active-class="transition ease-in duration-75"
        leave-from-class="transform opacity-100 scale-100"
        leave-to-class="transform opacity-0 scale-95"
      >
        <MenuItems
          class="absolute right-0 z-50 mt-2 w-72 origin-top-right rounded-md bg-zinc-800/90 backdrop-blur shadow-lg focus:outline-none"
        >
          <div class="p-2">
            <div
              class="font-display uppercase px-3 py-2 text-sm font-semibold text-zinc-500"
            >
              {{ $t("library.collection.collections") }}
            </div>
            <div
              class="flex flex-col gap-y-2 py-1 max-h-[150px] overflow-y-auto"
            >
              <div
                v-if="collections.length === 0"
                class="px-3 py-2 text-sm text-zinc-500"
              >
                {{ $t("library.collection.noCollections") }}
              </div>
              <MenuItem
                v-for="(collection, collectionIdx) in collections"
                :key="collection.id"
                v-slot="{ active }"
              >
                <button
                  :class="[
                    active ? 'bg-zinc-700/90' : '',
                    'group flex w-full items-center justify-between rounded-md px-3 py-2 text-sm text-zinc-200',
                  ]"
                  @click="() => toggleCollection(collection.id)"
                >
                  <span>{{ collection.name }}</span>
                  <CheckIcon
                    v-if="inCollections[collectionIdx]"
                    class="h-5 w-5 text-blue-400"
                    aria-hidden="true"
                  />
                </button>
              </MenuItem>
            </div>
            <div class="border-t border-zinc-700 pt-1">
              <LoadingButton
                :loading="false"
                class="w-full"
                @click="createCollectionModal = true"
              >
                <PlusIcon class="mr-2 h-4 w-4" />
                {{ $t("library.collection.addToNew") }}
              </LoadingButton>
            </div>
          </div>
        </MenuItems>
      </transition>
    </Menu>
  </div>

  <ModalCreateCollection
    v-model="createCollectionModal"
    :game-id="props.gameId"
  />
</template>

<script setup lang="ts">
import { PlusIcon, ChevronDownIcon, CheckIcon } from "@heroicons/vue/24/solid";
import { Menu, MenuButton, MenuItems, MenuItem } from "@headlessui/vue";
import { $registryFetch } from "~/composables/request";
import { sessionContext } from "~/composables/session-context";
import { failureMessage, readFailure } from "~/shared/api/error";

const props = defineProps<{
  gameId: string;
}>();

const isLibraryLoading = ref(false);

const { t } = useI18n();
const createCollectionModal = ref(false);
const collections = await useCollections();
const library = await useLibrary();

const inLibrary = computed(
  () => library.value.entries.findIndex((e) => e.gameId == props.gameId) != -1,
);
const inCollections = computed(() =>
  collections.value.map(
    (e) => e.entries.findIndex((e) => e.gameId == props.gameId) != -1,
  ),
);

async function toggleLibrary() {
  isLibraryLoading.value = true;
  try {
    const { signal } = sessionContext();
    const options = { body: { id: props.gameId } };
    const mutation = inLibrary.value
      ? $registryFetch("DELETE /api/v1/collection/default/entry", options)
      : $registryFetch("POST /api/v1/collection/default/entry", options);
    await mutation.catch((error: unknown) => showEntryFailure(error, signal));
    await refreshLibrary();
  } finally {
    isLibraryLoading.value = false;
  }
}

async function toggleCollection(id: string) {
  const collection = collections.value.find((e) => e.id == id);
  if (!collection) return;
  const index = collection.entries.findIndex((e) => e.gameId == props.gameId);

  const { signal } = sessionContext();
  const options = { params: { id }, body: { id: props.gameId } };
  const mutation =
    index == -1
      ? $registryFetch("POST /api/v1/collection/{id}/entry", options)
      : $registryFetch("DELETE /api/v1/collection/{id}/entry", options);
  await mutation.catch((error: unknown) => showEntryFailure(error, signal));
  await refreshCollection(id);
}

function showEntryFailure(error: unknown, signal: AbortSignal): never {
  if (
    !signal.aborted &&
    !(error instanceof DOMException && error.name === "AbortError")
  ) {
    createModal(
      ModalType.Notification,
      {
        title: t("errors.library.add.title"),
        description: failureMessage(readFailure(error)),
      },
      (_, close) => close(),
    );
  }
  throw error;
}
</script>
