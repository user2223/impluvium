// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Lets something run only once at a time. A call during a run leads to one more,
 * because what the run has found may already be outdated.
 */
export function coalesce<Args extends unknown[]>(
  run: (...args: Args) => Promise<void>,
): (...args: Args) => Promise<void> {
  let running: Promise<void> | undefined;
  let again = false;
  return (...args) => {
    if (running) {
      again = true;
      return running;
    }
    running = (async () => {
      do {
        again = false;
        await run(...args);
      } while (again);
    })().finally(() => {
      running = undefined;
    });
    return running;
  };
}
