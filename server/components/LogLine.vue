<template>
  <span class="text-xs font-mono text-zinc-400 inline-flex items-top gap-x-2"
    ><span class="text-zinc-500">{{ line.time }}</span>
    <span
      :class="[
        colours[line.level] || 'text-green-400',
        'uppercase font-display font-semibold',
      ]"
      >{{ line.level }}</span
    >
    <pre class="mt-[1px]">{{ line.message }}</pre>
  </span>
</template>

<script setup lang="ts">
import type { AdminTaskLine } from "~/shared/api/shapes";

defineProps<{ line: AdminTaskLine }>();

const colours: { [key: string]: string } = {
  info: "text-blue-400",
  warn: "text-yellow-400",
  error: "text-red-400",
};
</script>
