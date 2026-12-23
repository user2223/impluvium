import { send } from "h3";
import aclManager from "~/server/internal/acls";

export default defineEventHandler(async (h3) => {
  const user = await aclManager.getUserACL(h3, ["read"]);
  if (!user) {
    // H3 treats a returned null as an empty response. Write the JSON value.
    await send(h3, "null", "application/json");
    return null;
  }
  // Accounts of the Rust server can be without a picture.
  return user as Omit<typeof user, "profilePictureObjectId"> & {
    profilePictureObjectId: string | null;
  };
});
