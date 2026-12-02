// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { advanceSessionContext, sessionContext } from '../../../server/composables/session-context.ts';
import { failureMessage, failureStatus, failureText, readFailure } from '../../../server/shared/api/error.ts';
import { parseTaskActions } from '../../../server/utils/task-presentation.ts';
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
  const scope = { active: true, run: (callback) => callback() };
  const notices = [];
  const observed = [];
  let inAppContext = false;
  const bindings = {
    $registryFetch, sessionContext, failureMessage, failureStatus, failureText, readFailure, parseTaskActions,
    useHead: () => {},
    definePageMeta: () => {},
    useI18n: () => ({ t: (key) => key }),
    useTaskConnection: () => ({ value: 'connected' }),
    getCurrentScope: () => scope,
    useNuxtApp: () => ({
      runWithContext(callback) {
        inAppContext = true;
        try { return callback(); } finally { inAppContext = false; }
      },
    }),
    createError: (data) => Object.assign(new Error(data.message), data),
    createModal: (type, data) => {
      if (!scope.active) assert.equal(inAppContext, true);
      assert.equal(type, 'notification');
      notices.push(data);
    },
    ModalType: { Notification: 'notification' },
    ref: (value) => ({ value }),
    useTask: (id) => { observed.push(id); return { value: { id } }; },
  };
  const evaluate = new AsyncFunction(...Object.keys(bindings), `${script}\nreturn { startTask, liveRunningTasks };`);
  const load = () => evaluate(...Object.values(bindings));
  return { load, scope, responses, requests, notices, observed };
}

test('the task overview retries a transient GET once and loads the recovered response', async (t) => {
  const { load, scope, responses, requests, observed } = await pageFixture(t, [
    new Response('Unavailable', { status: 503 }),
    overview(['running']),
  ]);
  const run = t.mock.method(scope, 'run');
  const { liveRunningTasks } = await load();
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'GET']);
  assert.equal(run.mock.callCount(), 1);
  assert.deepEqual(observed, ['running']);
  assert.equal(liveRunningTasks.value[0].value.id, 'running');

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

test('a late overview response does not subscribe after its page scope stops', async (t) => {
  const pending = Promise.withResolvers();
  const { load, scope, requests, observed } = await pageFixture(t, [() => pending.promise]);
  const run = t.mock.method(scope, 'run');
  const loading = load();
  assert.deepEqual(requests.map(({ method }) => method), ['GET']);

  scope.active = false;
  pending.resolve(overview(['still-running']));
  const { liveRunningTasks } = await loading;
  assert.deepEqual(observed, []);
  assert.deepEqual(liveRunningTasks.value, []);
  assert.equal(run.mock.callCount(), 0);
});

test('task start reports a late failure after navigation in the same session without retrying POST', async (t) => {
  const { load, scope, responses, requests, notices, observed } = await pageFixture(t);
  const { startTask } = await load();
  const pending = Promise.withResolvers();
  responses.push(() => pending.promise);

  const started = startTask('cleanup:objects');
  scope.active = false;
  pending.resolve(new Response('Unexpected error', { status: 503 }));
  await started;

  assert.deepEqual(notices, [{
    title: 'Failed to start task',
    description: 'The server returned an unexpected response (HTTP 503).',
  }]);
  assert.deepEqual(requests.map(({ method }) => method), ['GET', 'POST']);
  assert.deepEqual(JSON.parse(requests[1].body), { taskGroup: 'cleanup:objects' });
  assert.deepEqual(observed, []);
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

test('a successful start after the overview unmounts leaves task observation to the current page', async (t) => {
  const { load, scope, responses, observed } = await pageFixture(t);
  const { startTask, liveRunningTasks } = await load();
  const pending = Promise.withResolvers();
  responses.push(() => pending.promise);
  const started = startTask('cleanup:objects');
  scope.active = false;
  pending.resolve(Response.json({ id: 'started' }));
  await started;
  assert.deepEqual(observed, []);
  assert.deepEqual(liveRunningTasks.value, []);
});

test('the overview observes successfully started tasks in the page scope', async (t) => {
  const { load, scope, responses, observed } = await pageFixture(t);
  const { startTask, liveRunningTasks } = await load();
  const run = t.mock.method(scope, 'run');
  responses.push(Response.json({ id: 'started' }));
  await startTask('cleanup:objects');
  assert.equal(run.mock.callCount(), 1);
  assert.deepEqual(observed, ['started']);
  assert.equal(liveRunningTasks.value[0].value.id, 'started');
});
