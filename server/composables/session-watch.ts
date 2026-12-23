// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { $registryFetch } from "./request";
import {
  advanceSessionContext,
  onUnauthenticated,
  sessionContext,
} from "./session-context";

// Every window of the browser shares the session cookie, so signing in or out
// in one of them changes all.
let otherWindows: BroadcastChannel | undefined;

/** Tells the other windows that the session is another one now. */
export function announceSessionChange() {
  otherWindows?.postMessage("changed");
}

let running: Promise<void> | undefined;
let again = false;

/**
 * Asks who is signed in, and acts only if that is not the account that this
 * window shows. Otherwise a half-filled form would get lost. A call during a
 * check leads to one more, because the answer may already be outdated.
 */
export function checkSession(): Promise<void> {
  if (running) {
    again = true;
    return running;
  }
  // Only available before the first answer.
  const user = useUser();
  const router = useRouter();
  running = (async () => {
    do {
      again = false;
      await compareSession(user, router);
    } while (again);
  })().finally(() => {
    running = undefined;
  });
  return running;
}

/** Where a visitor wanted to go before the sign-in page, if it is on this server. */
function destination(redirect: unknown) {
  const { origin } = window.location;
  if (typeof redirect !== "string" || !URL.canParse(redirect, origin)) {
    return "/";
  }
  // Browsers ignore some characters in addresses, so only the result counts.
  const url = new URL(redirect, origin);
  return url.origin === origin ? url.pathname + url.search + url.hash : "/";
}

async function compareSession(
  user: ReturnType<typeof useUser>,
  router: ReturnType<typeof useRouter>,
) {
  // Undefined while this window signs in itself.
  if (user.value === undefined) return;
  const { generation, session: shown } = sessionContext();
  const answer = await $registryFetch("GET /api/v1/user", {
    timeout: 15000,
  }).catch(() => undefined);
  // Without an answer nobody knows, so nothing changes.
  if (!answer || generation !== sessionContext().generation) return;
  const current = answer.body;
  if (current?.id === shown?.id && current?.admin === shown?.admin) return;

  const { fullPath, query } = router.currentRoute.value;
  const onSigninPage = fullPath.startsWith("/auth/");
  if (current) {
    if (onSigninPage) window.location.assign(destination(query.redirect));
    else window.location.reload();
    return;
  }
  advanceSessionContext();
  user.value = null;
  if (!onSigninPage) {
    await router.push({ path: "/auth/signin", query: { redirect: fullPath } });
  }
}

/** Keeps this window up to date until the returned function is called. */
export function startSessionWatch() {
  const nuxtApp = useNuxtApp();
  const check = () => void nuxtApp.runWithContext(checkSession);
  const whenVisible = () => {
    if (document.visibilityState === "visible") check();
  };
  const channel = new BroadcastChannel("impluvium-session");
  otherWindows = channel;
  channel.addEventListener("message", check);
  document.addEventListener("visibilitychange", whenVisible);
  const stopListening = onUnauthenticated(check);
  return () => {
    channel.close();
    otherWindows = undefined;
    document.removeEventListener("visibilitychange", whenVisible);
    stopListening();
  };
}
