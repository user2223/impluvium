<template>
  <div class="w-full">
    <!-- Create article button - only show for admin users -->
    <button
      v-if="user?.admin"
      class="transition inline-flex w-full items-center px-4 gap-x-2 py-2 bg-zinc-800 hover:bg-zinc-700 text-zinc-200 font-semibold text-sm shadow-sm"
      @click="modalOpen = !modalOpen"
    >
      <PlusIcon
        class="h-5 w-5 transition-transform duration-200"
        :class="{ 'rotate-90': modalOpen }"
      />
      <span>{{ $t("news.article.new") }}</span>
    </button>

    <ModalTemplate v-model="modalOpen" size-class="sm:max-w-[80vw]">
      <h3 class="text-lg font-semibold text-zinc-100 mb-4">
        {{ $t("news.article.create") }}
      </h3>
      <!-- What is on its way can no longer be changed. -->
      <form
        class="space-y-4"
        :inert="loading"
        @submit.prevent="() => createArticle()"
      >
        <div>
          <label for="title" class="block text-sm font-medium text-zinc-400">{{
            $t("news.article.titles")
          }}</label>
          <input
            id="title"
            v-model="newArticle.title"
            type="text"
            autocomplete="off"
            maxlength="200"
            class="mt-1 block w-full rounded-md bg-zinc-900 border-zinc-700 text-zinc-100 shadow-sm focus:border-primary-500 focus:ring-primary-500"
            required
          />
        </div>

        <div>
          <label
            for="excerpt"
            class="block text-sm font-medium text-zinc-400"
            >{{ $t("news.article.shortDesc") }}</label
          >
          <input
            id="excerpt"
            v-model="newArticle.description"
            type="text"
            maxlength="1000"
            class="mt-1 block w-full rounded-md bg-zinc-900 border-zinc-700 text-zinc-100 shadow-sm focus:border-primary-500 focus:ring-primary-500"
            required
          />
        </div>

        <div>
          <label
            for="content"
            class="block text-sm font-medium text-zinc-400"
            >{{ $t("news.article.content") }}</label
          >
          <MarkdownEditor
            id="content"
            v-model="newArticle.content"
            required
            class="mt-1"
          />
          <p v-if="showsOwnPicture" role="alert" class="text-sm text-red-500">
            {{ $t("news.article.ownPicture") }}
          </p>
        </div>

        <div>
          <label
            for="file-upload"
            class="group cursor-pointer transition relative block w-full rounded-lg border-2 border-dashed border-zinc-600 p-12 text-center hover:border-zinc-700 focus:outline-none focus:ring-2 focus:ring-blue-600 focus:ring-offset-2"
          >
            <ArrowUpTrayIcon
              class="transition mx-auto h-6 w-6 text-zinc-600 group-hover:text-zinc-700"
              stroke="currentColor"
              fill="none"
              viewBox="0 0 48 48"
              aria-hidden="true"
            />
            <span
              class="transition mt-2 block text-sm font-semibold text-zinc-400 group-hover:text-zinc-500"
              >{{ $t("news.article.uploadCover") }}</span
            >
            <p v-if="currentFile" class="mt-1 text-xs text-zinc-400">
              {{ currentFile.name }}
            </p>
          </label>
          <input
            id="file-upload"
            accept="image/jpeg,image/png,image/webp"
            class="hidden"
            type="file"
            @change="(e: Event) => (file = (e.target as any)?.files)"
          />
        </div>

        <div>
          <label class="block text-sm font-medium text-zinc-400 mb-2">{{
            $t("common.tags")
          }}</label>
          <div class="flex flex-wrap gap-2 mb-2">
            <span
              v-for="tag in newArticle.tags"
              :key="tag"
              class="inline-flex items-center gap-x-1 px-2 py-1 rounded-full text-xs font-medium bg-blue-600/80 text-white"
            >
              {{ tag }}
              <button
                type="button"
                class="text-white hover:text-white/80"
                @click="removeTag(tag)"
              >
                <XMarkIcon class="h-3 w-3" />
              </button>
            </span>
          </div>
          <div class="flex gap-x-2">
            <input
              v-model="newTagInput"
              type="text"
              maxlength="40"
              :placeholder="$t('news.article.tagPlaceholder')"
              class="mt-1 block w-full rounded-md bg-zinc-900 border-zinc-700 text-zinc-100 shadow-sm focus:border-primary-500 focus:ring-primary-500"
              @keydown.enter.prevent="addTag"
            />
            <button
              type="button"
              class="mt-1 px-3 py-2 rounded-md bg-zinc-800 text-zinc-100 hover:bg-zinc-700"
              @click="addTag"
            >
              {{ $t("news.article.add") }}
            </button>
          </div>
        </div>

        <button type="submit" class="hidden" />

        <div v-if="error" class="mt-3 rounded-md bg-red-600/10 p-4">
          <div class="flex">
            <div class="flex-shrink-0">
              <XCircleIcon class="h-5 w-5 text-red-600" aria-hidden="true" />
            </div>
            <div class="ml-3">
              <h3 class="text-sm font-medium text-red-600">
                {{ error }}
              </h3>
            </div>
          </div>
        </div>
      </form>
      <template #buttons>
        <LoadingButton
          :loading="loading"
          class="bg-blue-600 text-white hover:bg-blue-500"
          :disabled="!isValidArticle"
          @click="() => createArticle()"
        >
          {{ $t("news.article.submit") }}
        </LoadingButton>
        <button
          class="inline-flex items-center rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold font-display text-white hover:bg-zinc-700"
          @click="() => (modalOpen = !modalOpen)"
        >
          {{ $t("cancel") }}
        </button>
      </template>
    </ModalTemplate>
  </div>
