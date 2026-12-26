<!-- eslint-disable vue/no-v-html -->
<template>
  <div>
    <div class="px-4 sm:px-6 lg:px-8">
      <!-- Banner header with blurred background -->
      <div
        class="relative w-full min-h-[300px] flex flex-col mb-8 rounded-lg overflow-hidden"
      >
        <div class="absolute inset-0">
          <img
            :src="
              article.imageObjectId
                ? useObject(article.imageObjectId)
                : '/wallpapers/news-placeholder.jpg'
            "
            alt=""
            class="w-full h-full object-cover blur-sm scale-110"
          />
          <div
            class="absolute inset-0 bg-gradient-to-b from-transparent to-zinc-950"
          />
        </div>

        <div class="relative grow flex flex-col justify-end p-8">
          <div class="flex flex-wrap items-center gap-3 mb-6">
            <NuxtLink
              to="/news"
              class="px-2 py-1 rounded bg-zinc-900/80 backdrop-blur-sm transition text-sm/6 font-semibold text-zinc-400 hover:text-zinc-100 inline-flex gap-x-2 items-center duration-200 hover:scale-105"
            >
              <ArrowLeftIcon class="h-4 w-4" aria-hidden="true" />
              {{ $t("news.back") }}
            </NuxtLink>

            <button
              v-if="user?.admin"
              class="px-2 py-1 rounded bg-red-900/50 backdrop-blur-sm transition text-sm/6 font-semibold text-red-400 hover:text-red-100 inline-flex gap-x-2 items-center duration-200 hover:scale-105"
              @click="() => (currentlyDeleting = article)"
            >
              <TrashIcon class="h-4 w-4" aria-hidden="true" />
              {{ $t("news.delete") }}
            </button>
          </div>

          <div class="max-w-[calc(100%-2rem)]">
            <h1 class="text-4xl font-bold text-white mb-3">
              {{ article.title }}
            </h1>
            <div
              class="flex flex-col gap-y-3 sm:flex-row sm:items-center sm:gap-x-4 text-zinc-300"
            >
              <div class="flex items-center gap-x-4">
                <time :datetime="article.publishedAt">{{
                  $d(new Date(article.publishedAt), "short")
                }}</time>
                <span class="text-blue-400">{{
                  article.author?.displayName ?? "System"
                }}</span>
              </div>
              <div class="flex flex-wrap gap-2">
                <span
                  v-for="tag in article.tags"
                  :key="tag.id"
                  class="inline-flex items-center rounded-full bg-zinc-800/80 backdrop-blur-sm px-3 py-1 text-sm font-semibold text-zinc-100"
                >
                  {{ tag.name }}
                </span>
              </div>
            </div>
            <p class="mt-4 text-lg text-zinc-300">{{ article.description }}</p>
          </div>
        </div>
      </div>

      <!-- Article content - markdown -->
      <div
        class="mx-auto prose prose-blue prose-invert prose-lg"
        v-html="renderedContent"
      />
    </div>

    <ModalDeleteNews v-model="currentlyDeleting" />
  </div>
</template>

<script setup lang="ts">
import { ArrowLeftIcon } from "@heroicons/vue/20/solid";
import { TrashIcon } from "@heroicons/vue/24/outline";
import { micromark } from "micromark";
import { sessionContext } from "~/composables/session-context";
import { failureStatus } from "~/shared/api/error";

const route = useRoute();
const currentlyDeleting = ref();
const user = useUser();
const news = useNews();
const { t } = useI18n();

const id = String(route.params.id);
/** The list has only the newest articles, so an older one is read here. */
async function readArticle() {
  const loaded = news.value?.find((article) => article.id === id);
  if (loaded) return loaded;
  try {
    const answer = await $registryFetch("GET /api/v1/news/{id}", {
      params: { id },
      signal: sessionContext().signal,
    });
    return answer.body;
  } catch (cause) {
    const statusCode = failureStatus(cause) ?? 500;
    throw createError({
      statusCode,
      statusMessage: statusCode === 404 ? t("news.notFound") : undefined,
      fatal: true,
      cause: statusCode === 404 ? undefined : cause,
    });
  }
}
const article = await readArticle();

// By default micromark leaves out HTML and links that run a script.
const renderedContent = micromark(article.content);

useHead({
  title: article.title,
});
</script>

<style>
.prose {
  max-width: none;
}

.prose a {
  color: #60a5fa;
  text-decoration: none;
}

.prose a:hover {
  text-decoration: underline;
}

.prose img {
  border-radius: 0.5rem;
}

.prose code {
  background: #27272a;
  padding: 0.2em 0.4em;
  border-radius: 0.25rem;
  font-size: 0.875em;
}

.prose pre {
  background: #18181b;
  padding: 1em;
  border-radius: 0.5rem;
}
</style>
