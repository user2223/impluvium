// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { $registryFetch } from "../composables/request";
import {
  confirmSessionContext,
  sessionContext,
} from "../composables/session-context";
import {
  failureMessage,
  failureStatus,
  readFailure,
} from "../shared/api/error";

const sessionLookupOptions = {
  headers: { "Cache-Control": "no-cache, no-store" },
  timeout: 15000,
};

function sessionLookupError(error: unknown) {
  return createError({
    statusCode: failureStatus(error) ?? 500,
    message: failureMessage(readFailure(error)),
  });
}

function readAccount(generation: number) {
  return $registryFetch("GET /api/v1/user", sessionLookupOptions).then(
    ({ body }) => body,
    (error: unknown) => {
      if (generation !== sessionContext().generation) return undefined;
      // Nitro sends 204 for a null account. The registry sends 200 with JSON null.
      if (failureStatus(error) === 204) return null;
      throw sessionLookupError(error);
    },
  );
}

// Nuxt runs global middleware alphabetically. Check for pending MFA before
// require-user sends visitors without a loaded account to the sign-in page.
export default defineNuxtRouteMiddleware(async (to) => {
  if (useError().value !== undefined) return;
  if (!/^\/client\/(?:authorize\/[^/]+|code)\/?$/i.test(to.path)) return;

  const user = useUser();
  const generation = sessionContext().generation;
  let account = await readAccount(generation);
  if (account === undefined || generation !== sessionContext().generation) {
    return abortNavigation();
  }

  let needsMfa = false;
  if (account === null) {
    const methods = await $registryFetch(
      "GET /api/v1/auth/mfa",
      sessionLookupOptions,
    ).catch((error: unknown) => {
      const status = failureStatus(error);
      if (
        status === 401 ||
        status === 403 ||
        generation !== sessionContext().generation
      ) {
        return undefined;
      }
      throw sessionLookupError(error);
    });
    if (generation !== sessionContext().generation) return abortNavigation();

    // Enrolled methods can still be listed after sign-in completes in another tab.
    account = await readAccount(generation);
    if (account === undefined || generation !== sessionContext().generation) {
      return abortNavigation();
    }
    needsMfa = !!methods?.body.length;
  }

  confirmSessionContext(account);
  user.value = account;
  if (account === null && needsMfa) {
    return navigateTo({ path: "/auth/mfa", query: { redirect: to.fullPath } });
  }
});
