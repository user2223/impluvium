// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryFetch } from '../../../../server/shared/api/client';
import type { RegistrySocketMap } from '../../../../server/shared/api/generated/sockets';
import type { AdminHistoricalTask, AdminTaskStart } from '../../../../server/shared/api/shapes';
import type { useTask as observeTask, useTaskConnection as taskConnection } from '../../../../server/composables/task';
import type { parseTaskActions as taskActions } from '../../../../server/utils/task-presentation';

// The task page's auto-imports, without generated Nuxt or Nitro declarations.
declare global {
  interface Ref<T> { value: T }
  function ref<T>(value: T): Ref<T>;
  function useState<T>(key: string, init: () => T): Ref<T>;
  function getCurrentScope(): { active: boolean; run<T>(callback: () => T): T | undefined } | undefined;
  function onScopeDispose(callback: () => void): void;
  function useNuxtApp(): { runWithContext<T>(callback: () => T): T };
  function isClientRequest(): boolean;
  function useHead(head: { title: string }): void;
  function definePageMeta(meta: { layout: 'admin' }): void;
  function useI18n(): { t: (key: string) => string };
  function createError(error: { statusCode: number; message: string }): Error;
  function createModal(type: 'notification', data: { title: string; description: string },
    done: (event: 'close', close: () => void) => void): void;
  const ModalType: { Notification: 'notification' };
  const $registryFetch: RegistryFetch;
  const useTask: typeof observeTask;
  const useTaskConnection: typeof taskConnection;
  const parseTaskActions: typeof taskActions;
}

type TaskSocket = RegistrySocketMap['/api/v1/task'];
const snapshot = {
  id: 'task', name: 'Import', progress: 100, success: false,
  error: { reason: ['failed', 1] }, actions: ['stored action'], log: ['log'],
} satisfies TaskSocket['serverToClient']['json'];
const { id, name, success, error, actions } = snapshot;
const historical: AdminHistoricalTask = { id, name, success, error, actions };
function readStoredError(task: AdminHistoricalTask) {
  // @ts-expect-error Stored JSON cannot be read as a structured task error.
  return task.error.description;
}
// @ts-expect-error A subscription is a task connect frame.
const invalidFrame: TaskSocket['clientToServer']['text'] = 'disconnect/task';
// @ts-expect-error Client task frames do not carry a JSON payload.
const invalidPayload: TaskSocket['clientToServer']['json'] = { id };

const start = { taskGroup: 'cleanup:objects' } satisfies AdminTaskStart;
const started: string = (await $registryFetch('POST /api/v1/admin/task', { body: start })).body.id;
// @ts-expect-error Arbitrary strings cannot start a task group.
await $registryFetch('POST /api/v1/admin/task', { body: { taskGroup: 'cleanup:unknown' } });
// @ts-expect-error This task route has no path parameters.
await $registryFetch('GET /api/v1/admin/task', { params: { id } });
void [historical, readStoredError, started, invalidFrame, invalidPayload];
