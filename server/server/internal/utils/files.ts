import fs from "node:fs";
import nodePath from "node:path";
import { type DecU64, formatU64, U64_MAX } from "../../../shared/api/dec64.ts";

export type FilesystemStats = { freeSpace: DecU64; totalSpace: DecU64 };

export function fsStats(folderPath: string): FilesystemStats | undefined {
  const stats = fs.statfsSync(folderPath, { bigint: true });
  const freeSpace = stats.bavail * stats.bsize;
  const totalSpace = stats.blocks * stats.bsize;
  if (
    freeSpace < 0n ||
    freeSpace > U64_MAX ||
    totalSpace < 0n ||
    totalSpace > U64_MAX
  ) {
    return undefined;
  }
  return { freeSpace: formatU64(freeSpace), totalSpace: formatU64(totalSpace) };
}

export function getFolderSize(folderPath: string): number {
  const files = fs.readdirSync(folderPath, { withFileTypes: true });

  const paths = files.map((file) => {
    const path = nodePath.join(folderPath, file.name);
    if (file.isDirectory()) {
      return getFolderSize(path);
    }
    if (file.isFile()) {
      return fs.statSync(path).size;
    }
    return 0;
  });

  return paths
    .flat(Infinity)
    .reduce(
      (accumulator: number, currentValue: number) => accumulator + currentValue,
      0,
    );
}
