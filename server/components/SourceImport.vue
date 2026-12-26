<template>
  <section class="mt-8">
    <h2 class="text-base font-semibold text-zinc-100">{{ source.name }}</h2>
    <p class="mt-1 font-mono text-sm text-zinc-400 break-all">
      {{ source.folder }}
    </p>

    <p v-if="busy && !rows.length" class="mt-4 text-sm text-zinc-500">
      {{ $t("common.srLoading") }}
    </p>
    <div v-else-if="problem" class="mt-4 space-y-1 text-sm">
      <p class="text-red-500">{{ problem }}</p>
      <button
        type="button"
        class="text-blue-400 hover:text-blue-300"
        @click="() => look()"
      >
        {{ $t("library.admin.sources.checkAgain") }}
      </button>
    </div>
    <p v-else-if="!rows.length" class="mt-4 text-sm text-zinc-400">
      {{ $t("library.admin.folders.none") }}
    </p>
    <form v-else @submit.prevent="() => add()">
      <fieldset class="mt-4" :disabled="adding">
        <div
          class="max-h-[70vh] overflow-auto rounded-lg border border-zinc-800 bg-zinc-900 shadow"
        >
          <table class="min-w-full divide-y divide-zinc-700">
            <thead class="sticky top-0 z-10 bg-zinc-800">
              <tr class="text-left text-sm font-semibold text-zinc-100">
                <th scope="col" class="w-10 py-3 pl-4 sm:pl-6">
                  <input
                    type="checkbox"
                    :checked="allChosen"
                    :aria-label="$t('library.admin.folders.selectAll')"
                    :title="$t('library.admin.folders.selectAllHelp')"
                    class="rounded border-zinc-600 bg-zinc-800 text-blue-600 focus:ring-blue-600"
                    @change="() => chooseAll(!allChosen)"
                  />
                </th>
                <th scope="col" class="px-3 py-3">
                  {{ $t("library.admin.sources.folder") }}
                </th>
                <th scope="col" class="px-3 py-3">{{ $t("common.name") }}</th>
              </tr>
            </thead>
            <tbody class="divide-y divide-zinc-800">
              <tr
                v-for="row in rows"
                :key="row.folder"
                v-memo="[
                  row,
                  row.chosen,
                  row.name,
                  isTaken(row),
                  isTwice(row),
                  $i18n.locale,
                ]"
                class="align-top text-sm text-zinc-400"
              >
                <td class="py-3 pl-4 sm:pl-6">
                  <input
                    v-model="row.chosen"
                    type="checkbox"
                    :aria-label="row.folder"
                    class="rounded border-zinc-600 bg-zinc-800 text-blue-600 focus:ring-blue-600"
                  />
                </td>
                <td class="px-3 py-3 font-mono break-all">{{ row.folder }}</td>
                <td class="w-1/2 min-w-64 px-3 py-2">
                  <input
                    v-model="row.name"
                    type="text"
                    autocomplete="off"
                    maxlength="200"
                    :disabled="row.removed"
                    :aria-label="
                      $t('library.admin.folders.nameOf', { folder: row.folder })
                    "
                    class="block w-full rounded-md border-0 bg-zinc-800 px-3 py-1 text-sm text-zinc-100 ring-1 ring-inset ring-zinc-700 focus:ring-2 focus:ring-inset focus:ring-blue-600 disabled:bg-zinc-900 disabled:text-zinc-400"
                  />
                  <p v-if="row.removed" class="mt-1 text-xs text-zinc-500">
                    {{ $t("library.admin.folders.removed") }}
                  </p>
                  <p
                    v-else-if="isTaken(row)"
                    class="mt-1 text-xs text-yellow-500"
                  >
                    {{ $t("library.admin.folders.nameTaken") }}
                  </p>
                  <p
                    v-else-if="isTwice(row)"
                    class="mt-1 text-xs text-yellow-500"
                  >
                    {{ $t("library.admin.folders.nameTwice") }}
                  </p>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <LoadingButton
          type="submit"
          class="mt-4"
          :loading="adding"
          :disabled="adding || chosen.length === 0"
        >
          {{ $t("library.admin.folders.add", [chosen.length], chosen.length) }}
        </LoadingButton>
      </fieldset>
    </form>

    <p v-if="failure" role="alert" class="mt-3 text-sm text-red-600">
      {{ failure }}
    </p>
    <ul v-if="results.length" role="status" class="mt-3 text-sm text-zinc-300">
      <li v-for="result in results" :key="result">{{ result }}</li>
    </ul>
  </section>
