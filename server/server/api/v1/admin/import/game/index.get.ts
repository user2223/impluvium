import aclManager from "~/server/internal/acls";
import libraryManager from "~/server/internal/library";

export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, ["import:game:read"]);
  if (!allowed) throw createError({ statusCode: 403 });

  const unimportedGames = await libraryManager.fetchUnimportedGames();
  const libraries = new Map(
    (await libraryManager.fetchLibraries()).map(
      ({ id, name, backend }) => [id, { id, name, backend }] as const,
    ),
  );
  const iterableUnimportedGames = Object.entries(unimportedGames).flatMap(
    ([libraryId, games]) => {
      // A source can be removed between the provider scan and the database read.
      const library = libraries.get(libraryId);
      return library ? games.map((game) => ({ game, library })) : [];
    },
  );
  return { unimportedGames: iterableUnimportedGames };
});
