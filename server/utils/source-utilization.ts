// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { parseU64 } from "../shared/api/dec64.ts";
import { formatByteSize, percentage } from "../shared/api/numbers.ts";
import type { LibraryFsStats } from "../shared/api/shapes/LibraryFsStats";
import type { ChartColour } from "./colors";

export function sourceUtilization(
  stats: LibraryFsStats | undefined,
): { percentage: number; color: ChartColour } | undefined {
  if (stats === undefined) return undefined;
  const total = parseU64(stats.totalSpace);
  const used = total - parseU64(stats.freeSpace);
  const scaledUsed = used * 100n;
  const color =
    scaledUsed > total * 90n
      ? "red"
      : scaledUsed > total * 70n
        ? "orange"
        : "blue";
  return { percentage: percentage(used, total), color };
}

export function formatSourceBytes(bytes: string): string {
  const value = parseU64(bytes);
  const tebibyte = 1024n ** 4n;
  if (value < 1024n * tebibyte) return formatByteSize(value);

  const hundredths = (value * 100n + tebibyte / 2n) / tebibyte;
  const fraction = (hundredths % 100n).toString().padStart(2, "0");
  return `${hundredths / 100n}.${fraction} TiB`;
}
