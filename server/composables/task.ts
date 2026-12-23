// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { AdminTaskDetail } from "../shared/api/shapes";
import { failureStatus } from "../shared/api/error.ts";
import { sessionContext } from "./session-context.ts";

const interval = 3000;
const longestInterval = 30000;

export const hasTaskEnded = (task: Pick<AdminTaskDetail, "state">) =>
  task.state === "succeeded" || task.state === "failed";

/**
 * Follows a task until it has ended or the page goes away. Each answer brings
 * only the lines of the log that are new.
 */
export function useTask(id: string) {
  const task = ref<AdminTaskDetail>();
  // Set when there is no such task for this account. Everything else passes.
  const refused = ref<unknown>();
  const { signal } = sessionContext();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;
  let failures = 0;

  async function read() {
    for (let more = true; more; ) {
      const lines = task.value?.log ?? [];
      const last = lines.at(-1)?.line;
      const { body } = await $registryFetch("GET /api/v1/admin/task/{id}", {
        params: { id },
        ...(last === undefined ? {} : { query: { after: String(last) } }),
        signal,
        timeout: 15000,
      });
      if (stopped) return;
      task.value = { ...body, log: [...lines, ...body.log] };
      more = body.more;
    }
  }

  async function follow() {
    try {
      await read();
      failures = 0;
    } catch (error) {
      const status = failureStatus(error) ?? 0;
      if (status >= 400 && status < 500 && status !== 408 && status !== 429) {
        refused.value = error;
        return;
      }
      failures++;
    }
    if (stopped) return;
    if (task.value && !failures && hasTaskEnded(task.value)) return;
    timer = setTimeout(
      () => void follow(),
      Math.min(interval * 2 ** failures, longestInterval),
    );
  }

  function stop() {
    stopped = true;
    clearTimeout(timer);
  }
  // The next person at this browser must not see what the last one could.
  signal.addEventListener("abort", () => {
    stop();
    task.value = undefined;
  });
  onScopeDispose(stop);
  void follow();
  return { task, refused };
}
