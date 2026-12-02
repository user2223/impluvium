import { type } from "arktype";
import { randomUUID } from "crypto";
import { LibraryBackend } from "~/prisma/client/enums";
import { readDropValidatedBody, throwingArktype } from "~/server/arktype";
import aclManager from "~/server/internal/acls";
import prisma from "~/server/internal/db/database";
import libraryManager from "~/server/internal/library";
import {
  workingLibrarySource,
  type WorkingLibrarySource,
} from "~/server/internal/library/source";
import { libraryConstructors } from "~/server/plugins/05.library-init";

const CreateLibrarySource = type({
  name: "string",
  backend: "string",
  options: "object",
}).configure(throwingArktype);

export default defineEventHandler<{ body: typeof CreateLibrarySource.infer }>(
  async (h3): Promise<WorkingLibrarySource> => {
    const allowed = await aclManager.allowSystemACL(h3, [
      "library:sources:new",
      "setup",
    ]);
    if (!allowed) throw createError({ statusCode: 403 });

    const body = await readDropValidatedBody(h3, CreateLibrarySource);
    const backend = Object.values(LibraryBackend).find(
      (e) => e == body.backend,
    );
    if (!backend)
      throw createError({
        statusCode: 400,
        statusMessage: "Invalid source backend.",
      });

    const constructor = libraryConstructors[backend];

    try {
      const id = randomUUID();
      const library = constructor(body.options, id);

      // Test we can actually use it
      if ((await library.listGames()) === undefined) {
        throw "Library failed to fetch games.";
      }

      const stats = library.fsStats();
      const source = await prisma.library.create({
        data: {
          id,
          name: body.name,
          backend,
          options: body.options,
        },
      });

      libraryManager.addLibrary(library);

      return workingLibrarySource(source, true, stats);
    } catch (e) {
      throw createError({
        statusCode: 400,
        statusMessage: `Failed to create source: ${e}`,
      });
    }
  },
);
