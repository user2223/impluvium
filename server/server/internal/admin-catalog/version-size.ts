// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { formatU64, parseU64 } from "../../../shared/api/dec64.ts";

type ManifestSizes = {
  size?: unknown;
  chunks?: Record<string, { files: { filename: string; length: unknown }[] }>;
};

type DownloadSelection = {
  manifests: Record<string, { chunks: Record<string, unknown> }>;
  fileList: Record<string, string>;
};

export function readManifestSizes(
  manifest: unknown,
): ManifestSizes | undefined {
  if (typeof manifest === "string") {
    // Read integer tokens from the stored JSON text before they lose precision.
    try {
      manifest = JSON.parse(
        manifest,
        (key: string, value: unknown, context?: { source?: string }) =>
          (key === "size" || key === "length") && typeof value === "number"
            ? (context?.source ?? value)
            : value,
      );
    } catch {
      // The reviver can also fail while traversing deeply nested JSON.
      return undefined;
    }
  }
  if (manifest && typeof manifest === "object" && !Array.isArray(manifest)) {
    return manifest as ManifestSizes;
  }
  return undefined;
}

function bytes(value: unknown): bigint {
  if (typeof value === "string") return parseU64(value);
  if (typeof value === "number" && Number.isSafeInteger(value) && value >= 0)
    return BigInt(value);
  throw new RangeError("Manifest byte count is unavailable or imprecise");
}

export function diskSize(manifest: ManifestSizes | undefined): string | null {
  if (!manifest) return null;
  try {
    return formatU64(bytes(manifest.size));
  } catch {
    return null;
  }
}

export function clientSize(
  versionId: string,
  selection: DownloadSelection,
  manifests: ReadonlyMap<string, ManifestSizes>,
) {
  let installSize = 0n;
  let downloadSize = 0n;
  // The download planner resolves deltas and selects chunks. Use the original
  // manifest lengths for those chunks and the planner's final file ownership.
  for (const [owner, selected] of Object.entries(selection.manifests)) {
    const chunks = manifests.get(owner)?.chunks;
    if (!chunks)
      throw new Error("Download selection no longer matches the game");
    for (const id of Object.keys(selected.chunks)) {
      for (const file of chunks[id].files) {
        const length = bytes(file.length);
        downloadSize += length;
        if (selection.fileList[file.filename] === owner) installSize += length;
      }
    }
  }
  return {
    versionId,
    installSize: formatU64(installSize),
    downloadSize: formatU64(downloadSize),
  };
}
