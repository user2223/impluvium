import aclManager from "~/server/internal/acls";
import prisma from "~/server/internal/db/database";
import { MFAMec } from "~/prisma/client/enums";
import type { WebAuthNv1Credentials } from "~/server/internal/auth/webauthn";

export default defineEventHandler(async (h3) => {
  const userId = await aclManager.getUserIdACL(h3, []); // No ACLs only allows session authentication
  if (!userId) throw createError({ statusCode: 403 });

  const mfaMecs = await prisma.linkedMFAMec.findMany({
    where: {
      userId,
    },
  });
  type ListedMethod = Omit<(typeof mfaMecs)[number], "credentials"> & {
    credentials:
      | Record<string, never>
      | { name: string; id: string; created: string }[];
  };
  const mfaMecMap: Partial<Record<MFAMec, ListedMethod>> = {};
  for (const { credentials, ...method } of mfaMecs) {
    switch (method.mec) {
      case MFAMec.TOTP:
        mfaMecMap[method.mec] = { ...method, credentials: {} };
        break;
      case MFAMec.WebAuthn: {
        const passkeys = (
          credentials as unknown as WebAuthNv1Credentials
        ).passkeys.map(({ name, id, created }) => ({
          name,
          id,
          created: new Date(created).toISOString(),
        }));
        mfaMecMap[method.mec] = { ...method, credentials: passkeys };
        break;
      }
    }
  }
  return { mecs: mfaMecMap, available: Object.values(MFAMec) };
});
