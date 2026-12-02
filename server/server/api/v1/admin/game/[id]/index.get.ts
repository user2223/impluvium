import aclManager from "~/server/internal/acls";
import {
  clientSize,
  diskSize,
  readManifestSizes,
} from "~/server/internal/admin-catalog/version-size";
import prisma from "~/server/internal/db/database";
import { createDownloadManifestDetails } from "~/server/internal/library/manifest";
import libraryManager from "~/server/internal/library";

export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, ["game:read"]);
  if (!allowed) throw createError({ statusCode: 403 });

  const gameId = getRouterParam(h3, "id")!;

  const game = await prisma.game.findUnique({
    where: {
      id: gameId,
    },
    include: {
      versions: {
        include: {
          setups: true,
          launches: {
            include: {
              emulator: {
                include: {
                  gameVersion: {
                    select: {
                      versionId: true,
                      displayName: true,
                      versionPath: true,
                      game: {
                        select: {
                          id: true,
                          mName: true,
                          mIconObjectId: true,
                        },
                      },
                    },
                  },
                },
              },
              emulations: {
                select: {
                  launchId: true,
                },
              },
            },
          },
        },
        orderBy: {
          versionIndex: "asc",
        },
      },
      tags: true,
      ageRatings: true,
    },
  });

  if (!game || !game.libraryId)
    throw createError({ statusCode: 404, statusMessage: "Game ID not found" });

  const manifests = new Map<
    string,
    NonNullable<ReturnType<typeof readManifestSizes>>
  >();
  for (const { versionId, dropletManifest } of game.versions) {
    const manifest = readManifestSizes(dropletManifest);
    if (manifest) manifests.set(versionId, manifest);
  }
  const versions = await Promise.all(
    game.versions.map(async ({ dropletManifest: _manifest, ...version }) => {
      const { versionId } = version;
      const manifest = manifests.get(versionId);
      const size = manifest
        ? await createDownloadManifestDetails(versionId)
            .then((selection) => clientSize(versionId, selection, manifests))
            .catch(() => null)
        : null;
      return {
        ...version,
        created: version.created.toISOString(),
        diskSize: diskSize(manifest),
        clientSize: size,
      };
    }),
  );
  const unimportedVersions = await libraryManager.fetchUnimportedGameVersions(
    game.libraryId,
    game.libraryPath,
  );

  return {
    game: {
      ...game,
      created: game.created.toISOString(),
      mReleased: game.mReleased.toISOString(),
      versions,
    },
    ...(unimportedVersions === undefined ? {} : { unimportedVersions }),
  };
});
