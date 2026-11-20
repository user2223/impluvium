import type { $Fetch, FetchOptions } from "ofetch";
import type {
  ApiFetch,
  ApiFetchKey,
  ApiOptions,
} from "~/shared/api/transition/client";
import { type ApiError, failureMessage, readFailure } from "~/shared/api/error";
import { apiRoutes } from "~/shared/api/transition/generated/routes";
import {
  assertApiFetchOptions,
  resolveApiPath,
} from "~/shared/api/transition/request";
import { createBrowserTransport } from "./browser-transport";
import { advanceSessionContext, sessionContext } from "./session-context";

const transport = createBrowserTransport((url, options) =>
  ($fetch as unknown as $Fetch).raw(url, options),
);

export const $apiFetch: ApiFetch = (key, ...args) => {
  const route = apiRoutes[key];
  if (!route) throw new Error(`Unknown API route: ${key}`);
  const options = (args[0] ?? {}) as ApiOptions<ApiFetchKey>;
  assertApiFetchOptions(options);
  const { path, ...fetchOptions } = options;
  const request = resolveApiPath(route.path, path);
  if (
    route.method === "POST" &&
    (request.startsWith("/api/v1/auth/") || request === "/api/v1/setup")
  ) {
    advanceSessionContext();
  }
  return dropTransport(request, {
    ...fetchOptions,
    method: route.method,
    responseType: route.kind.startsWith("binary")
      ? "blob"
      : route.kind.startsWith("text")
        ? "text"
        : "json",
  });
};

/** A failed request. `apiError` is set only for a valid server catalog error. */
export type ApiRequestError = Error & { apiError?: ApiError };

async function dropTransport<T>(
  request: string,
  options: FetchOptions & { failTitle?: string } = {},
): Promise<T> {
  const generation = sessionContext().generation;
  const { failTitle, ...fetchOptions } = options;
  try {
    return (await transport(request, fetchOptions)) as T;
  } catch (error) {
    const reading = readFailure(error);
    // The original error is rethrown. Its own `data` getter cannot be
    // replaced, so `apiError` is the only typed view of the body.
    if (reading) {
      (error as ApiRequestError).apiError =
        reading.kind === "api" ? reading.error : undefined;
    }
    if (
      generation === sessionContext().generation &&
      !fetchOptions.signal?.aborted &&
      !(error instanceof DOMException && error.name === "AbortError") &&
      failTitle
    ) {
      createModal(
        ModalType.Notification,
        { title: failTitle, description: failureMessage(reading) },
        (_, close) => close(),
      );
    }
    throw error;
  }
}

/** This presentation hint never grants API permissions. */
export function isClientRequest() {
  return navigator.userAgent.startsWith("impluvium-desktop/");
}
