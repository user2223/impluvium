// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { failureText, readFailure } from "~/shared/api/error";

/**
 * The text for a failed sign-in or setup. The server refuses both when the
 * page is open under another address than the configured one. The browser
 * cannot fix that, but it can say where to go.
 */
export function useSigninError() {
  const { t } = useI18n();
  return async (error: unknown) => {
    const reading = readFailure(error);
    if (reading?.kind === "api" && reading.error.code === "csrf_rejected") {
      const server = await $registryFetch("GET /api/v1").catch(() => undefined);
      if (server) {
        return t("auth.signin.wrongAddress", { address: server.body.external });
      }
    }
    return failureText(error, t("errors.unknown"));
  };
}
