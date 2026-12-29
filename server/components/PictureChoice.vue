<template>
  <label
    class="inline-flex cursor-pointer items-center rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold text-white shadow-sm hover:bg-zinc-700 has-disabled:cursor-default has-disabled:opacity-50 has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-blue-600"
  >
    <slot />
    <input
      type="file"
      accept="image/jpeg,image/png,image/webp"
      :multiple="multiple"
      :disabled="disabled"
      class="sr-only"
      @change="(event) => choose(event)"
    />
  </label>
</template>

<script setup lang="ts">
defineProps<{ multiple?: boolean; disabled?: boolean }>();
const emit = defineEmits<{ choose: [pictures: File[]] }>();

function choose(event: Event) {
  const input = event.target as HTMLInputElement;
  const pictures = [...(input.files ?? [])];
  // The same file can be chosen again after something went wrong.
  input.value = "";
  if (pictures.length > 0) emit("choose", pictures);
}
</script>
