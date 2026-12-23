// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { advanceSessionContext, sessionContext } from '../../../server/composables/session-context.ts';
import { failureMessage, failureStatus, failureText, readFailure } from '../../../server/shared/api/error.ts';
import { loadRegistryWrapper } from './wrapper.mjs';

const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
const source = await readFile(new URL('../../../server/pages/admin/task/index.vue', import.meta.url), 'utf8');
const setup = source.match(/<script\b[^>]*>([\s\S]*?)<\/script>/)?.[1];
assert.ok(setup, 'The task overview must have a setup script');
const script = stripTypeScriptTypes(setup).replace(/^import\s*\{[^}]*\}\s*from "[^"]+";\s*$/gm, '');

function overview(runningTasks = []) {
  return Response.json({ runningTasks, historicalTasks: [], dailyTasks: [], weeklyTasks: [], other: [] });
}

async function pageFixture(t, initialResponses = [overview()]) {
  t.after(advanceSessionContext);
  const responses = [...initialResponses];
  const requests = [];
  t.mock.method(globalThis, 'fetch', (path, options) => {
    assert.equal(path, '/api/v1/admin/task');
    requests.push(options);
    const respond = responses.shift();
    assert.ok(respond, `Unexpected ${options.method} request`);
    return typeof respond === 'function' ? respond(options) : Promise.resolve(respond);
  });
  const { $registryFetch } = await loadRegistryWrapper();
  const notices = [];
  let inAppContext = false;
  const bindings = {
    $registryFetch, sessionContext, failureMessage, failureStatus, failureText, readFailure,
    useHead: () => {},
    definePageMeta: () => {},
    useI18n: () => ({ t: (key) => key }),
    useNuxtApp: () => ({
      runWithContext(callback) {
        inAppContext = true;
        try { return callback(); } finally { inAppContext = false; }
      },
    }),
    createError: (data) => Object.assign(new Error(data.message), data),
    createModal: (type, data) => {
      assert.equal(inAppContext, true);
      assert.equal(type, 'notification');
      notices.push(data);
    },
    ModalType: { Notification: 'notification' },
    ref: (value) => ({ value }),
  };
  const evaluate = new AsyncFunction(...Object.keys(bindings), `${script}\nreturn { startTask, refresh, tasks };`);
  const load = () => evaluate(...Object.values(bindings));
  return { load, responses, requests, notices };
}

test('the task overview retries a transient GET once and loads the recovered response', async (t) => {
  const { load, responses, requests } = await pageFixture(t, [
    new Response('Unavailable', { status: 503 }),
    overview(['running']),
  ]);
  const { tasks } = await load();
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'GET']);
  assert.deepEqual(tasks.value.runningTasks, ['running']);

  requests.length = 0;
  responses.push(...[503, 503].map((status) => new Response(null, { status })));
  await assert.rejects(load, { statusCode: 503 });
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'GET']);

  requests.length = 0;
  responses.push(new Response(null, { status: 403 }));
  await assert.rejects(load, { statusCode: 403 });
  assert.deepEqual(requests.map(({ method }) => method), ['GET']);

  requests.length = 0;
  responses.push(() => Promise.reject(new TypeError('Network disconnected')), overview());
  await load();
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'GET']);
});

test('the overview shows the latest answer after a task has ended and keeps the old one after a failure', async (t) => {
  const { load, responses } = await pageFixture(t, [overview(['first'])]);
  const { refresh, tasks } = await load();
  const slow = Promise.withResolvers();
  responses.push(() => slow.promise, overview(['latest']));
  const late = refresh();
  await refresh();
  slow.resolve(overview(['outdated']));
  await late;
  assert.deepEqual(tasks.value.runningTasks, ['latest']);
  responses.push(new Response(null, { status: 403 }));
  await refresh();
  assert.deepEqual(tasks.value.runningTasks, ['latest']);
});

test('task start reports a late failure without retrying POST', async (t) => {
  const { load, responses, requests, notices } = await pageFixture(t);
  const { startTask } = await load();
  const pending = Promise.withResolvers();
  responses.push(() => pending.promise);

  const started = startTask('cleanup:objects');
  pending.resolve(new Response('Unexpected error', { status: 503 }));
  await started;

  assert.deepEqual(notices, [{
    title: 'Failed to start task',
    description: 'The server returned an unexpected response (HTTP 503).',
  }]);
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'POST']);
  assert.deepEqual(JSON.parse(requests[1].body), { taskGroup: 'cleanup:objects' });
});

test('task start uses the shared network fallback and suppresses cancelled or stale failures', async (t) => {
  const { load, responses, requests, notices } = await pageFixture(t);
  const { startTask } = await load();
  responses.push(() => Promise.reject(new TypeError('Network disconnected')));
  await startTask('cleanup:objects');
  assert.deepEqual(notices, [{
    title: 'Failed to start task',
    description: 'The request could not be completed. Please try again.',
  }]);
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'POST']);

  responses.push(() => Promise.reject(new DOMException('Cancelled', 'AbortError')));
  await startTask('cleanup:objects');
  const pending = Promise.withResolvers();
  responses.push(() => pending.promise);
  const started = startTask('cleanup:objects');
  advanceSessionContext();
  pending.resolve(new Response(null, { status: 403 }));
  await started;
  assert.equal(notices.length, 1);
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'POST', 'POST', 'POST']);
});

test('a started task appears in the overview', async (t) => {
  const { load, responses, requests } = await pageFixture(t);
  const { startTask, tasks } = await load();
  // The second start finds the first one still open.
  for (let start = 0; start < 2; start++) {
    responses.push(Response.json({ id: 'started' }));
    await startTask('cleanup:objects');
  }
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'POST', 'POST']);
  assert.deepEqual(tasks.value.runningTasks, ['started']);
});