</template>

<script setup lang="ts">
import {
  ArrowUpTrayIcon,
  PlusIcon,
  XCircleIcon,
  XMarkIcon,
} from "@heroicons/vue/24/solid";
import { sessionContext } from "~/composables/session-context";
import { failureText } from "~/shared/api/error";
import { isTooLarge } from "~/shared/api/upload";

const news = useNews();
if (!news.value) {
  await fetchNews();
}

const user = useUser();

const modalOpen = ref(false);
const loading = ref(false);
const newTagInput = ref("");

const newArticle = ref({
  title: "",
  description: "",
  content: "",
  tags: [] as string[],
});

// Its pictures are only for covers: the server does not see that a text uses
// one and would remove it.
const showsOwnPicture = computed(() =>
  [newArticle.value.description, newArticle.value.content].some((text) =>
    text.includes(useObject("")),
  ),
);
const isValidArticle = computed(
  () =>
    newArticle.value.title &&
    newArticle.value.description &&
    newArticle.value.content &&
    !showsOwnPicture.value,
);

const file = ref<FileList | undefined>();
const currentFile = computed(() => file.value?.item(0));
const { t } = useI18n();

const error = ref<string | undefined>();

function addTag() {
  const tag = newTagInput.value.trim();
  if (tag && !newArticle.value.tags.includes(tag)) {
    newArticle.value.tags.push(tag);
    newTagInput.value = ""; // Clear the input
  }
}

function removeTag(tagToRemove: string) {
  newArticle.value.tags = newArticle.value.tags.filter(
    (tag) => tag !== tagToRemove,
  );
}

async function createArticle() {
  if (!user.value || loading.value || !isValidArticle.value) return;
  const { signal } = sessionContext();

  const cover = currentFile.value;
  if (cover && isTooLarge("POST /api/v1/admin/news/image", cover)) {
    error.value = t("uploadTooLarge");
    return;
  }

  loading.value = true;
  error.value = undefined;
  try {
    const picture =
      cover &&
      (await $registryFetch("POST /api/v1/admin/news/image", {
        body: cover,
        signal,
      }));
    const answer = await $registryFetch("POST /api/v1/admin/news", {
      body: {
        title: newArticle.value.title,
        description: newArticle.value.description,
        content: newArticle.value.content,
        tags: newArticle.value.tags,
        imageObjectId: picture?.body.id ?? null,
      },
      signal,
    });
    if (signal.aborted) return;

    news.value?.unshift(answer.body);

    // Reset form
    newArticle.value = {
      title: "",
      description: "",
      content: "",
      tags: [],
    };
    file.value = undefined;

    modalOpen.value = false;
  } catch (e) {
    if (!signal.aborted) error.value = failureText(e, t("errors.unknown"));
  } finally {
    loading.value = false;
  }
}
</script>
