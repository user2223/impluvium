import { failureStatus } from "../shared/api/error";

export function throwAccountLoadError(error: unknown): never {
  const statusCode = failureStatus(error);
  if (statusCode === undefined) throw error;
  // The fatal flag also opens the error page after the SPA has mounted.
  throw createError({ statusCode, cause: error, fatal: true });
}
