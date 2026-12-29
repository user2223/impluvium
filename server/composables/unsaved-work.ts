// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

interface Work {
  isUnsaved: () => boolean;
  /** Asks whether it may be lost. */
  question: string;
}

/** The page that is open, if something can be lost there. */
let open: Work | undefined;

/** Whether nothing gets lost, or the person agrees to it. */
export function mayLoseWork() {
  return !open?.isUnsaved() || window.confirm(open.question);
}

/** Asks before a page with unsaved work goes away. */
export function useUnsavedWork(work: Work) {
  const user = useUser();

  // Without an account there is nothing left to save. Whoever signs out is
  // asked before that.
  onBeforeRouteLeave(() => !user.value || mayLoseWork());

  function unload(event: BeforeUnloadEvent) {
    if (work.isUnsaved()) event.preventDefault();
  }
  onMounted(() => {
    open = work;
    window.addEventListener("beforeunload", unload);
  });
  onUnmounted(() => {
    // The next page may be there already.
    if (open === work) open = undefined;
    window.removeEventListener("beforeunload", unload);
  });
}
