import { sessionContext } from "./session-context.ts";

type RequestOptions = { timeout?: number; signal?: AbortSignal };

/** Apply the request deadline across dispatch and response decoding. */
export function createRegistryTransport<T>(
  dispatch: (url: string, options: { signal: AbortSignal }) => Promise<T>,
) {
  return async (
    url: string,
    { timeout, signal: caller }: RequestOptions = {},
  ): Promise<T> => {
    if (
      !url.startsWith("/") ||
      url.startsWith("//") ||
      url.includes("\\") ||
      Array.from(url).some((character) => {
        const code = character.charCodeAt(0);
        return code < 0x20 || code === 0x7f;
      })
    ) {
      throw new Error("API requests must use the current origin");
    }
    if (timeout !== undefined && (!Number.isFinite(timeout) || timeout < 0)) {
      throw new RangeError(
        "Request timeout must be a non-negative finite number",
      );
    }
    const deadline = new AbortController();
    const signal = AbortSignal.any([
      sessionContext().signal,
      deadline.signal,
      ...(caller ? [caller] : []),
    ]);
    signal.throwIfAborted();

    let abort: (() => void) | undefined;
    const timer = timeout
      ? setTimeout(() => {
          deadline.abort(
            new DOMException("The request timed out", "TimeoutError"),
          );
        }, timeout)
      : undefined;

    try {
      return await new Promise<T>((resolve, reject) => {
        abort = () => reject(signal.reason);
        signal.addEventListener("abort", abort, { once: true });
        void dispatch(url, { signal }).then(resolve, reject);
      });
    } finally {
      clearTimeout(timer);
      if (abort) signal.removeEventListener("abort", abort);
    }
  };
}
