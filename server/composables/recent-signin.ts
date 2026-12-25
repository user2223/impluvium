// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Some actions need a sign-in from the last ten minutes. If it is missing, this
 * leads to the sign-in page, which leads back here.
 */
export function useRecentSignin() {
  const { fullPath } = useRoute();
  const router = useRouter();

  const signInAgain = () =>
    router.push({
      path: "/auth/signin",
      query: { redirect: fullPath, superlevel: "true" },
    });

  /** Whether the action can begin. */
  async function check() {
    const { body: isRecent } = await $registryFetch(
      "GET /api/v1/user/superlevel",
      { timeout: 15000 },
    );
    if (!isRecent) await signInAgain();
    return isRecent;
  }

  return { check, signInAgain };
}
