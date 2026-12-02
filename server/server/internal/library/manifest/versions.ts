// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { createHash } from "node:crypto";
import type { Prisma } from "~/prisma/client/client";

export const manifestVersionOrder: Prisma.GameVersionOrderByWithRelationInput[] =
  [{ versionIndex: "desc" }, { versionId: "asc" }];

export type ManifestVersion = {
  versionId: string;
  versionIndex: number;
  delta: boolean;
};

/** Resolve a chain from the shared database order, with the base first. */
export function versionChain<T extends ManifestVersion>(
  ordered: readonly T[],
  index: number,
): T[] | null {
  let version = ordered[index];
  const chain = [version];
  for (
    let older = index + 1;
    version.delta && older < ordered.length;
    older++
  ) {
    const candidate = ordered[older];
    if (candidate.versionIndex >= version.versionIndex) continue;
    version = candidate;
    chain.push(version);
  }
  return version.delta ? null : chain.reverse();
}

export function manifestCacheKey(
  chain: readonly ManifestVersion[],
  previous?: readonly ManifestVersion[],
): string {
  const revision = (versions: readonly ManifestVersion[]) =>
    versions.map(({ versionId, versionIndex, delta }) => [
      versionId,
      versionIndex,
      delta,
    ]);
  return createHash("sha256")
    .update(JSON.stringify([revision(chain), previous && revision(previous)]))
    .digest("hex");
}
