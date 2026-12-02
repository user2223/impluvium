import {
  registrySockets,
  type RegistrySocketMap,
} from "../shared/api/generated/sockets.ts";
import { WebSocketHandler, type ConnectionStatus } from "./ws.ts";

const taskSocket = registrySockets["/api/v1/task"];
type TaskSocket = RegistrySocketMap[typeof taskSocket.path];
type TaskMessage = TaskSocket["serverToClient"]["json"];
type TaskServerText = TaskSocket["serverToClient"]["text"];
type TaskClientText = TaskSocket["clientToServer"]["text"];

const connect = "connect" satisfies TaskServerText;
const disconnectPrefix = "disconnect/" satisfies TaskServerText;
type ControlPrefix<Frame> = Frame extends `${infer Command}/${string}`
  ? `${Command}/`
  : never;
const errorPrefix = "error/" satisfies ControlPrefix<TaskServerText>;

function subscription(id: string): TaskClientText {
  return `connect/${id}`;
}

// JSON.parse already guarantees that an optional error is JSON. Only check
// the fields the client needs to apply an update.
function isTaskMessage(value: unknown): value is TaskMessage {
  if (value === null || typeof value !== "object") return false;
  const { id, name, progress, success, log, actions, reset } = value as Record<
    string,
    unknown
  >;
  return (
    typeof id === "string" &&
    typeof name === "string" &&
    typeof progress === "number" &&
    Number.isFinite(progress) &&
    typeof success === "boolean" &&
    Array.isArray(log) &&
    log.every((line) => typeof line === "string") &&
    Array.isArray(actions) &&
    actions.every((action) => typeof action === "string") &&
    (reset === undefined || typeof reset === "boolean")
  );
}

interface ObservedTask {
  snapshot: Ref<TaskMessage | undefined>;
  observers: number;
  phase: "pending" | "streaming" | "finished" | "rejected";
}

const taskStates = new Map<string, ObservedTask>();
let channel: WebSocketHandler | undefined;
export const useTaskReady = () => useState("taskready", () => false);
export const useTaskConnection = () =>
  useState<ConnectionStatus>("task-connection", () => "closed");

function clearTasks() {
  const tasks = [...taskStates.values()];
  taskStates.clear();
  for (const task of tasks) task.snapshot.value = undefined;
}

function removeTask(id: string, task: ObservedTask) {
  taskStates.delete(id);
  task.snapshot.value = undefined;
}

function requestTask(id: string, task: ObservedTask, ws = channel) {
  task.phase = "pending";
  task.snapshot.value = undefined;
  ws?.send(subscription(id));
}

function receivingTask(id: string) {
  const task = taskStates.get(id);
  if (task?.phase === "pending" || task?.phase === "streaming") return task;
}

export function startTaskConnection() {
  const ready = useTaskReady();
  const status = useTaskConnection();
  const ws = new WebSocketHandler(
    taskSocket.path,
    (session) => session.admin,
    (value) => {
      if (value === "unauthenticated") clearTasks();
      if (value !== "connected") ready.value = false;
      status.value = value;
    },
    clearTasks,
  );
  channel = ws;
  ws.onOpen(() => {
    for (const [id, task] of taskStates) {
      // A replacement socket only needs streams that still have a viewer.
      if (!task.observers) removeTask(id, task);
      else if (task.phase !== "finished") requestTask(id, task, ws);
    }
  });
  ws.listen((message) => {
    if (message === connect) {
      ready.value = true;
      status.value = "connected";
      return;
    }
    if (message.startsWith(disconnectPrefix)) {
      const id = message.slice(disconnectPrefix.length);
      const task = receivingTask(id);
      if (task) {
        task.phase = "finished";
        if (!task.observers) removeTask(id, task);
      }
      return;
    }
    if (message.startsWith(errorPrefix)) {
      const [id, title, ...description] = message
        .slice(errorPrefix.length)
        .split("/");
      if (!id || title === undefined || description.length === 0) return;
      const task = receivingTask(id);
      if (task) {
        task.phase = "rejected";
        if (!task.observers) {
          removeTask(id, task);
          return;
        }
        task.snapshot.value = {
          id,
          name: "Unknown task",
          success: false,
          progress: 0,
          error: { title, description: description.join("/") },
          log: [],
          actions: [],
        };
      }
      return;
    }

    let msg: unknown;
    try {
      msg = JSON.parse(message);
    } catch {
      return;
    }
    if (!isTaskMessage(msg)) return;
    const task = receivingTask(msg.id);
    if (!task) return;
    const previous =
      task.phase === "streaming" ? task.snapshot.value : undefined;
    task.phase = "streaming";
    task.snapshot.value =
      previous && !msg.reset
        ? { ...msg, log: [...previous.log, ...msg.log] }
        : msg;
  });
  return () => {
    ws.dispose();
    if (channel === ws) channel = undefined;
  };
}

export const useTask = (taskId: string): Ref<TaskMessage | undefined> => {
  const existing = taskStates.get(taskId);
  const task: ObservedTask = existing ?? {
    snapshot: ref(undefined),
    observers: 0,
    phase: "pending",
  };
  if (!existing) taskStates.set(taskId, task);
  task.observers++;
  if (getCurrentScope()) {
    onScopeDispose(() => {
      if (taskStates.get(taskId) !== task) return;
      task.observers--;
      if (
        !task.observers &&
        (task.phase === "finished" || task.phase === "rejected")
      ) {
        removeTask(taskId, task);
      }
    });
  }
  // Leave an active or pending stream on this socket to avoid a second catch-up.
  if (!existing || task.phase === "rejected") requestTask(taskId, task);
  return task.snapshot;
};
