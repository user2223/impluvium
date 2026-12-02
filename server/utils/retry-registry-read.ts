import { failureStatus } from "../shared/api/error.ts";

const retryableStatuses = new Set([408, 409, 425, 429, 500, 502, 503, 504]);

/** Give an idempotent read one immediate retry within its original signal. */
export async function retryRegistryRead<T>(
  read: () => Promise<T>,
  signal: AbortSignal,
): Promise<T> {
  signal.throwIfAborted();
  try {
    return await read();
  } catch (error) {
    const status = failureStatus(error);
    const retryable =
      status === undefined
        ? error instanceof TypeError
        : retryableStatuses.has(status);
    if (signal.aborted || !retryable) throw error;
    return read();
  }
}
