import {
  registrySockets,
  type RegistrySocketMap,
} from "../shared/api/generated/sockets.ts";
import { WebSocketHandler, type ConnectionStatus } from "./ws.ts";

const systemSocket = registrySockets["/api/v1/admin/system-data/ws"];
type SystemSample =
  RegistrySocketMap[typeof systemSocket.path]["serverToClient"]["json"];
type SystemData = Omit<SystemSample, "totalRam" | "freeRam"> & {
  totalRam: bigint;
  freeRam: bigint;
};

const emptySystemData = (): SystemData => ({
  totalRam: 0n,
  freeRam: 0n,
  cpuLoad: 0,
  cpuCores: 0,
});

export const useSystemData = () =>
  useState<SystemData>("system-data", emptySystemData);
export const useSystemConnection = () =>
  useState<ConnectionStatus>("system-connection", () => "closed");

function isRamBytes(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

const jsonToken = /("(?:[^"\\]|\\.)*")(\s*:)?|[{}[\]]|[^{}[\]",:\s]+/g;
const systemFields: ReadonlySet<string> = new Set([
  "totalRam",
  "freeRam",
  "cpuLoad",
  "cpuCores",
] satisfies (keyof SystemSample)[]);

function hasValidSystemTokens(message: string): boolean {
  // Only scan frames already accepted by JSON.parse. The source tokens
  // expose fractional values and duplicate names hidden by the parsed object.
  const seen = new Set<string>();
  let depth = 0;
  let expectingInteger = false;
  for (const [token, name, colon] of message.matchAll(jsonToken)) {
    if (expectingInteger) {
      if (!/^(?:0|[1-9]\d*)$/.test(token)) return false;
      expectingInteger = false;
    } else if (token === "{" || token === "[") {
      depth++;
    } else if (token === "}" || token === "]") {
      depth--;
    } else if (depth === 1 && name && colon) {
      const field: string = JSON.parse(name);
      if (!systemFields.has(field)) continue;
      if (seen.has(field)) return false;
      seen.add(field);
      expectingInteger = field !== "cpuLoad";
    }
  }
  return !expectingInteger;
}

function readSystemSample(message: string): SystemSample | undefined {
  let value: unknown;
  try {
    value = JSON.parse(message);
  } catch {
    return;
  }
  if (typeof value !== "object" || value === null) return;
  const { totalRam, freeRam, cpuLoad, cpuCores } = value as Record<
    string,
    unknown
  >;
  if (
    !isRamBytes(totalRam) ||
    !isRamBytes(freeRam) ||
    typeof cpuLoad !== "number" ||
    !Number.isFinite(cpuLoad) ||
    typeof cpuCores !== "number" ||
    !Number.isInteger(cpuCores) ||
    cpuCores < 0 ||
    cpuCores > 0xffff_ffff ||
    !hasValidSystemTokens(message)
  ) {
    return;
  }
  return { totalRam, freeRam, cpuLoad, cpuCores };
}

export function startSystemConnection() {
  const data = useSystemData();
  const status = useSystemConnection();
  const ws = new WebSocketHandler(
    systemSocket.path,
    (session) => session.admin,
    (value) => {
      status.value = value;
    },
    () => {
      data.value = emptySystemData();
    },
  );
  ws.listen((message) => {
    const next = readSystemSample(message);
    if (!next) return;
    data.value = {
      ...next,
      totalRam: BigInt(next.totalRam),
      freeRam: BigInt(next.freeRam),
    };
    status.value = "connected";
  });
  return () => ws.dispose();
}
