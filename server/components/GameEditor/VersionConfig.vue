<template>
  <li class="p-3 bg-zinc-800 ring-1 ring-zinc-700 shadow rounded-lg space-y-2">
    <div class="flex justify-between">
      <h1
        v-if="!isSetup(props.config)"
        class="font-semibold text-zinc-300 text-md"
      >
        {{ props.config.name }}
      </h1>
      <span class="flex items-center">
        <component
          :is="PLATFORM_ICONS[props.config.platform]"
          alt=""
          class="size-5 flex-shrink-0 text-blue-600"
        />
        <span class="ml-2 block truncate text-zinc-100 text-sm font-bold">{{
          props.config.platform
        }}</span>
      </span>
    </div>
    <div
      class="inline-flex gap-x-1 items-center bg-zinc-950 text-zinc-400 mono rounded-md p-2"
    >
      <p>{{ props.config.command }}</p>
    </div>
    <EmulatorWidget
      v-if="!isSetup(props.config) && props.config.emulator"
      :emulator="{
        launchId: props.config.launchId,
        gameName: props.config.emulator.gameVersion.game.mName,
        gameIcon: props.config.emulator.gameVersion.game.mIconObjectId,
        versionName: (props.config.emulator.gameVersion.displayName ??
          props.config.emulator.gameVersion.versionPath)!,
        launchName: props.config.emulator.name,
        platform: props.config.emulator.platform,
      }"
    />
  </li>
</template>

<script setup lang="ts">
import type { AdminLaunchDetail, AdminSetup } from "~/shared/api/shapes";

const props = defineProps<{
  config: AdminSetup | AdminLaunchDetail;
}>();

function isSetup(v: typeof props.config): v is AdminSetup {
  return Object.prototype.hasOwnProperty.call(v, "setupId");
}
</script>
