import { failureStatus, readFailure } from "~/shared/api/error";
import type { CurrentUser } from "~/shared/api/shapes/CurrentUser";
import {
  advanceSessionContext,
  confirmSessionContext,
  sessionContext,
} from "./session-context";

// Undefined means the account is still unloaded. A null response is anonymous.
export const useUser = () => useState<CurrentUser | undefined>(undefined);
async function loadUser(onConfirmed?: (generation: number) => void) {
  const user = useUser();
  if (user.value === null) return;

  const generation = sessionContext().generation;
  const { body: value } = await $registryFetch("GET /api/v1/user", {
    timeout: 15000,
  });
  if (generation !== sessionContext().generation) return;
  confirmSessionContext(value);
  onConfirmed?.(sessionContext().generation);
  user.value = value;
}

export const updateUser = () => loadUser();

let initialization: { generation: number; promise: Promise<void> } | undefined;

/** Share the startup decision, including failure, across the router and app. */
export function initializeUser(): Promise<void> {
  const generation = sessionContext().generation;
  if (initialization?.generation === generation) return initialization.promise;
  const promise = loadUser((confirmedGeneration) => {
    // Confirming the initial user can itself advance the session generation.
    if (initialization?.promise === promise) {
      initialization.generation = confirmedGeneration;
    }
  });
  initialization = { generation, promise };
  return promise;
}

export async function completeSignin() {
  const route = useRoute();
  const router = useRouter();

  const user = useUser();
  advanceSessionContext();
  user.value = undefined;
  announceSessionChange();
  const generation = sessionContext().generation;
  let value: CurrentUser;
  try {
    ({ body: value } = await $registryFetch("GET /api/v1/user", {
      timeout: 15000,
    }));
  } catch {
    // The session has begun, so the form must not look as if signing in had
    // failed. A fresh start loads the account or says what is wrong.
    window.location.assign("/");
    return;
  }
  if (generation !== sessionContext().generation) return;
  confirmSessionContext(value);
  user.value = value;
  await router.push(route.query.redirect?.toString() ?? "/");
}

/** Fails without any change when the server could not end the session. */
export async function signOut() {
  const user = useUser();
  const router = useRouter();
  await $registryFetch("POST /api/v1/auth/signout");
  advanceSessionContext();
  user.value = null;
  announceSessionChange();
  await router.push("/auth/signin");
}

/**
 * Changes the password of the signed-in account and says what became of it.
 * Without a clear answer the password may be the new one already, so the text
 * must not claim that nothing happened.
 */
export function usePasswordChange() {
  const { t } = useI18n();
  const user = useUser();
  return async (currentPassword: string, newPassword: string) => {
    try {
      await $registryFetch("POST /api/v1/user/password", {
        body: { currentPassword, newPassword },
        timeout: 15000,
      });
      // Whatever is under way still has the old session, which has ended. The
      // end of the context also forgets the account, which stays the same.
      const account = user.value;
      advanceSessionContext();
      confirmSessionContext(account ?? null);
      user.value = account;
      announceSessionChange();
      return { changed: true, text: t("account.password.changed") };
    } catch (failure) {
      const reading = readFailure(failure);
      const status = failureStatus(failure) ?? 0;
      const error = reading?.kind === "api" ? reading.error : undefined;
      if (
        !error ||
        (error.code !== "not_ready" && (status >= 500 || status === 408))
      ) {
        return { changed: false, text: t("account.password.unclear") };
      }
      const field = error.fields?.[0]?.field;
      if (field === "currentPassword") {
        return { changed: false, text: t("account.password.wrong") };
      }
      if (field === "newPassword") {
        return { changed: false, text: t("account.password.tooShort") };
      }
      return { changed: false, text: error.message };
    }
  };
}
