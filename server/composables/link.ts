// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { LinkInfo } from "~/shared/api/shapes/LinkInfo";
import { failureText, readFailure } from "~/shared/api/error";

/**
 * Takes the secret code out of the address of the page. It comes after the "#",
 * so the browser never sends it by itself, and it leaves the address bar before
 * anything else happens.
 */
export async function takeCode(): Promise<string> {
  const { hash, path } = useRoute();
  const code = new URLSearchParams(hash.slice(1)).get("code") ?? "";
  await useRouter().replace({ path, hash: "" });
  return code;
}

/** Whether a link does not count, or not any more. */
export function isInvalidLink(failure: unknown) {
  const reading = readFailure(failure);
  return reading?.kind === "api" && reading.error.code === "invalid_invite";
}

/**
 * What the link behind this code has decided. The code is gone from the
 * address, so after a failure the page has to try again by itself.
 */
export function useOneTimeLink(code: string, kind: LinkInfo["kind"]) {
  const { t } = useI18n();
  const link = ref<LinkInfo>();
  const problem = ref<string>();
  const canRetry = ref(false);

  async function open() {
    problem.value = undefined;
    canRetry.value = false;
    try {
      const { body } = await $registryFetch("POST /api/v1/auth/link", {
        body: { code },
        timeout: 15000,
      });
      if (body.kind === kind) link.value = body;
      else problem.value = t("auth.link.invalid");
    } catch (failure) {
      canRetry.value = !isInvalidLink(failure);
      problem.value = canRetry.value
        ? failureText(failure, t("errors.unknown"))
        : t("auth.link.invalid");
    }
  }

  return { link, problem, canRetry, open };
}

/** The name that the sign-in page shows, after somebody has used a link. */
export const useSigninName = () => useState("signin-name", () => "");
