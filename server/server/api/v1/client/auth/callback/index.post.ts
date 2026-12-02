import clientHandler from "~/server/internal/clients/handler";
import {
  requirePairingOrigin,
  requirePairingSession,
} from "~/server/internal/clients/pairing-session";

export default defineEventHandler(async (h3) => {
  setHeader(h3, "Cache-Control", "no-store");
  const { userId } = await requirePairingSession(h3);
  requirePairingOrigin(h3);

  const body = await readBody(h3);
  const clientId = await body.id;

  const client = await clientHandler.fetchClient(clientId);
  if (!client)
    throw createError({
      statusCode: 400,
      statusMessage: "Invalid or expired client ID.",
    });

  if (client.userId !== userId)
    throw createError({
      statusCode: 403,
      statusMessage: "Not allowed to authorize this client.",
    });

  const token = await clientHandler.generateAuthToken(clientId);

  return {
    redirect: `impluvium://handshake/${clientId}/${token}`,
    token: `${clientId}/${token}`,
  };
});
