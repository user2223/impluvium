// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { advanceSessionContext } from '../../../server/composables/session-context.ts';
import { useTask } from '../../../server/composables/task.ts';
import { inBrowser } from './live-browser.mjs';

const line = (number) => ({ line: number, time: '2026-01-02T03:04:05.678Z', level: 'info', message: `line ${number}` });
const detail = (state, log = [], more = false) => ({ id: 'sample', state, log, more });
const failure = (status) => Object.assign(new Error(), { response: { status } });

/** Runs useTask() with answers in this order. */
async function observe(t, answers, run) {
  const requests = [];
  const $registryFetch = async (key, { params, query }) => {
    assert.equal(key, 'GET /api/v1/admin/task/{id}');
    assert.deepEqual(params, { id: 'sample' });
    requests.push(query?.after);
    const answer = answers.shift();
    assert.ok(answer, 'an unexpected request');
    if (answer instanceof Error) throw answer;
    return { body: await answer };
  };
  await inBrowser(t, { $registryFetch }, async (browser) => {
    const observed = useTask('sample');
    await browser.flush();
    await run({ ...observed, ...browser, requests });
    assert.deepEqual(answers, []);
  });
}

test('a task is followed until it has ended, and only new lines are fetched', async (t) => {
  await observe(t, [
    detail('waiting'),
    detail('running'),
    detail('succeeded', [line(1), line(2)], true),
    detail('succeeded', [line(3)]),
  ], async ({ task, requests, streams, flush, pass }) => {
    assert.equal(task.value.state, 'waiting');
    streams[0].open();
    await flush();
    assert.equal(task.value.state, 'running');
    streams[0].hint('another');
    await flush();
    streams[0].hint('sample');
    await flush();
    assert.deepEqual(requests, [undefined, undefined, undefined, '2']);
    assert.deepEqual(task.value.log.map(({ line }) => line), [1, 2, 3]);
    assert.equal(streams[0].readyState, 2, 'an ended task needs no stream');
    await pass(60);
  });
});

test('a task that ended before the page asked is read once', async (t) => {
  await observe(t, [detail('succeeded', [line(1)])], async ({ task, pass }) => {
    assert.equal(task.value.state, 'succeeded');
    await pass(60);
  });
});

test('failures of the server are waited out', async (t) => {
  const outage = [undefined, 503, 429, 408].map((status) => status ? failure(status) : new TypeError('Failed to fetch'));
  await observe(t, [...outage, detail('succeeded', [line(1)], true), failure(503), detail('succeeded', [line(2)])], async ({ task, refused, pass }) => {
    for (const seconds of [6, 12, 24, 30]) await pass(seconds);
    assert.deepEqual(task.value.log.map(({ line }) => line), [1]);
    await pass(30);
    assert.deepEqual(task.value.log.map(({ line }) => line), [1, 2]);
    assert.equal(refused.value, undefined);
  });
});

test('a task that the account may not see or that is gone is not asked for again', async (t) => {
  for (const status of [401, 403, 404]) {
    await observe(t, [failure(status)], async ({ refused, streams, pass }) => {
      assert.equal(refused.value.response.status, status);
      assert.equal(streams[0].readyState, 2);
      await pass(60);
    });
  }
});

test('nothing happens after the page is gone', async (t) => {
  const pending = Promise.withResolvers();
  await observe(t, [pending.promise], async ({ task, leave, pass }) => {
    leave();
    pending.resolve(detail('running', [], true));
    await pass(60);
    assert.equal(task.value, undefined);
  });
});

test('the end of the session clears the task and stops the requests', async (t) => {
  await observe(t, [detail('running')], async ({ task, pass }) => {
    assert.equal(task.value.state, 'running');
    advanceSessionContext();
    assert.equal(task.value, undefined);
    await pass(60);
  });
});