</template>

<script setup lang="ts">
import type { LibraryFolder } from "~/shared/api/shapes/LibraryFolder";
import type { LibraryFolderOutcome } from "~/shared/api/shapes/LibraryFolderOutcome";
import type { LibrarySource } from "~/shared/api/shapes/LibrarySource";

const props = defineProps<{
  source: LibrarySource;
  place: LibraryPlace;
  /** The names that games of all sources got on this page. */
  given: string[];
}>();
/** `changed`: the source has another folder by now. */
const emit = defineEmits<{ added: [names: string[]]; changed: [] }>();

interface Row extends LibraryFolder {
  chosen: boolean;
}

const { t } = useI18n();
const { ofFailure } = useSourceProblem(props.place);
const { busy, problem, contents, look } = useSourceFolders(
  props.source.id,
  props.place,
);
const rows = ref<Row[]>([]);
const adding = ref(false);
const failure = ref<string>();
const results = ref<string[]>([]);

const plain = (name: string) => name.trim().toLowerCase();

watch(contents, (now) => {
  // A drive that is away for a moment must not cost what somebody has typed.
  if (now?.state !== "ready") return;
  // What was typed or chosen stays when the folder is read again.
  const before = new Map(rows.value.map((row) => [row.folder, row]));
  rows.value = now.folders.map((folder) => {
    const row = before.get(folder.folder);
    return {
      ...folder,
      name: row && !folder.removed ? row.name : folder.name,
      chosen: row?.chosen ?? false,
    };
  });
});

const chosen = computed(() => rows.value.filter((row) => row.chosen));
const names = computed(() => {
  const count = new Map<string, number>();
  for (const { name } of rows.value) {
    count.set(plain(name), (count.get(plain(name)) ?? 0) + 1);
  }
  return count;
});

const taken = computed(
  () => new Set([...(contents.value?.names ?? []), ...props.given].map(plain)),
);
const isTaken = (row: Row) => taken.value.has(plain(row.name));
const isTwice = (row: Row) => (names.value.get(plain(row.name)) ?? 0) > 1;

/** Leaves out what was removed on purpose and what somebody has to look at. */
const clear = computed(() =>
  rows.value.filter((row) => !row.removed && !isTaken(row) && !isTwice(row)),
);
const allChosen = computed(
  () => clear.value.length > 0 && clear.value.every((row) => row.chosen),
);

function chooseAll(choose: boolean) {
  for (const row of choose ? clear.value : rows.value) row.chosen = choose;
}

function summary(outcomes: LibraryFolderOutcome[]) {
  const count = (wanted: LibraryFolderOutcome) =>
    outcomes.filter((outcome) => outcome === wanted).length;
  const added = count("added");
  const restored = count("restored");
  const there = count("alreadyThere");
  const missing = count("notFound");
  return [
    added && t("library.admin.folders.added", [added], added),
    restored && t("library.admin.folders.restored", [restored], restored),
    there && t("library.admin.folders.alreadyThere", [there], there),
    missing && t("library.admin.folders.notFound", [missing], missing),
  ].filter((text) => typeof text === "string");
}

async function add() {
  if (adding.value || chosen.value.length === 0) return;
  failure.value = undefined;
  results.value = [];
  const nameInvalid = t("library.admin.folders.nameInvalid");
  if (chosen.value.some(({ name }) => !name.trim())) {
    failure.value = nameInvalid;
    return;
  }
  adding.value = true;
  try {
    const { body } = await $registryFetch(
      "POST /api/v1/admin/library/sources/{id}/games",
      {
        params: { id: props.source.id },
        body: {
          folder: props.source.folder,
          games: chosen.value.map(({ folder, name }) => ({ folder, name })),
        },
        timeout: DRIVE_TIMEOUT,
      },
    );
    if (body.status === "sourceChanged") {
      emit("changed");
      adding.value = false;
      return;
    }
    results.value = summary(body.outcomes);
    const names = chosen.value.map(({ name }) => name);
    emit(
      "added",
      names.filter((_, index) => body.outcomes[index] === "added"),
    );
    for (const row of chosen.value) row.chosen = false;
  } catch (cause) {
    failure.value = ofFailure(cause, nameInvalid);
  }
  // Also after a failure: perhaps only the answer got lost.
  await look();
  adding.value = false;
}
</script>
