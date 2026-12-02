<template>
  <ModalTemplate :model-value="!!article">
    <template #default>
      <div>
        <DialogTitle
          as="h3"
          class="text-lg font-bold font-display text-zinc-100"
        >
          {{ $t("news.delete") }}
        </DialogTitle>
        <p class="mt-1 text-sm text-zinc-400">
          {{ $t("common.deleteConfirm", [article?.title]) }}
        </p>
        <p class="mt-2 text-sm font-bold text-red-500">
          {{ $t("common.cannotUndo") }}
        </p>
      </div>
    </template>
    <template #buttons>
      <LoadingButton
        :loading="deleteLoading"
        class="bg-red-600 text-white hover:bg-red-500"
        @click="() => deleteArticle()"
      >
        {{ $t("common.delete") }}
      </LoadingButton>
      <button
        class="inline-flex items-center rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold font-display text-white hover:bg-zinc-700"
        @click="() => (article = undefined)"
      >
        {{ $t("cancel") }}
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import { DialogTitle } from "@headlessui/vue";
import { sessionContext } from "~/composables/session-context";
import { failureText } from "~/shared/api/error";
import type { NewsArticle } from "~/shared/api/shapes/NewsArticle";

type Article = Pick<NewsArticle, "id" | "title">;

const article = defineModel<Article | undefined>();
const deleteLoading = ref(false);
const router = useRouter();
const { t } = useI18n();
const news = useNews();
if (!news.value) {
  await fetchNews();
}

async function deleteArticle() {
  const id = article.value?.id;
  if (!id || !news.value) return;
  const { signal } = sessionContext();
  try {
    deleteLoading.value = true;
    await $registryFetch("DELETE /api/v1/admin/news/{id}", {
      params: { id },
      signal,
    });
    if (signal.aborted) return;

    const index = news.value?.findIndex((e) => e.id === id) ?? -1;
    if (index !== -1) news.value?.splice(index, 1);

    article.value = undefined;
    router.push("/news");
  } catch (e) {
    if (signal.aborted) return;
    createModal(
      ModalType.Notification,
      {
        title: t("errors.news.article.delete.title"),
        description: t("errors.news.article.delete.desc", [
          failureText(e, t("errors.unknown")),
        ]),
      },
      (_, c) => c(),
    );
  } finally {
    deleteLoading.value = false;
  }
}
</script>
