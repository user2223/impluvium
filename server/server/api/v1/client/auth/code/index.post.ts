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

  if (!client.peer)
    throw createError({
      statusCode: 500,
      statusMessage: "No client listening for authorization.",
    });

  const token = await clientHandler.generateAuthToken(clientId);

  await clientHandler.sendAuthToken(clientId, token);

  return;
});
