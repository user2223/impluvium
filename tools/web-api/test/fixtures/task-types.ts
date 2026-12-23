// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryFetch } from '../../../../server/shared/api/client';
import type { AdminHistoricalTask, AdminTaskDetail, AdminTaskStart } from '../../../../server/shared/api/shapes';

// The task page's auto-imports, without generated Nuxt or Nitro declarations.
declare global {
  interface Ref<T> { value: T }
  function ref<T>(value: T): Ref<T>;
  function ref<T>(): Ref<T | undefined>;
  function onScopeDispose(callback: () => void): void;
  function useNuxtApp(): { runWithContext<T>(callback: () => T): T };
  function useHead(head: { title: string }): void;
  function definePageMeta(meta: { layout: 'admin' }): void;
  function useI18n(): { t: (key: string) => string };
  function createError(error: { statusCode: number; message: string }): Error;
  function createModal(type: 'notification', data: { title: string; description: string },
    done: (event: 'close', close: () => void) => void): void;
  const ModalType: { Notification: 'notification' };
  const $registryFetch: RegistryFetch;
  function checkSession(): Promise<void>;
  const useLiveData: typeof import('../../../../server/composables/live-data').useLiveData;
}

const historical: AdminHistoricalTask = {
  id: 'task', name: 'Import', success: false, error: { reason: ['failed', 1] }, actions: ['stored action'],
};
function readStoredError(task: AdminHistoricalTask) {
  // @ts-expect-error Stored JSON cannot be read as a structured task error.
  return task.error.description;
}
const detail: AdminTaskDetail = (await $registryFetch('GET /api/v1/admin/task/{id}', { params: { id: 'task' }, query: { after: '500' } })).body;
// @ts-expect-error The error is absent unless the task failed.
const reason: string = detail.error.description;

const start = { taskGroup: 'cleanup:objects', ignoreLimit: true } satisfies AdminTaskStart;
const started: string = (await $registryFetch('POST /api/v1/admin/task', { body: start })).body.id;
// @ts-expect-error Arbitrary strings cannot start a task group.
await $registryFetch('POST /api/v1/admin/task', { body: { taskGroup: 'cleanup:unknown' } });
// @ts-expect-error The overview has no path parameters.
await $registryFetch('GET /api/v1/admin/task', { params: { id: 'task' } });
void [historical, readStoredError, reason, started];
