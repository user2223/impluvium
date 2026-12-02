import { registryRoutes } from "../../shared/api/generated/routes.ts";
import { registrySockets } from "../../shared/api/generated/sockets.ts";
import inventory from "../route-inventory.json" with { type: "json" };

const registryApiRoutes = [
  ...Object.values(registryRoutes),
  ...Object.values(registrySockets).map((route) => ({ ...route, head: false })),
];
const registryKeys = new Set(
  registryApiRoutes.map(({ method, path }) => `${method} ${path}`),
);
const apiRoutes = [
  ...registryApiRoutes,
  ...inventory.handlers
    .filter(
      ({ method, path }) =>
        path.startsWith("/api/") && !registryKeys.has(`${method} ${path}`),
    )
    .map((route) => ({
      ...route,
      head: route.method === "GET" && route.kind !== "websocket",
    })),
];
const wildcardMethods = new Set([
  "GET",
  "HEAD",
  "POST",
  "PUT",
  "PATCH",
  "DELETE",
  "OPTIONS",
  "CONNECT",
  "TRACE",
]);

/** A namespace miss must stay an API error rather than reach Nuxt's renderer. */
export function matchesApiRoute(path: string, method: string) {
  const requestPath = path.replace(/\/$/, "");
  const segments = requestPath.split("/");
  const matchesMethod = (route: (typeof apiRoutes)[number]) =>
    route.method === method ||
    (route.method === "*" && wildcardMethods.has(method)) ||
    (method === "HEAD" && route.head);
  if (method === "HEAD") {
    // A literal GET route owns its path even when a parameter route also
    // matches. Keep an explicit HEAD handler if Nitro provides one.
    const literal = apiRoutes.filter(
      (route) =>
        route.path === requestPath &&
        ["GET", "HEAD", "*"].includes(route.method),
    );
    if (literal.length) return literal.some(matchesMethod);
  }
  return apiRoutes.some((route) => {
    if (!matchesMethod(route)) return false;
    const template = route.path.split("/");
    return (
      template.length === segments.length &&
      template.every(
        (segment, index) =>
          segment === segments[index] ||
          (/^\{\w+\}$/.test(segment) && segments[index] !== ""),
      )
    );
  });
}
