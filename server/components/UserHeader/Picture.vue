<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <img
    v-if="objectId"
    :src="useObject(objectId)"
    class="w-5 h-5 rounded-sm"
    alt=""
  />
  <UserCircleIcon v-else class="w-5 h-5" aria-hidden="true" />
</template>

<script setup lang="ts">
import { UserCircleIcon } from "@heroicons/vue/24/outline";
import { useObject } from "~/composables/objects";

defineProps<{ objectId: string | null }>();
</script>
