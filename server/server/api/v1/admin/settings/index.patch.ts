import { type } from "arktype";
import { applicationSettings } from "~/server/internal/config/application-configuration";
import { throwingArktype } from "~/server/arktype";
import { defineEventHandler, createError, readValidatedBody } from "h3";
import aclManager from "~/server/internal/acls";
import objectHandler from "~/server/internal/objects";
import type { Settings } from "~/server/internal/utils/types";

const UpdateSettings = type({
  "store?": {
    showGamePanelTextDecoration: "boolean",
  },
  "generalSettings?": {
    serverName: "string",
    mLogoObjectId: "string | null",
  },
}).configure(throwingArktype);

export default defineEventHandler<{ body: typeof UpdateSettings.infer }>(
  async (h3): Promise<Settings> => {
    const allowed = await aclManager.allowSystemACL(h3, ["settings:update"]);
    if (!allowed) throw createError({ statusCode: 403 });

    const body = await readValidatedBody(h3, UpdateSettings);

    if (body.store) {
      await applicationSettings.set(
        "showGamePanelTextDecoration",
        body.store.showGamePanelTextDecoration,
      );
    }
    if (body.generalSettings) {
      const mLogoObjectId = body.generalSettings.mLogoObjectId || null;
      const previousMLogoObjectId =
        await applicationSettings.get("mLogoObjectId");
      await applicationSettings.set(
        "serverName",
        body.generalSettings.serverName,
      );
      if (mLogoObjectId !== previousMLogoObjectId) {
        if (previousMLogoObjectId) {
          await objectHandler.deleteAsSystem(previousMLogoObjectId);
        }
        await applicationSettings.set("mLogoObjectId", mLogoObjectId);
      }
    }
    return await applicationSettings.getSettings();
  },
);
