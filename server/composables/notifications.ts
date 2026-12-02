import { failureStatus } from "../shared/api/error.ts";
import {
  registrySockets,
  type RegistrySocketMap,
} from "../shared/api/generated/sockets.ts";
import { retryRegistryRead } from "../utils/retry-registry-read.ts";
import { sessionContext } from "./session-context.ts";
import { WebSocketHandler, type ConnectionStatus } from "./ws.ts";

const notificationSocket = registrySockets["/api/v1/notifications/ws"];
type Notification =
  RegistrySocketMap[typeof notificationSocket.path]["serverToClient"]["json"];

const snapshotTimeout = 15000;

function isStringList(value: unknown): value is string[] {
  return (
    Array.isArray(value) && value.every((item) => typeof item === "string")
  );
}

function isTimestamp(value: unknown): value is string {
  if (typeof value !== "string" || value.length !== 24) return false;
  const date = new Date(value);
  return Number.isFinite(date.getTime()) && date.toISOString() === value;
}

function isNotification(value: unknown): value is Notification {
  if (typeof value !== "object" || value === null) return false;
  const item = value as Record<keyof Notification, unknown>;
  return (
    typeof item.id === "string" &&
    (item.nonce === null || typeof item.nonce === "string") &&
    typeof item.userId === "string" &&
    isStringList(item.acls) &&
    isTimestamp(item.created) &&
    typeof item.title === "string" &&
    typeof item.description === "string" &&
    isStringList(item.actions) &&
    typeof item.read === "boolean"
  );
}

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
    ].sort((left, right) => {
      if (left.created === right.created) return 0;
      return left.created < right.created ? 1 : -1;
    });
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
        AbortSignal.timeout(snapshotTimeout),
        sessionContext().signal,
      ]);
      const read = () =>
        $registryFetch("GET /api/v1/notifications", { signal });
      const answer = liveUpdates
        ? await retryRegistryRead(read, signal)
        : await read();
      if (!current(generation, epoch)) return;
      if (answer.status !== 200) {
        throw new Error(
          "The server returned an unexpected notification status",
        );
      }
      const list: Notification[] = answer.body;
      if (!Array.isArray(list) || !list.every(isNotification)) {
        throw new Error("The server returned an invalid notification list");
      }
      merge([
        // Tied live rows are displayed in arrival order, most recent first.
        ...[...live.values()].reverse(),
        ...list.filter((item) => !live.has(item.id)),
      ]);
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
    notificationSocket.path,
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
    let item: unknown;
    try {
      item = JSON.parse(message);
    } catch {
      return;
    }
    if (!isNotification(item)) return;
    live.delete(item.id);
    live.set(item.id, item);
    merge([item, ...notifications.value.filter((old) => old.id !== item.id)]);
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
