import type { Prisma } from "~/prisma/client/client";
import aclManager from "~/server/internal/acls";
import cacheHandler from "~/server/internal/cache";
import prisma from "~/server/internal/db/database";
import {
  publicGameSizes,
  type PublicGameSizeVersion,
  type PublicGameVersionSize,
} from "~/server/internal/gamesize/public";
import {
  manifestCacheKey,
  type ManifestVersion,
  manifestVersionOrder,
  versionChain,
} from "~/server/internal/library/manifest/versions";
import { getAgeRestrictionFilter } from "~/server/internal/utils/ageRestrictions";
import { parseU64 } from "~/shared/api/dec64";

const sizeCache = cacheHandler.createCache<{
  size: PublicGameVersionSize | null;
}>("publicGameSizes");

async function getPublicGameSizes(
  db: Prisma.TransactionClient,
  gameId: string,
  versions: ManifestVersion[],
): Promise<Array<PublicGameVersionSize | null>> {
  const keys = versions.map((_, index) => {
    const chain = versionChain(versions, index);
    return chain ? manifestCacheKey(chain) : null;
  });
  const cached = await Promise.all(
    keys.map((key) => (key === null ? null : sizeCache.get(key))),
  );
  if (keys.every((key, index) => key === null || cached[index] != null)) {
    return cached.map((entry) => entry?.size ?? null);
  }

  const manifests = await db.$queryRaw<PublicGameSizeVersion[]>`
    SELECT "versionId", "versionIndex", delta,
           COALESCE("fileList", ARRAY[]::text[]) AS "fileList",
           COALESCE("negativeFileList", ARRAY[]::text[]) AS "negativeFileList",
           "dropletManifest" #>> '{}' AS manifest
    FROM "GameVersion"
    WHERE "gameId" = ${gameId}
  `;
  const byId = new Map(
    manifests.map((version) => [version.versionId, version]),
  );
  const calculated = publicGameSizes(
    versions.map(({ versionId }) => byId.get(versionId)!),
  );
  return Promise.all(
    versions.map(async ({ versionId }, index) => {
      const key = keys[index];
      const size = calculated.get(versionId) ?? null;
      if (key !== null && cached[index] == null) {
        await sizeCache.set(key, { size });
      }
      return size;
    }),
  );
}

export default defineEventHandler(async (h3) => {
  const user = await aclManager.getUserACL(h3, ["store:read"]);
  if (!user) throw createError({ statusCode: 403 });

  const gameId = getRouterParam(h3, "id");
  if (!gameId)
    throw createError({
      statusCode: 400,
      statusMessage: "Missing gameId in route params (somehow...?)",
    });

  // Check age restrictions before the heavy fetch
  const ageFilter = await getAgeRestrictionFilter(user.id, user.admin);
  // Version order and manifest data must describe the same delta chain.
  const { game, reviews, sizes } = await prisma.$transaction(
    async (db) => {
      if (ageFilter) {
        const allowed = await db.game.count({
          where: { id: gameId, ...ageFilter },
        });
        if (allowed === 0)
          throw createError({
            statusCode: 404,
            statusMessage: "Game not found",
          });
      }

      const game = await db.game.findUnique({
        where: { id: gameId },
        include: {
          versions: {
            select: {
              versionId: true,
              versionIndex: true,
              delta: true,
              launches: { select: { platform: true } },
              setups: { select: { platform: true } },
            },
            orderBy: manifestVersionOrder,
          },
          publishers: {
            select: {
              id: true,
              mName: true,
              mShortDescription: true,
              mLogoObjectId: true,
            },
          },
          developers: {
            select: {
              id: true,
              mName: true,
              mShortDescription: true,
              mLogoObjectId: true,
            },
          },
          tags: true,
          ageRatings: true,
          playtime: {
            where: { userId: user.id },
          },
        },
      });

      if (!game)
        throw createError({ statusCode: 404, statusMessage: "Game not found" });

      const [reviews, sizes] = await Promise.all([
        db.$queryRaw<
          {
            average: number | null;
            count: string | null;
          }[]
        >`
          SELECT AVG("mReviewRating") AS average,
                 SUM("mReviewCount"::numeric)::text AS count
          FROM "GameRating"
          WHERE "gameId" = ${game.id}
        `,
        getPublicGameSizes(db, game.id, game.versions),
      ]);
      return { game, reviews, sizes };
    },
    { isolationLevel: "RepeatableRead" },
  );
  const { versions, ...gameDetail } = game;
  const [{ average, count }] = reviews;

  const platforms = new Set(
    versions.flatMap((v) => [
      ...v.setups.map((v) => v.platform),
      ...v.launches.map((v) => v.platform),
    ]),
  );

  return {
    game: gameDetail,
    rating: {
      _avg: { mReviewRating: average },
      _sum: {
        mReviewCount: count === null ? null : parseU64(count).toString(),
      },
    },
    sizes,
    platforms: [...platforms],
  };
});
