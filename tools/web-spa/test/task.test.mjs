// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { setImmediate as flush } from 'node:timers/promises';
import { advanceSessionContext } from '../../../server/composables/session-context.ts';
import { useTask } from '../../../server/composables/task.ts';

const line = (number) => ({ line: number, time: '2026-01-02T03:04:05.678Z', level: 'info', message: `line ${number}` });
const detail = (state, log = [], more = false) => ({ id: 'sample', state, log, more });
const failure = (status) => Object.assign(new Error(), { response: { status } });

/** Runs useTask() with answers in this order. */
async function observe(t, answers, run) {
  const requests = [];
  const timers = [];
  let dispose;
  const globals = {
    ref: (value) => ({ value }),
    onScopeDispose: (callback) => { dispose = callback; },
    $registryFetch: async (key, { params, query }) => {
      assert.equal(key, 'GET /api/v1/admin/task/{id}');
      assert.deepEqual(params, { id: 'sample' });
      requests.push(query?.after);
      const answer = answers.shift();
      assert.ok(answer, 'an unexpected request');
      if (answer instanceof Error) throw answer;
      return { body: await answer };
    },
  };
  Object.assign(globalThis, globals);
  t.mock.method(globalThis, 'setTimeout', (callback, delay) => timers.push({ callback, delay }));
  t.mock.method(globalThis, 'clearTimeout', () => {});
  try {
    const observed = useTask('sample');
    await flush();
    const next = async () => {
      const { callback, delay } = timers.shift();
      callback();
      await flush();
      return delay;
    };
    await run({ ...observed, requests, timers, next, dispose });
    assert.deepEqual(answers, []);
  } finally {
    for (const name of Object.keys(globals)) delete globalThis[name];
  }
}

test('a task is followed until it has ended, and only new lines are fetched', async (t) => {
  await observe(t, [
    detail('waiting'),
    detail('running'),
    detail('succeeded', [line(1), line(2)], true),
    detail('succeeded', [line(3)]),
  ], async ({ task, requests, timers, next }) => {
    assert.equal(task.value.state, 'waiting');
    assert.equal(await next(), 3000);
    assert.equal(await next(), 3000);
    assert.deepEqual(requests, [undefined, undefined, undefined, '2']);
    assert.deepEqual(task.value.log.map(({ line }) => line), [1, 2, 3]);
    assert.equal(timers.length, 0, 'an ended task is not asked for again');
  });
});

test('failures of the server are waited out with growing pauses', async (t) => {
  const outage = [undefined, 503, 503, 429, 503].map((status) => status ? failure(status) : new TypeError('Failed to fetch'));
  await observe(t, [...outage, detail('running'), detail('failed')], async ({ task, refused, next, timers }) => {
    for (const expected of [6000, 12000, 24000, 30000, 30000]) assert.equal(await next(), expected);
    assert.equal(task.value.state, 'running');
    assert.equal(await next(), 3000);
    assert.equal(task.value.state, 'failed');
    assert.equal(refused.value, undefined);
    assert.equal(timers.length, 0);
  });
});

test('a task that the account may not see or that is gone is not asked for again', async (t) => {
  for (const status of [401, 403, 404]) {
    await observe(t, [failure(status)], async ({ refused, timers }) => {
      assert.equal(refused.value.response.status, status);
      assert.equal(timers.length, 0);
    });
  }
});

test('nothing happens after the page is gone', async (t) => {
  const pending = Promise.withResolvers();
  await observe(t, [pending.promise], async ({ task, timers, dispose }) => {
    dispose();
    pending.resolve(detail('running', [], true));
    await flush();
    assert.equal(task.value, undefined);
    assert.equal(timers.length, 0);
  });
});

test('the end of the session clears the task and stops the requests', async (t) => {
  await observe(t, [detail('running')], async ({ task }) => {
    assert.equal(task.value.state, 'running');
    advanceSessionContext();
    assert.equal(task.value, undefined);
  });
});
