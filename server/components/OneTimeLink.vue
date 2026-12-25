<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <div class="rounded-md bg-blue-600/10 p-4">
    <p class="text-sm font-medium text-zinc-100"><slot /></p>
    <p class="mt-1 text-sm text-zinc-400">{{ $t("oneTimeLink.hint") }}</p>
    <div class="mt-3 flex flex-wrap items-center gap-3">
      <input
        :value="link"
        :aria-label="$t('oneTimeLink.label')"
        readonly
        class="min-w-0 grow rounded-md border-0 py-1.5 px-3 bg-zinc-800 text-zinc-100 ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
        @focus="(event) => (event.target as HTMLInputElement).select()"
      />
      <LoadingButton
        v-if="canCopy"
        type="button"
        :loading="false"
        @click="copy"
        >{{
          copied ? $t("oneTimeLink.copied") : $t("oneTimeLink.copy")
        }}</LoadingButton
      >
      <button
        type="button"
        class="text-sm font-semibold text-zinc-400 hover:text-zinc-300"
        @click="emit('done')"
      >
        {{ $t("oneTimeLink.done") }}
      </button>
    </div>
  </div>
</template>

<script setup lang="ts">
const { link } = defineProps<{ link: string }>();
const emit = defineEmits<{ done: [] }>();

// Browsers have no clipboard on a page without HTTPS.
const canCopy = window.isSecureContext;
const copied = ref(false);
async function copy() {
  await navigator.clipboard.writeText(link);
  copied.value = true;
}
</script>
