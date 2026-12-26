<template>
  <div>
    <h1 class="text-base font-semibold text-zinc-100">
      {{ $t("library.admin.folders.title") }}
    </h1>
    <p class="mt-2 max-w-3xl text-sm text-zinc-400">
      {{ $t("library.admin.folders.intro") }}
    </p>
    <NuxtLink
      to="/admin/library/sources"
      class="mt-2 inline-block text-sm text-blue-400 hover:text-blue-300"
    >
      <i18n-t keypath="library.admin.sources.link" tag="span" scope="global">
        <template #arrow>
          <span aria-hidden="true">{{ $t("chars.arrow") }}</span>
        </template>
      </i18n-t>
    </NuxtLink>
    <p v-if="notice" role="alert" class="mt-4 text-sm text-yellow-500">
      {{ notice }}
    </p>
    <p
      v-if="list.sources.length === 0"
      class="mt-8 rounded-lg border border-zinc-800 p-6 text-center text-sm text-zinc-400"
    >
      {{ $t("library.admin.sources.none") }}
    </p>
    <SourceImport
      v-for="source in list.sources"
      :key="`${source.id} ${source.folder}`"
      :source="source"
      :place="list"
      :given="given"
      @added="(names) => given.push(...names)"
      @changed="() => reload()"
    />
  </div>
</template>

<script setup lang="ts">
import { failureText } from "~/shared/api/error";
import { throwAccountLoadError } from "~/utils/account-load-error";

const { t } = useI18n();

useHead({
  title: t("library.admin.folders.title"),
});

definePageMeta({
  layout: "admin",
});

const list = ref(await fetchLibrarySources().catch(throwAccountLoadError));
const notice = ref<string>();
const given = ref<string[]>([]);

async function reload() {
  notice.value = t("library.admin.folders.sourceChanged");
  try {
    list.value = await fetchLibrarySources();
  } catch (failure) {
    notice.value = failureText(failure, t("errors.unknown"));
  }
}
</script>
