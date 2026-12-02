import type { Prisma } from "~/prisma/client/client";
import cacheHandler from "../../cache";
import prisma from "../../db/database";
import { castManifest, type DropletManifest } from "./utils";
import {
  manifestCacheKey,
  type ManifestVersion,
  manifestVersionOrder,
  versionChain,
} from "./versions";

export type DownloadManifestDetails = {
  /***
   * Version ID to manifest
   */
  manifests: { [key: string]: DropletManifest };
  /***
   * File name to version ID
   */
  fileList: { [key: string]: string };
  /// Size on disk after download
  installSize: number;
  /// Size of download
  downloadSize: number;
};

function convertMap<T>(map: Map<string, T>): { [key: string]: T } {
  return Object.fromEntries(map.entries().toArray());
}
const manifestCache =
  cacheHandler.createCache<DownloadManifestDetails>("manifestCache");

export async function createDownloadManifestDetails(
  versionId: string,
  previous?: string,
  refresh = false,
): Promise<DownloadManifestDetails> {
  const requested = previous ? [versionId, previous] : [versionId];
  return prisma.$transaction(
    async (db) => {
      const versions = await db.gameVersion.findMany({
        where: {
          game: { versions: { some: { versionId: { in: requested } } } },
        },
        orderBy: manifestVersionOrder,
        select: {
          gameId: true,
          versionId: true,
          delta: true,
          versionIndex: true,
        },
      });

      function chainFor(id: string) {
        const version = versions.find(({ versionId }) => versionId === id);
        if (!version)
          throw createError({ statusCode: 404, message: "Version not found" });
        const ordered = versions.filter(
          ({ gameId }) => gameId === version.gameId,
        );
        const chain = versionChain(ordered, ordered.indexOf(version));
        if (!chain)
          throw createError({
            statusCode: 500,
            message: "Delta version without version underneath it.",
          });
        return chain;
      }

      return buildDownloadManifest(
        db,
        chainFor(versionId),
        previous ? chainFor(previous) : undefined,
        refresh,
      );
    },
    { isolationLevel: "RepeatableRead" },
  );
}

async function buildDownloadManifest(
  db: Prisma.TransactionClient,
  chain: ManifestVersion[],
  previous: ManifestVersion[] | undefined,
  refresh: boolean,
): Promise<DownloadManifestDetails> {
  const manifestKey = manifestCacheKey(chain, previous);
  if (!refresh) {
    const cached = await manifestCache.get(manifestKey);
    if (cached != null) return cached;
  }

  const rows = await db.gameVersion.findMany({
    where: { versionId: { in: chain.map(({ versionId }) => versionId) } },
    select: {
      versionId: true,
      fileList: true,
      negativeFileList: true,
      dropletManifest: true,
    },
  });
  const byId = new Map(rows.map((version) => [version.versionId, version]));
  const versionOrder = chain.map(({ versionId }) => byId.get(versionId)!);

  const fileList = new Map<string, string>();
  for (const version of versionOrder) {
    for (const file of version.fileList) {
      fileList.set(file, version.versionId);
    }
    for (const negFile of version.negativeFileList) {
      fileList.delete(negFile);
    }
  }

  let installSize = 0;
  let downloadSize = 0;

  const existingChunks = previous
    ? await buildDownloadManifest(db, previous, undefined, false)
    : undefined;

  // Now that we have our file list, filter the manifests
  const manifests = new Map<string, DropletManifest>();
  for (const version of versionOrder) {
    const files = fileList
      .entries()
      .filter(([, versionId]) => version.versionId === versionId)
      .toArray();
    if (files.length == 0) continue;
    const fileNames = Object.fromEntries(files);
    const manifest = castManifest(version.dropletManifest);
    const filteredChunks = Object.fromEntries(
      Object.entries(manifest.chunks).filter(([_, chunkData]) => {
        //if(existingChunks && existingChunks.manifests[version.versionId]?.chunks?.[chunkId]) return false;
        let flag = false;
        chunkData.files.forEach((fileEntry) => {
          if (
            existingChunks &&
            existingChunks.fileList[fileEntry.filename] == version.versionId
          )
            return;
          if (fileNames[fileEntry.filename]) {
            flag = true;
            installSize += fileEntry.length;
          }
        });
        // If we have to download this chunk, add it's length
        if (flag) {
          downloadSize += chunkData.files
            .map((v) => v.length)
            .reduce((a, b) => a + b, 0);
        }
        return flag;
      }),
    );
    manifests.set(version.versionId, {
      ...manifest,
      chunks: filteredChunks,
    });
  }

  const result = {
    fileList: convertMap(fileList),
    manifests: convertMap(manifests),
    installSize,
    downloadSize,
  };
  await manifestCache.set(manifestKey, result);

  return result;
}
