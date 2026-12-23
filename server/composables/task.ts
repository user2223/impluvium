// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { AdminTaskDetail } from "../shared/api/shapes";
import { failureStatus } from "../shared/api/error.ts";
import { useLiveData } from "./live-data.ts";
import { sessionContext } from "./session-context.ts";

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

  async function read(signal: AbortSignal) {
    for (let more = true; more; ) {
      const lines = task.value?.log ?? [];
      const last = lines.at(-1)?.line;
      const { body } = await $registryFetch("GET /api/v1/admin/task/{id}", {
        params: { id },
        ...(last === undefined ? {} : { query: { after: String(last) } }),
        signal,
        timeout: 15000,
      });
      if (signal.aborted) return;
      task.value = { ...body, log: [...lines, ...body.log] };
      more = body.more;
    }
  }

  useLiveData({
    concerns: (changed) => changed === id,
    async load(signal) {
      try {
        await read(signal);
      } catch (error) {
        const status = failureStatus(error) ?? 0;
        const passes =
          status < 400 || status >= 500 || [408, 429].includes(status);
        if (passes || signal.aborted) throw error;
        refused.value = error;
        return true;
      }
      return task.value !== undefined && hasTaskEnded(task.value);
    },
  });
  // The next person at this browser must not see what the last one could.
  const forget = () => {
    task.value = undefined;
  };
  const { signal: session } = sessionContext();
  session.addEventListener("abort", forget);
  onScopeDispose(() => session.removeEventListener("abort", forget));
  return { task, refused };
}
