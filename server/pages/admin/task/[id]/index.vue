<template>
  <div>
    <NuxtLink
      to="/admin/task"
      class="mb-2 transition text-sm/6 font-semibold text-zinc-400 hover:text-zinc-100 inline-flex gap-x-2 items-center duration-200 hover:scale-105"
    >
      <i18n-t keypath="tasks.admin.back" tag="span" scope="global">
        <template #arrow>
          <span aria-hidden="true">{{ $t("chars.arrowBack") }}</span>
        </template>
      </i18n-t>
    </NuxtLink>

    <p v-if="refused" role="alert" class="text-sm text-zinc-400">
      {{ failureText(refused, $t("errors.unknown")) }}
    </p>
    <div v-else-if="task" class="flex flex-col w-full gap-y-4">
      <h1
        class="inline-flex items-center gap-x-3 text-3xl text-zinc-100 font-bold font-display"
      >
        <TaskStateIcon :state="task.state" />
        {{ task.name }}
      </h1>
      <div
        v-if="task.error"
        class="rounded-md bg-red-500/15 p-4 outline outline-red-500/25"
      >
        <div class="flex">
          <div class="shrink-0">
            <XCircleIcon class="size-5 text-red-400" aria-hidden="true" />
          </div>
          <div class="ml-3">
            <h3 class="text-sm font-medium text-red-200">
              {{ task.error.title }}
            </h3>
            <div class="mt-2 text-sm text-red-200/80">
              {{ task.error.description }}
            </div>
            <LoadingButton
              v-if="task.error.code === 'cleanup_held_back'"
              class="mt-4"
              :loading="starting"
              @click="cleanUpAnyway"
              >{{ $t("tasks.admin.cleanUpAnyway") }}</LoadingButton
            >
            <p v-if="failure" role="alert" class="mt-2 text-sm text-red-200">
              {{ failure }}
            </p>
          </div>
        </div>
      </div>

      <div
        class="bg-zinc-950 p-2 rounded-md h-[70vh] flex flex-col flex-col-reverse overflow-y-scroll gap-y-1"
      >
        <LogLine v-for="line in latestFirst" :key="line.line" :line="line" />
      </div>
      <ProgressBar :percentage="task.progress" />
    </div>
    <div v-else role="status" class="w-full flex items-center justify-center">
      <svg
        aria-hidden="true"
        class="size-8 text-transparent animate-spin fill-white"
        viewBox="0 0 100 101"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
      >
        <path
          d="M100 50.5908C100 78.2051 77.6142 100.591 50 100.591C22.3858 100.591 0 78.2051 0 50.5908C0 22.9766 22.3858 0.59082 50 0.59082C77.6142 0.59082 100 22.9766 100 50.5908ZM9.08144 50.5908C9.08144 73.1895 27.4013 91.5094 50 91.5094C72.5987 91.5094 90.9186 73.1895 90.9186 50.5908C90.9186 27.9921 72.5987 9.67226 50 9.67226C27.4013 9.67226 9.08144 27.9921 9.08144 50.5908Z"
          fill="currentColor"
        />
        <path
          d="M93.9676 39.0409C96.393 38.4038 97.8624 35.9116 97.0079 33.5539C95.2932 28.8227 92.871 24.3692 89.8167 20.348C85.8452 15.1192 80.8826 10.7238 75.2124 7.41289C69.5422 4.10194 63.2754 1.94025 56.7698 1.05124C51.7666 0.367541 46.6976 0.446843 41.7345 1.27873C39.2613 1.69328 37.813 4.19778 38.4501 6.62326C39.0873 9.04874 41.5694 10.4717 44.0505 10.1071C47.8511 9.54855 51.7191 9.52689 55.5402 10.0491C60.8642 10.7766 65.9928 12.5457 70.6331 15.2552C75.2735 17.9648 79.3347 21.5619 82.5849 25.841C84.9175 28.9121 86.7997 32.2913 88.1811 35.8758C89.083 38.2158 91.5421 39.6781 93.9676 39.0409Z"
          fill="currentFill"
        />
      </svg>
      <span class="sr-only">{{ $t("common.srLoading") }}</span>
    </div>
  </div>
</template>

<script setup lang="ts">
import { XCircleIcon } from "@heroicons/vue/24/outline";
import { failureText } from "~/shared/api/error";

const { t } = useI18n();
const route = useRoute();
const router = useRouter();

const { task, refused } = useTask(String(route.params.id));
// The box starts at its lower end, where the newest line is.
const latestFirst = computed(() => task.value?.log.toReversed() ?? []);

const starting = ref(false);
const failure = ref<string>();

/** Confirms the cleanup that the server held back. It becomes a new task. */
async function cleanUpAnyway() {
  if (starting.value) return;
  starting.value = true;
  failure.value = undefined;
  try {
    const { body } = await $registryFetch("POST /api/v1/admin/task", {
      body: { taskGroup: "cleanup:objects", ignoreLimit: true },
    });
    await router.push(`/admin/task/${body.id}`);
  } catch (error) {
    failure.value = failureText(error, t("errors.unknown"));
  } finally {
    starting.value = false;
  }
}

definePageMeta({
  layout: "admin",
});

useHead({
  title: "Task",
});
</script>
