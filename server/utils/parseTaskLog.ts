import type { TaskLog } from "../shared/api/shapes/TaskLog";

const labelNumberMap: Partial<Record<number, string>> = {
  100: "silent",
  60: "fatal",
  50: "error",
  40: "warn",
  30: "info",
  20: "debug",
  10: "trace",
  0: "off",
};

export function parseTaskLog(logStr?: string): TaskLog {
  const empty: TaskLog = { msg: "", time: "", level: "" };
  if (!logStr) return empty;
  let log: unknown;
  try {
    log = JSON.parse(logStr);
  } catch {
    return empty;
  }
  if (log === null || typeof log !== "object") return empty;
  // Older stored logs used message and timestamp and could omit the level.
  const {
    message,
    timestamp,
    msg = message,
    time = timestamp,
    level,
    prefix,
  } = log as Record<string, unknown>;
  const label =
    typeof level === "number"
      ? (labelNumberMap[level] ?? String(level))
      : level;
  return {
    msg: typeof msg === "string" ? msg : "",
    time: typeof time === "string" ? time : "",
    level: typeof label === "string" ? label : "",
    ...(typeof prefix === "string" ? { prefix } : {}),
  };
}
