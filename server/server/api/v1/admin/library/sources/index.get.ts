import aclManager from "~/server/internal/acls";
import libraryManager from "~/server/internal/library";

export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, [
    "library:sources:read",
    "setup",
  ]);
  if (!allowed) throw createError({ statusCode: 403 });

  return libraryManager.fetchLibraries();
});
