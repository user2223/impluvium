<template>
  <section>
    <h2 class="text-xl font-semibold font-display text-zinc-100">
      {{ $t("store.pictures") }}
    </h2>
    <ul class="-mx-0.5 mt-4 flex snap-x gap-3 overflow-x-auto p-0.5 pb-3">
      <li
        v-for="(picture, index) in pictures"
        :key="`${index} ${picture}`"
        class="w-72 shrink-0 snap-start sm:w-96"
      >
        <button
          type="button"
          :aria-label="$t('store.showPicture', [index + 1])"
          class="block w-full rounded-lg focus-visible:outline-2 focus-visible:outline-blue-600"
          @click="() => (shown = picture)"
        >
          <img
            loading="lazy"
            decoding="async"
            alt=""
            :src="useObject(picture)"
            class="aspect-video w-full rounded-lg bg-zinc-800 object-cover ring-1 ring-inset ring-zinc-700"
          />
        </button>
      </li>
    </ul>
    <Dialog
      :open="shown !== undefined"
      class="relative z-50"
      @close="() => (shown = undefined)"
    >
      <div class="fixed inset-0 bg-zinc-950/90" aria-hidden="true" />
      <div class="fixed inset-0 flex items-center justify-center p-4">
        <DialogPanel class="flex max-h-full max-w-full flex-col items-end">
          <DialogTitle class="sr-only">{{ $t("store.pictures") }}</DialogTitle>
          <button
            type="button"
            class="mb-2 rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold text-white hover:bg-zinc-700"
            @click="() => (shown = undefined)"
          >
            {{ $t("common.close") }}
          </button>
          <img
            v-if="shown"
            :src="useObject(shown)"
            alt=""
            class="min-h-0 max-w-full rounded-lg object-contain"
          />
        </DialogPanel>
      </div>
    </Dialog>
  </section>
</template>

<script setup lang="ts">
import { Dialog, DialogPanel, DialogTitle } from "@headlessui/vue";

defineProps<{ pictures: string[] }>();
const shown = ref<string>();
</script>
