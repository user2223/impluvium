import { randomUUID } from "node:crypto";
import clientHandler from "~/server/internal/clients/handler";
import { requirePairingSession } from "~/server/internal/clients/pairing-session";

export default defineEventHandler(async (h3) => {
  setHeader(h3, "Cache-Control", "no-store");
  await requirePairingSession(h3);

  const query = getQuery(h3);
  const code = query.code?.toString()?.toUpperCase();
  const clientId = code && (await clientHandler.fetchClientIdByCode(code));
  if (clientId) return clientId;

  const message = code ? "Invalid code." : "Code required in query params.";
  const requestId = randomUUID();
  setResponseStatus(h3, 400, message);
  setHeader(h3, "Content-Type", "application/json; charset=utf-8");
  setHeader(h3, "X-Request-Id", requestId);
  return JSON.stringify({
    code: "invalid_query",
    message,
    request_id: requestId,
  });
});
