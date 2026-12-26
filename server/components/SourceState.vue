<template>
  <span v-if="busy" class="text-zinc-500">{{ $t("common.srLoading") }}</span>
  <div v-else-if="problem" class="space-y-1">
    <p class="text-red-500">{{ problem }}</p>
    <button
      type="button"
      class="text-blue-400 hover:text-blue-300"
      @click="() => look()"
    >
      {{ $t("library.admin.sources.checkAgain") }}
    </button>
  </div>
  <div v-else-if="contents" class="space-y-1">
    <p v-if="contents.folders.length === 0" class="text-zinc-300">
      {{ $t("library.admin.folders.none") }}
    </p>
    <NuxtLink
      v-else
      to="/admin/library/import"
      class="text-blue-400 hover:text-blue-300"
    >
      {{ $t("library.admin.sources.newFolders", [fresh], fresh) }}
    </NuxtLink>
    <p v-if="contents.missing.length > 0" class="text-yellow-500">
      {{
        $t(
          "library.admin.sources.missing",
          [contents.missing.length],
          contents.missing.length,
        )
      }}
    </p>
    <p v-if="contents.skipped > 0" class="text-zinc-500">
      {{
        $t(
          "library.admin.sources.skipped",
          [contents.skipped],
          contents.skipped,
        )
      }}
    </p>
  </div>
</template>

<script setup lang="ts">
const props = defineProps<{ id: string; place: LibraryPlace }>();

const { busy, problem, contents, fresh, look } = useSourceFolders(
  props.id,
  props.place,
);
</script>
