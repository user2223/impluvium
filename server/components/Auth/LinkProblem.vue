<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <div class="mt-6 space-y-6">
    <p role="alert" class="text-sm leading-6 text-zinc-400">{{ problem }}</p>
    <LoadingButton v-if="retry" :loading="loading" @click="tryAgain">{{
      $t("auth.link.retry")
    }}</LoadingButton>
    <NuxtLink
      v-else
      to="/auth/signin"
      class="text-sm font-semibold text-blue-500 hover:text-blue-400"
      >{{ $t("auth.signin.signin") }}</NuxtLink
    >
  </div>
</template>

<script setup lang="ts">
const { problem = undefined, retry } = defineProps<{
  problem?: string;
  /** Opens the link again, if that can help. */
  retry: false | (() => Promise<void>);
}>();

const loading = ref(false);
async function tryAgain() {
  if (!retry || loading.value) return;
  loading.value = true;
  await retry();
  loading.value = false;
}
</script>
