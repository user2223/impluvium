<template>
  <fieldset>
    <legend class="text-sm font-medium leading-6 text-zinc-100">
      {{ label }}
    </legend>
    <p class="text-xs leading-5 text-zinc-400">{{ help }}</p>
    <div class="mt-2 flex flex-wrap items-end gap-3">
      <img
        v-if="picture"
        :src="useObject(picture)"
        :alt="label"
        class="rounded-lg bg-zinc-800 object-cover ring-1 ring-inset ring-zinc-700"
        :class="shape"
      />
      <div
        v-else
        class="rounded-lg border-2 border-dashed border-zinc-700"
        :class="shape"
      />
      <div class="flex flex-wrap gap-2">
        <PictureChoice @choose="([chosen]) => chosen && emit('choose', chosen)">
          {{ $t("library.admin.edit.choosePicture") }}
          <span class="sr-only">{{ $t("chars.srComma", [label]) }}</span>
        </PictureChoice>
        <button
          v-if="picture"
          type="button"
          class="rounded-md px-3 py-2 text-sm font-semibold text-red-400 hover:text-red-300"
          @click="() => emit('remove')"
        >
          {{ $t("common.remove") }}
          <span class="sr-only">{{ $t("chars.srComma", [label]) }}</span>
        </button>
      </div>
    </div>
  </fieldset>
</template>

<script setup lang="ts">
defineProps<{
  label: string;
  help: string;
  picture: string | null;
  /** The classes that give the picture and its empty place their size. */
  shape: string;
}>();
const emit = defineEmits<{ choose: [picture: File]; remove: [] }>();
</script>
