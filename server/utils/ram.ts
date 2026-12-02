// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { ChartColour } from "./colors.ts";
import { formatBytes } from "./format-bytes.ts";

const tibibyte = 1024n ** 4n;

export function formatRamBytes(bytes: bigint): string {
  if (bytes < 0n) return `${bytes} B`;
  if (bytes < 1024n * tibibyte) return formatBytes(bytes);
  // Keep TiB as the largest unit in the system monitor.
  const hundredths = (bytes * 100n + tibibyte / 2n) / tibibyte;
  const fraction = (hundredths % 100n).toString().padStart(2, "0");
  return `${hundredths / 100n}.${fraction} TiB`;
}

export function getRamBarColor(used: bigint, total: bigint): ChartColour {
  const scaled = used * 100n;
  if (scaled <= total * 70n) return "blue";
  if (scaled <= total * 90n) return "orange";
  return "red";
}
