// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { failureText, readFailure } from "~/shared/api/error";
import type { LibrarySourceFolders } from "~/shared/api/shapes/LibrarySourceFolders";
import type { LibrarySourceList } from "~/shared/api/shapes/LibrarySourceList";
import type { LibrarySourceState } from "~/shared/api/shapes/LibrarySourceState";

/** Where sources may be, and as whom the server reads there. */
export type LibraryPlace = Omit<LibrarySourceList, "sources">;

/** The server waits 30 seconds for a drive before it says that it is away. */
export const DRIVE_TIMEOUT = 45_000;

export async function fetchLibrarySources(): Promise<LibrarySourceList> {
  const { body } = await $registryFetch("GET /api/v1/admin/library/sources");
  return body;
}

const folderStates: Record<string, LibrarySourceState> = {
  outside: "outside",
  not_found: "notFound",
  not_readable: "notReadable",
  no_answer: "noAnswer",
};

/** Says why the folder of a source cannot be used, and nothing if it can. */
export function useSourceProblem(place: LibraryPlace) {
  const { t } = useI18n();

  function ofState(state: LibrarySourceState) {
    return {
      ready: undefined,
      empty: t("library.admin.sources.empty"),
      notFound: t("library.admin.sources.notFound"),
      notReadable: t("library.admin.sources.notReadable", {
        uid: place.uid,
        gid: place.gid,
      }),
      noAnswer: t("library.admin.sources.noAnswer"),
      outside: t("library.admin.sources.outside", { dir: place.libraryDir }),
    }[state];
  }

  /** `invalidName` is what to say when the server refuses a name. */
  function ofFailure(failure: unknown, invalidName: string) {
    const reading = readFailure(failure);
    const field =
      reading?.kind === "api" ? reading.error.fields?.at(0) : undefined;
    const state = field?.field === "folder" && folderStates[field.code];
    if (state) return ofState(state);
    if (field?.field === "name" || field?.field === "games") return invalidName;
    return failureText(failure, t("errors.unknown"));
  }

  return { ofState, ofFailure };
}

/**
 * A browser has six connections to a server without HTTP/2, and one belongs to
 * the event stream. Drives that hang must leave some for everything else.
 */
const MAX_READS = 4;
let reads = 0;
const waiting: (() => void)[] = [];

async function inTurn<T>(read: () => Promise<T>): Promise<T> {
  if (reads < MAX_READS) reads += 1;
  else await new Promise<void>((resolve) => waiting.push(resolve));
  try {
    return await read();
  } finally {
    const next = waiting.shift();
    if (next) next();
    else reads -= 1;
  }
}

/** Looks into the folder of a source, which can take a while. */
export function useSourceFolders(id: string, place: LibraryPlace) {
  const { t } = useI18n();
  const { ofState } = useSourceProblem(place);
  const gone = new AbortController();
  const { signal } = gone;
  const busy = ref(true);
  const problem = ref<string>();
  const contents = ref<LibrarySourceFolders>();
  /** Folders that are no games yet, without those removed on purpose. */
  const fresh = computed(
    () => contents.value?.folders.filter(({ removed }) => !removed).length ?? 0,
  );

  async function look() {
    busy.value = true;
    problem.value = undefined;
    try {
      const { body } = await inTurn(() =>
        $registryFetch("GET /api/v1/admin/library/sources/{id}/folders", {
          params: { id },
          timeout: DRIVE_TIMEOUT,
          signal,
        }),
      );
      contents.value = body;
      problem.value = ofState(body.state);
    } catch (failure) {
      problem.value = failureText(failure, t("errors.unknown"));
    } finally {
      busy.value = false;
    }
  }

  // The page does not wait: a drive can take long.
  onMounted(look);
  onUnmounted(() => gone.abort());

  return { busy, problem, contents, fresh, look };
}
