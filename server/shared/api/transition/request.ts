/** Resolve and encode the parameters of an explicit route template. */
export function resolveApiPath(
  template: string,
  parameters: Readonly<Record<string, string | number>> = {},
): string {
  const used = new Set<string>();
  const path = template.replace(/:([A-Za-z0-9_]+)/g, (_, name: string) => {
    if (!Object.hasOwn(parameters, name)) {
      throw new Error(`Missing path parameter: ${name}`);
    }
    const value = parameters[name];
    if (
      value === "" ||
      value === "." ||
      value === ".." ||
      (typeof value !== "string" && typeof value !== "number")
    ) {
      throw new Error(`Invalid path parameter: ${name}`);
    }
    used.add(name);
    return encodeURIComponent(String(value));
  });
  for (const name of Object.keys(parameters)) {
    if (!used.has(name)) throw new Error(`Unexpected path parameter: ${name}`);
  }
  return path;
}

/** Reject options that could mutate a typed request after its identity is set. */
export function assertApiFetchOptions(options: object): void {
  for (const name of [
    "onRequest",
    "onRequestError",
    "onResponse",
    "onResponseError",
    "method",
    "params",
    "responseType",
    "baseURL",
    "parseResponse",
    "ignoreResponseError",
    "dispatcher",
    "agent",
  ]) {
    if (Reflect.get(options, name) !== undefined) {
      throw new Error(`Unsupported typed request option: ${name}`);
    }
  }
  const retryDelay = Reflect.get(options, "retryDelay");
  if (retryDelay !== undefined && typeof retryDelay !== "number") {
    throw new Error("Typed request retryDelay must be a number");
  }
}

export { requestFingerprint } from "../request-fingerprint.ts";
