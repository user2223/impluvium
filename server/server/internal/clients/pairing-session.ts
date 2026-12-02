import type { H3Event } from "h3";
import type { MinimumRequestObject } from "~/server/h3";
import { systemConfig } from "~/server/internal/config/sys-conf";
import sessionHandler from "~/server/internal/session";

export async function requirePairingSession(request: MinimumRequestObject) {
  const authenticated = (await sessionHandler.getSession(request))
    ?.authenticated;
  if (!authenticated || !(authenticated.level >= authenticated.requiredLevel))
    throw createError({ statusCode: 403 });

  return authenticated;
}

export function requirePairingOrigin(event: H3Event) {
  // The raw request headers preserve empty values. Node joins duplicate values
  // for these fields, and a joined value cannot match a permitted value.
  const headers = event.node.req.headers;
  const origin = headers.origin;
  const site = headers["sec-fetch-site"];
  // The SPA's no-referrer policy can serialize the Origin of a POST as null.
  if (event.method === "POST" && origin === "null" && site === "same-origin") {
    return;
  }
  if (origin !== undefined) {
    if (
      origin === new URL(systemConfig.getExternalUrl()).origin &&
      (site === undefined || site === "same-origin" || site === "none")
    ) {
      return;
    }
  } else if (event.method === "GET") {
    // Plain HTTP same-origin requests can omit both Origin and Fetch Metadata.
    if (
      site === "same-origin" ||
      (site === undefined && headers["x-impluvium-pairing"] === "claim")
    ) {
      return;
    }
  }
  throw createError({ statusCode: 403 });
}
