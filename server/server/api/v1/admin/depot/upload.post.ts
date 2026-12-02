import { type } from "arktype";
import { readDropValidatedBody, throwingArktype } from "~/server/arktype";
import aclManager from "~/server/internal/acls";
import prisma from "~/server/internal/db/database";

const UploadManifest = type({
  gameId: "string",
  versionName: "string",

  manifest: type({
    version: "'2'",
    size: "number",
    key: "16 <= number[] <= 16",
    chunks: type({
      "[string]": {
        checksum: "string",
        iv: "16 <= number[] <= 16",
        files: type({
          filename: "string",
          start: "number",
          length: "number",
          permissions: "number",
        }).array(),
      },
    }),
  }),
  fileList: "string[]",
}).configure(throwingArktype);

export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, ["depot:upload:new"]);
  if (!allowed) throw createError({ statusCode: 403 });

  const { gameId, versionName, fileList } = await readDropValidatedBody(
    h3,
    UploadManifest,
  );

  // H3 validates the JSON as JavaScript values. Extract the manifest from the
  // cached raw body so large integer tokens survive storage.
  const rawBody = await readRawBody(h3);
  if (!rawBody) throw createError({ statusCode: 400 });
  const [{ manifest }] = await prisma.$queryRaw<{ manifest: string }[]>`
    SELECT (${rawBody}::jsonb -> 'manifest')::text AS manifest
  `;

  const version = await prisma.unimportedGameVersion.create({
    data: {
      game: {
        connect: {
          id: gameId,
        },
      },
      versionName,
      manifest,
      fileList,
    },
  });

  return { id: version.id };
});
