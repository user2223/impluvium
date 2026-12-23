// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type {
  RegistryAnswer,
  RegistryArguments,
  RegistryFetch,
  RegistryKey,
  RegistryOptions,
} from "../shared/api/client";
import type { ApiError } from "../shared/api/error";
import { registryRoutes } from "../shared/api/generated/routes";
import {
  registryAnswer,
  registryBody,
  registryURL,
} from "../shared/api/request";
import { createRegistryTransport } from "./browser-transport";
import {
  advanceSessionContext,
  reportUnauthenticated,
} from "./session-context";

// Parsing runs inside the transport deadline and session boundary. Registry
// responses are never shared, including binary bodies and live streams.
export const $registryFetch: RegistryFetch = async <K extends RegistryKey>(
  key: K,
  ...args: RegistryArguments<NoInfer<K>>
): Promise<RegistryAnswer<K>> => {
  const route = registryRoutes[key];
  if (!route) throw new Error(`Unknown registry route: ${key}`);
  const options = (args[0] ?? {}) as RegistryOptions<RegistryKey>;
  for (const name of Object.keys(options)) {
    if (
      !["params", "query", "body", "headers", "timeout", "signal"].includes(
        name,
      )
    ) {
      throw new Error(`Unsupported registry request option: ${name}`);
    }
  }
  const url = registryURL(route, options.params, options.query);
  const headers = new Headers(options.headers);
  const body = registryBody(route.request.codec, options.body, headers);
  // Signing out changes the session only when it succeeds; signOut() ends the
  // context then.
  if (
    route.method === "POST" &&
    route.path !== "/api/v1/auth/signout" &&
    (route.path.startsWith("/api/v1/auth/") || route.path === "/api/v1/setup")
  ) {
    advanceSessionContext();
  }
  const transport = createRegistryTransport(
    async (request, transportOptions) => {
      const response = await fetch(request, {
        method: route.method,
        headers,
        ...(body === undefined ? {} : { body }),
        signal: transportOptions.signal,
        credentials: "same-origin",
        redirect: "manual",
      });
      // Browsers hide manual redirects as status 0. Never pretend that this is
      // the declared 302; navigation flows must use browser navigation instead.
      return registryAnswer(route, response);
    },
  );
  try {
    return (await transport(url, {
      ...(options.signal === undefined ? {} : { signal: options.signal }),
      ...(options.timeout === undefined ? {} : { timeout: options.timeout }),
    })) as RegistryAnswer<K>;
  } catch (error) {
    const { apiError } = error as { apiError?: ApiError };
    if (apiError?.code === "unauthenticated") reportUnauthenticated();
    throw error;
  }
};
