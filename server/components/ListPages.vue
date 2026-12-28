<template>
  <nav
    class="mt-4 flex flex-wrap items-center justify-between gap-4 text-sm text-zinc-400"
    :aria-label="$t('pages.title')"
  >
    <p>{{ $t("pages.range", { from, to, count }) }}</p>
    <ol v-if="pages > 1" class="flex flex-wrap items-center gap-1">
      <li v-for="(number, index) in numbers" :key="number">
        <span v-if="number > (numbers[index - 1] ?? 0) + 1" class="px-1">
          {{ $t("pages.gap") }}
        </span>
        <button
          type="button"
          :aria-current="number === page ? 'page' : undefined"
          :aria-label="$t('pages.page', [number])"
          class="min-w-9 rounded-md px-3 py-1.5 font-semibold"
          :class="
            number === page
              ? 'bg-blue-600 text-white'
              : 'bg-zinc-800 text-zinc-100 hover:bg-zinc-700'
          "
          @click="() => $emit('show', number)"
        >
          {{ number }}
        </button>
      </li>
    </ol>
  </nav>
</template>

<script setup lang="ts">
const { page, pages } = defineProps<{
  page: number;
  pages: number;
  /** The numbers of the first and the last entry on the page. */
  from: number;
  to: number;
  count: number;
}>();

defineEmits<{ show: [page: number] }>();

/** The first page, the last one, and those around the page that is shown. */
const numbers = computed(() => {
  const near = [1, page - 2, page - 1, page, page + 1, page + 2, pages];
  const real = near.filter((number) => number >= 1 && number <= pages);
  return [...new Set(real)];
});
</script>
