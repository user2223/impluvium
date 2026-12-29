<template>
  <fieldset>
    <legend class="text-sm font-medium leading-6 text-zinc-100">
      {{ $t("library.admin.edit.images") }}
    </legend>
    <p class="text-xs leading-5 text-zinc-400">
      {{ $t("library.admin.edit.imagesHelp", { most }) }}
    </p>
    <ol class="mt-2 flex flex-wrap gap-3 empty:hidden">
      <li
        v-for="(picture, index) in pictures"
        :key="`${index} ${picture}`"
        class="w-52"
      >
        <img
          :src="useObject(picture)"
          :alt="$t('library.admin.edit.image', [index + 1])"
          class="aspect-video w-full rounded-lg bg-zinc-800 object-cover ring-1 ring-inset ring-zinc-700"
        />
        <div class="mt-1 flex items-center gap-1 text-sm">
          <button
            type="button"
            :disabled="index === 0"
            :aria-label="$t('library.admin.edit.imageForward', [index + 1])"
            class="rounded-md p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
            @click="() => move(index, index - 1)"
          >
            <ArrowLeftIcon class="size-5" aria-hidden="true" />
          </button>
          <button
            type="button"
            :disabled="index === pictures.length - 1"
            :aria-label="$t('library.admin.edit.imageBack', [index + 1])"
            class="rounded-md p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
            @click="() => move(index, index + 1)"
          >
            <ArrowRightIcon class="size-5" aria-hidden="true" />
          </button>
          <button
            type="button"
            :aria-label="$t('library.admin.edit.imageRemove', [index + 1])"
            class="ml-auto rounded-md px-2 py-1 font-semibold text-red-400 hover:text-red-300"
            @click="() => remove(index)"
          >
            {{ $t("common.remove") }}
          </button>
        </div>
      </li>
    </ol>
    <PictureChoice
      class="mt-3"
      multiple
      :disabled="pictures.length >= most"
      @choose="(chosen) => emit('choose', chosen)"
    >
      {{ $t("library.admin.edit.addPictures") }}
    </PictureChoice>
  </fieldset>
</template>

<script setup lang="ts">
import { ArrowLeftIcon, ArrowRightIcon } from "@heroicons/vue/24/outline";

const pictures = defineModel<string[]>({ required: true });
defineProps<{ most: number }>();
const emit = defineEmits<{ choose: [pictures: File[]] }>();

function move(from: number, to: number) {
  const next = [...pictures.value];
  next.splice(to, 0, ...next.splice(from, 1));
  pictures.value = next;
}

function remove(index: number) {
  pictures.value = pictures.value.filter((_, other) => other !== index);
}
</script>
