<template>
  <dl v-if="losses.length" class="text-sm text-zinc-300">
    <div
      v-for="[label, amount] in losses"
      :key="label"
      class="flex justify-between gap-x-4"
    >
      <dt>{{ label }}</dt>
      <dd class="font-semibold tabular-nums">
        {{ $n(amount, { maximumFractionDigits: 1 }) }}
      </dd>
    </div>
  </dl>
  <p v-else class="text-sm text-zinc-300">{{ $t("deletionImpact.none") }}</p>
</template>

<script setup lang="ts">
import type { PurgeImpact } from "~/shared/api/shapes/PurgeImpact";

/** What goes with something that is deleted for good. */
const props = defineProps<{ impact: PurgeImpact }>();

const { t } = useI18n();

const losses = computed(() => {
  const { impact } = props;
  const hours = Number(impact.playtimeSeconds) / 3600;
  const amounts: [string, number][] = [
    [t("deletionImpact.games"), impact.games],
    [t("deletionImpact.versions"), impact.versions],
    [t("deletionImpact.users"), impact.users],
    [t("deletionImpact.saveSlots"), impact.saveSlots],
    [t("deletionImpact.saveRevisions"), impact.saveRevisions],
    // A few seconds are not nothing.
    [t("deletionImpact.playtimeHours"), hours && Math.max(hours, 0.1)],
    [t("deletionImpact.screenshots"), impact.screenshots],
    [t("deletionImpact.collections"), impact.collections],
    [t("deletionImpact.devices"), impact.devices],
  ];
  return amounts.filter(([, amount]) => amount > 0);
});
</script>
