<template>
  <li v-if="lines.length > 0" class="text-sm">
    <span class="font-semibold text-zinc-100">{{ source.name }}</span>
    <ul class="mt-1 space-y-1">
      <li v-if="problem" class="text-red-500">
        {{ problem }}
        <button
          type="button"
          class="ml-2 text-blue-400 hover:text-blue-300"
          @click="() => look()"
        >
          {{ $t("library.admin.sources.checkAgain") }}
        </button>
      </li>
      <li v-if="fresh > 0">
        <NuxtLink
          to="/admin/library/import"
          class="text-blue-400 hover:text-blue-300"
        >
          {{ $t("library.admin.sources.newFolders", [fresh], fresh) }}
        </NuxtLink>
      </li>
      <li v-if="missing.length > 0" class="text-yellow-500">
        <details>
          <summary class="cursor-pointer">
            {{
              $t(
                "library.admin.sources.missing",
                [missing.length],
                missing.length,
              )
            }}
          </summary>
          <ul class="mt-1 list-disc pl-6 text-zinc-300">
            <li v-for="game in missing" :key="game.id">
              {{ game.name }}
              <span class="font-mono text-zinc-500">{{ game.folder }}</span>
            </li>
          </ul>
        </details>
      </li>
    </ul>
  </li>
</template>

<script setup lang="ts">
import type { LibrarySource } from "~/shared/api/shapes/LibrarySource";

const props = defineProps<{ source: LibrarySource; place: LibraryPlace }>();

const { problem, contents, fresh, look } = useSourceFolders(
  props.source.id,
  props.place,
);
const missing = computed(() => contents.value?.missing ?? []);
/** Nothing to say about a source that is as it should be. */
const lines = computed(() =>
  [problem.value, fresh.value, missing.value.length].filter(Boolean),
);
</script>
