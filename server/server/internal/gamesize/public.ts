// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { type DecU64, formatU64, parseU64 } from "../../../shared/api/dec64.ts";
import {
  type ManifestVersion,
  versionChain,
} from "../library/manifest/versions.ts";

export type PublicGameSizeVersion = ManifestVersion & {
  fileList: string[];
  negativeFileList: string[];
  manifest: string | null;
};

type ManifestChunk = {
  files: { filename: string; length: bigint }[];
};

export type PublicGameVersionSize = {
  versionId: string;
  installSize: DecU64;
  downloadSize: DecU64;
};

function parseLength(source: string): bigint {
  const token = /^(-?)(0|[1-9]\d*)(?:\.(\d+))?(?:[eE]([+-]?\d+))?$/.exec(
    source,
  );
  if (!token) throw new TypeError("Missing or invalid JSON file length");
  const [, sign, whole, fraction = "", exponent = "0"] = token;
  const digits = (whole + fraction).replace(/^0+/, "");
  if (!digits) return 0n;

  // The exponent locates the decimal point. Only the digits become the value.
  const integerLength = digits.length + Number(exponent) - fraction.length;
  if (
    sign === "-" ||
    !Number.isSafeInteger(integerLength) ||
    integerLength < 1 ||
    integerLength > 20 ||
    /[1-9]/.test(digits.slice(integerLength))
  ) {
    throw new RangeError("File length is outside the unsigned integer range");
  }
  return parseU64(digits.slice(0, integerLength).padEnd(integerLength, "0"));
}

function readChunks(manifest: string | null): ManifestChunk[] {
  if (manifest === null) throw new TypeError("Missing game version manifest");
  // Keep raw number tokens on their containing objects until we reach the files.
  const lengths = new WeakMap<object, string>();
  const { chunks } = JSON.parse(
    manifest,
    function (this: object, key, value: unknown, context?: { source: string }) {
      if (key === "length" && typeof value === "number" && context) {
        lengths.set(this, context.source);
      }
      return value;
    },
  ) as { chunks: Record<string, { files: { filename: string }[] }> };
  return Object.values(chunks).map(({ files }) => ({
    files: files.map((file) => ({
      filename: file.filename,
      length: parseLength(lengths.get(file) ?? ""),
    })),
  }));
}

/** Compute each version relative to a fresh install, in manifest version order. */
export function publicGameSizes(
  versions: PublicGameSizeVersion[],
): Map<string, PublicGameVersionSize | null> {
  const parsed = new Map<string, ManifestChunk[]>();
  const sizes = new Map<string, PublicGameVersionSize | null>();

  for (const [index, version] of versions.entries()) {
    const chain = versionChain(versions, index);
    if (!chain) {
      sizes.set(version.versionId, null);
      continue;
    }

    const files = new Map<string, PublicGameSizeVersion>();
    for (const part of chain) {
      for (const name of part.fileList) files.set(name, part);
      for (const name of part.negativeFileList) files.delete(name);
    }

    try {
      let installSize = 0n;
      let downloadSize = 0n;
      for (const part of new Set(files.values())) {
        let chunks = parsed.get(part.versionId);
        if (!chunks) {
          chunks = readChunks(part.manifest);
          parsed.set(part.versionId, chunks);
        }
        for (const chunk of chunks) {
          let needed = false;
          let chunkSize = 0n;
          for (const file of chunk.files) {
            chunkSize += file.length;
            if (files.get(file.filename) === part) {
              installSize += file.length;
              needed = true;
            }
          }
          if (needed) downloadSize += chunkSize;
        }
      }
      sizes.set(version.versionId, {
        versionId: version.versionId,
        installSize: formatU64(installSize),
        downloadSize: formatU64(downloadSize),
      });
    } catch {
      sizes.set(version.versionId, null);
    }
  }

  return sizes;
}
