<template>
  <div>
    <div class="sm:flex sm:items-center">
      <div class="sm:flex-auto">
        <h1 class="text-base font-semibold text-zinc-100">
          {{ $t("library.admin.sources.sources") }}
        </h1>
        <p class="mt-2 text-sm text-zinc-400">
          {{ $t("library.admin.sources.intro", { dir: list.libraryDir }) }}
        </p>
      </div>
      <div class="mt-4 sm:ml-16 sm:mt-0 sm:flex-none">
        <button
          type="button"
          class="block rounded-md bg-blue-600 px-3 py-2 text-center text-sm font-semibold text-white shadow-sm transition-all duration-200 hover:bg-blue-500 hover:scale-105 hover:shadow-lg active:scale-95 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
          @click="() => (editing = {})"
        >
          {{ $t("library.admin.sources.add") }}
        </button>
      </div>
    </div>

    <p v-if="problem" role="alert" class="mt-4 text-sm text-red-600">
      {{ problem }}
    </p>

    <p
      v-if="list.sources.length === 0"
      class="mt-8 rounded-lg border border-zinc-800 p-6 text-center text-sm text-zinc-400"
    >
      {{ $t("library.admin.sources.none") }}
    </p>
    <div v-else class="mt-8 flow-root">
      <div class="-mx-4 -my-2 overflow-x-auto sm:-mx-6 lg:-mx-8">
        <div class="inline-block min-w-full py-2 align-middle sm:px-6 lg:px-8">
          <div
            class="overflow-hidden rounded-lg border border-zinc-800 bg-zinc-900 shadow"
          >
            <table class="min-w-full divide-y divide-zinc-700">
              <thead>
                <tr
                  class="bg-zinc-800/50 text-left text-sm font-semibold text-zinc-100"
                >
                  <th scope="col" class="py-3.5 pl-4 pr-3 sm:pl-6">
                    {{ $t("common.name") }}
                  </th>
                  <th scope="col" class="px-3 py-3.5">
                    {{ $t("library.admin.sources.folder") }}
                  </th>
                  <th scope="col" class="px-3 py-3.5">
                    {{ $t("library.admin.sources.games") }}
                  </th>
                  <th scope="col" class="px-3 py-3.5">
                    {{ $t("library.admin.sources.state") }}
                  </th>
                  <th scope="col" class="relative py-3.5 pl-3 pr-4 sm:pr-6">
                    <span class="sr-only">{{ $t("actions") }}</span>
                  </th>
                </tr>
              </thead>
              <tbody class="divide-y divide-zinc-700">
                <tr
                  v-for="source in list.sources"
                  :key="source.id"
                  class="align-top text-sm text-zinc-400"
                >
                  <td
                    class="py-4 pl-4 pr-3 font-medium text-zinc-100 break-words sm:pl-6"
                  >
                    {{ source.name }}
                  </td>
                  <td class="px-3 py-4 font-mono break-all">
                    {{ source.folder }}
                  </td>
                  <td class="px-3 py-4">{{ source.games }}</td>
                  <td class="px-3 py-4 min-w-56">
                    <SourceState
                      :id="source.id"
                      :key="`${source.folder} ${round}`"
                      :place="list"
                    />
                  </td>
                  <td
                    class="whitespace-nowrap py-4 pl-3 pr-4 text-right font-medium sm:pr-6 space-x-3"
                  >
                    <button
                      type="button"
                      class="text-blue-400 hover:text-blue-300"
                      @click="() => (editing = { source })"
                    >
                      {{ $t("library.admin.sources.change") }}
                      <span class="sr-only">
                        {{ $t("chars.srComma", [source.name]) }}
                      </span>
                    </button>
                    <button
                      type="button"
                      class="text-red-400 hover:text-red-300"
                      @click="() => (removing = source)"
                    >
                      {{ $t("common.remove") }}
                      <span class="sr-only">
                        {{ $t("chars.srComma", [source.name]) }}
                      </span>
                    </button>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>
    </div>

    <ModalEditSource
      v-if="editing"
      :source="editing.source"
      :place="list"
      @close="editing = undefined"
      @saved="() => refresh()"
    />
    <ModalRemoveSource
      v-if="removing"
      :source="removing"
      @close="removing = undefined"
      @removed="() => refresh()"
    />
  </div>
</template>

<script setup lang="ts">
import { failureText } from "~/shared/api/error";
import type { LibrarySource } from "~/shared/api/shapes/LibrarySource";
import { throwAccountLoadError } from "~/utils/account-load-error";

const { t } = useI18n();

useHead({
  title: t("library.admin.sources.sources"),
});

definePageMeta({
  layout: "admin",
});

const list = ref(await fetchLibrarySources().catch(throwAccountLoadError));
/** The source to change, or none to add one. */
const editing = ref<{ source?: LibrarySource }>();
const removing = ref<LibrarySource>();
const problem = ref<string>();
/** One source in another changes what the other one holds, so all look again. */
const round = ref(0);

async function refresh() {
  editing.value = undefined;
  removing.value = undefined;
  problem.value = undefined;
  try {
    list.value = await fetchLibrarySources();
    round.value += 1;
  } catch (failure) {
    problem.value = failureText(failure, t("errors.unknown"));
  }
}
</script>
