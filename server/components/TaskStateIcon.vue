<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <CheckCircleIcon
    v-if="state === 'succeeded'"
    class="size-5 shrink-0 text-green-600"
  />
  <XMarkIcon
    v-else-if="state === 'failed'"
    class="size-5 shrink-0 text-red-600"
  />
  <div
    v-else
    class="m-1 size-2 shrink-0 animate-pulse rounded-full bg-blue-600"
  />
</template>

<script setup lang="ts">
import { CheckCircleIcon, XMarkIcon } from "@heroicons/vue/24/solid";
import type { AdminTaskState } from "~/shared/api/shapes";

defineProps<{ state: AdminTaskState }>();
</script>
