// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { coalesce } from "../utils/coalesce.ts";
import { sessionContext } from "./session-context.ts";

const longestPause = 30000;
const pause = (first: number, failures: number) =>
  Math.min(first * 2 ** failures, longestPause);

// Get the id of a task that has changed, or nothing after a new connection:
// then hints may have been missed, and anything may have changed.
const listeners = new Set<(task?: string) => void>();
let stream: EventSource | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
let failures = 0;
let checkAccount: () => Promise<void>;

/**
 * Opens the one stream of this window. A hidden window has none: over HTTP/1.1
 * browsers open only six connections to a server, for all windows together.
 */
function connect() {
  clearTimeout(timer);
  if (stream || !listeners.size || document.visibilityState !== "visible") {
    return;
  }
  const opened = new EventSource("/api/v1/events");
  stream = opened;
  let since = Infinity;
  opened.addEventListener("open", () => {
    since = Date.now();
    for (const listener of [...listeners]) listener();
  });
  opened.addEventListener("task", ({ data }) => {
    for (const listener of [...listeners]) listener(data);
  });
  // Also when the server ends the stream, which it does every ten minutes.
  opened.addEventListener("error", () => {
    disconnect();
    if (Date.now() - since > longestPause) failures = 0;
    timer = setTimeout(
      async () => {
        // The browser does not say why it was refused. Without a session there is
        // nothing to connect for, and this check leads to the sign-in.
        await checkAccount();
        connect();
      },
      pause(1000, failures++),
    );
  });
}

function disconnect() {
  clearTimeout(timer);
  stream?.close();
  stream = undefined;
}

function followVisibility() {
  if (document.visibilityState !== "visible") return disconnect();
  for (const listener of [...listeners]) listener();
  connect();
}

/**
 * Keeps what a page shows up to date until it goes away or the session ends:
 * loads it now, when it may have changed, every 30 seconds and, after a failure,
 * with growing pauses. The stream makes this faster, but nothing depends on it.
 * A page has to call this before it waits for anything, or it could be gone by
 * then and nothing would end this.
 */
export function useLiveData({
  load,
  concerns = () => true,
  loadsItself = false,
}: {
  /** Fails if it is worth another try. The answer says whether it is final. */
  load: (signal: AbortSignal) => Promise<boolean>;
  /** Whether the page shows this task. */
  concerns?: (task: string) => boolean;
  /** The page loads its data the first time by itself. */
  loadsItself?: boolean;
}) {
  const nuxtApp = useNuxtApp();
  const controller = new AbortController();
  const { signal } = controller;
  let next: ReturnType<typeof setTimeout> | undefined;
  let failed = 0;

  const reload = coalesce(async () => {
    clearTimeout(next);
    if (signal.aborted) return;
    try {
      if (await load(signal)) stop();
      failed = 0;
    } catch {
      failed++;
    }
    if (signal.aborted) return;
    next = setTimeout(
      () => void reload(),
      failed ? pause(3000, failed) : longestPause,
    );
  });
  const listener = (task?: string) => {
    if (task === undefined || concerns(task)) void reload();
  };
  function stop() {
    controller.abort();
    clearTimeout(next);
    listeners.delete(listener);
    if (listeners.size) return;
    document.removeEventListener("visibilitychange", followVisibility);
    disconnect();
    failures = 0;
  }

  listeners.add(listener);
  // The others have a connection already, or wait for the next attempt.
  if (listeners.size === 1) {
    checkAccount = () => nuxtApp.runWithContext(checkSession);
    document.addEventListener("visibilitychange", followVisibility);
    connect();
  }
  if (loadsItself) next = setTimeout(() => void reload(), longestPause);
  else void reload();

  sessionContext().signal.addEventListener("abort", stop, { signal });
  onScopeDispose(stop);
  return reload;
}
