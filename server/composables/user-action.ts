// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { failureText, readFailure } from "~/shared/api/error";
import type { AdminUser } from "~/shared/api/shapes/AdminUser";

interface Outcome {
  done: boolean;
  /** The account afterwards, `null` if it is gone, nothing without an answer. */
  now?: AdminUser | null;
}

/**
 * Runs what an administrator does with the account of somebody else, one action
 * at a time, and says why it failed.
 */
export function useUserAction() {
  const { t } = useI18n();
  const { signInAgain } = useRecentSignin();
  const busy = ref(false);
  const problem = ref<string>();

  /**
   * A failure without a problem leads to the sign-in page, because the last
   * sign-in is too old.
   */
  async function act(
    { id }: AdminUser,
    action: () => Promise<unknown>,
  ): Promise<Outcome> {
    if (busy.value) return { done: false };
    busy.value = true;
    problem.value = undefined;
    let done = false;
    try {
      try {
        await action();
        done = true;
      } catch (failure) {
        const reading = readFailure(failure);
        if (reading?.kind === "api" && reading.error.code === "forbidden") {
          await signInAgain();
        } else {
          problem.value = failureText(failure, t("errors.unknown"));
        }
      }
      // Also after a failure: perhaps only the answer got lost.
      const users = await fetchUsers().catch(() => undefined);
      return {
        done,
        now: users && (users.find((user) => user.id === id) ?? null),
      };
    } finally {
      busy.value = false;
    }
  }

  return { busy, problem, act };
}
