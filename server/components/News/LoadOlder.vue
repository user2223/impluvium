<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <div v-if="older" class="text-center">
    <LoadingButton :loading="loading" @click="load">
      {{ $t("news.loadOlder") }}
    </LoadingButton>
    <p v-if="problem" role="alert" class="mt-2 text-sm text-red-500">
      {{ problem }}
    </p>
  </div>
</template>

<script setup lang="ts">
import { sessionContext } from "~/composables/session-context";
import { failureText } from "~/shared/api/error";

const { t } = useI18n();
const older = useOlderNews();
const loading = ref(false);
const problem = ref<string>();

async function load() {
  if (loading.value) return;
  const { signal } = sessionContext();
  loading.value = true;
  problem.value = undefined;
  try {
    await fetchOlderNews();
  } catch (failure) {
    if (!signal.aborted) {
      problem.value = failureText(failure, t("errors.unknown"));
    }
  } finally {
    loading.value = false;
  }
}
</script>
