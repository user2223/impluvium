<template>
  <div class="flex grow flex-col gap-y-5 overflow-y-auto px-6 py-4">
    <span class="inline-flex items-center gap-x-2 font-semibold text-zinc-100">
      <UserIcon class="size-5" /> {{ $t("account.title") }}
    </span>
    <nav class="flex flex-1 flex-col">
      <ul role="list" class="flex flex-1 flex-col gap-y-7">
        <li>
          <ul role="list" class="-mx-2 space-y-1">
            <li v-for="(item, itemIdx) in navigation" :key="item.route">
              <NuxtLink
                :href="item.route"
                :class="[
                  itemIdx == currentPageIndex
                    ? 'bg-zinc-800 text-white'
                    : 'text-zinc-400 hover:bg-zinc-800 hover:text-white',
                  'group flex gap-x-3 rounded-md p-2 text-sm/6 font-semibold',
                ]"
              >
                <component
                  :is="item.icon"
                  class="size-6 shrink-0"
                  aria-hidden="true"
                />
                {{ item.label }}
              </NuxtLink>
            </li>
          </ul>
        </li>
      </ul>
    </nav>
  </div>
</template>

<script setup lang="ts">
import { HomeIcon } from "@heroicons/vue/24/outline";
import { UserIcon } from "@heroicons/vue/24/solid";
import type { Component } from "vue";

const { t } = useI18n();

const navigation: Ref<(NavigationItem & { icon: Component })[]> = computed(
  () => [
    {
      label: t("account.home.title"),
      route: "/account",
      icon: HomeIcon,
      prefix: "/account",
    },
  ],
);

const currentPageIndex = useCurrentNavigationIndex(navigation.value);
</script>
