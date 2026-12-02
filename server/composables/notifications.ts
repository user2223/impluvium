import { failureStatus } from "../shared/api/error.ts";
import type { Notification } from "~/shared/api/shapes/Notification";
import { retryRegistryRead } from "../utils/retry-registry-read.ts";
import { sessionContext } from "./session-context.ts";
import { WebSocketHandler, type ConnectionStatus } from "./ws.ts";

export const useNotifications = () =>
  useState<Notification[]>("notifications", () => []);
export const useNotificationConnection = () =>
  useState<ConnectionStatus>("notification-connection", () => "closed");

export function startNotificationConnection() {
  const notifications = useNotifications();
  const status = useNotificationConnection();
  let revision = 0;
  let stopped = true;
  let unauthorized = false;
  let attempt = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let request: AbortController | undefined;
  let live = new Map<string, Notification>();
  const merge = (list: Notification[]) => {
    notifications.value = [
      ...new Map(list.map((item) => [item.id, item])).values(),
    ];
  };
  const stopRestore = () => {
    revision++;
    stopped = true;
    clearTimeout(timer);
    timer = undefined;
    request?.abort();
    request = undefined;
  };
  const current = (generation: number, epoch: number) =>
    !stopped &&
    revision === epoch &&
    generation === sessionContext().generation &&
    !!sessionContext().session;

  async function restore(
    generation: number,
    epoch: number,
    liveUpdates = true,
  ) {
    if (!current(generation, epoch)) return;
    const controller = new AbortController();
    request = controller;
    try {
      const signal = AbortSignal.any([
        controller.signal,
        AbortSignal.timeout(15000),
        sessionContext().signal,
      ]);
      const read = () =>
        $registryFetch("GET /api/v1/notifications", { signal });
      const { body: list } = liveUpdates
        ? await retryRegistryRead(read, signal)
        : await read();
      if (!current(generation, epoch)) return;
      if (
        !Array.isArray(list) ||
        list.some((item) => !item || typeof item.id !== "string")
      ) {
        throw new Error("The server returned an invalid notification list");
      }
      merge([...live.values(), ...list.filter((item) => !live.has(item.id))]);
      attempt = 0;
      if (liveUpdates) status.value = "connected";
    } catch (error) {
      if (!current(generation, epoch)) return;
      if (!liveUpdates) return;
      const code = failureStatus(error);
      if (code === 401 || code === 403) {
        unauthorized = true;
        stopped = true;
        status.value = "unauthenticated";
        return;
      }
      status.value = "interrupted";
      // A healthy socket does not reopen after an HTTP recovery failure. Retry
      // the snapshot independently, with bounded requests and backoff.
      const delay = Math.min(1000 * 2 ** attempt++, 30000);
      timer = setTimeout(() => {
        timer = undefined;
        void restore(generation, epoch);
      }, delay);
    } finally {
      if (request === controller) request = undefined;
    }
  }

  const ws = new WebSocketHandler(
    "/api/v1/notifications/ws",
    () => true,
    (value) => {
      status.value = value;
      if (value !== "connected") stopRestore();
      if (value === "unavailable") {
        // Load once without live updates; only a new session can try again.
        stopped = false;
        void restore(sessionContext().generation, revision, false);
      }
    },
    () => {
      stopRestore();
      unauthorized = false;
      live.clear();
      notifications.value = [];
    },
  );
  ws.listen((message) => {
    try {
      const item = JSON.parse(message) as Notification;
      if (!item || typeof item.id !== "string") return;
      live.set(item.id, item);
      merge([item, ...notifications.value.filter((old) => old.id !== item.id)]);
    } catch {
      // Ignore malformed frames without changing the current list.
    }
  });
  ws.onOpen(() => {
    stopRestore();
    if (unauthorized) {
      status.value = "unauthenticated";
      return;
    }
    stopped = false;
    attempt = 0;
    live = new Map();
    void restore(sessionContext().generation, revision);
  });
  return () => ws.dispose();
}
