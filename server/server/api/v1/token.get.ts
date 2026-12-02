import { send } from "h3";
import aclManager from "~/server/internal/acls";

export default defineEventHandler(async (h3) => {
  const acls: string[] | undefined = await aclManager.fetchAllACLs(h3);
  if (acls === undefined) {
    // H3 treats a returned null as an empty response.
    await send(h3, "null", "application/json");
    return null;
  }
  return acls;
});
