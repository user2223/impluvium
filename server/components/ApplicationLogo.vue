<template>
  <template v-if="!mLogoObjectId">
    <DropLogo />
  </template>
  <template v-else>
    <img :src="useObject(mLogoObjectId)" :alt="`${serverName} logo`" />
  </template>
</template>

<script setup lang="ts">
import { $registryFetch } from "~/composables/request";
const { serverName, mLogoObjectId } = (await $registryFetch("GET /api/v1"))
  .body;
</script>
