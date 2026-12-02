import clientHandler from "~/server/internal/clients/handler";
import {
  requirePairingOrigin,
  requirePairingSession,
} from "~/server/internal/clients/pairing-session";

export default defineEventHandler(async (h3) => {
  setHeader(h3, "Cache-Control", "no-store");
  const { userId } = await requirePairingSession(h3);
  requirePairingOrigin(h3);

  const query = getQuery(h3);
  const providedClientId = query.id?.toString();
  if (!providedClientId)
    throw createError({
      statusCode: 400,
      statusMessage: "Provide client ID in request params as 'id'",
    });

  const client = await clientHandler.fetchClient(providedClientId);
  if (!client)
    throw createError({
      statusCode: 404,
      statusMessage: "Request not found.",
    });

  if (client.userId && userId !== client.userId)
    throw createError({
      statusCode: 400,
      statusMessage: "Client already claimed.",
    });

  await clientHandler.attachUserId(providedClientId, userId);

  return client.data;
});
