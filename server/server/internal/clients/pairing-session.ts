import type { MinimumRequestObject } from "~/server/h3";
import sessionHandler from "~/server/internal/session";

export async function requirePairingSession(request: MinimumRequestObject) {
  const authenticated = (await sessionHandler.getSession(request))
    ?.authenticated;
  if (!authenticated || !(authenticated.level >= authenticated.requiredLevel))
    throw createError({ statusCode: 403 });

  return authenticated;
}
