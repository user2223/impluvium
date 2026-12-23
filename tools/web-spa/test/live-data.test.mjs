// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { useLiveData } from '../../../server/composables/live-data.ts';
import { advanceSessionContext } from '../../../server/composables/session-context.ts';
import { inBrowser } from './live-browser.mjs';

/** A page that counts its loads. Its answer is not final. */
function page(options = {}) {
  const state = { loads: 0, answer: async () => false };
  state.reload = useLiveData({
    load: (signal) => { state.loads++; state.signal = signal; return state.answer(); },
    ...options,
  });
  return state;
}

test('a page loads at once, after every connection and at every hint that concerns it', async (t) => {
  await inBrowser(t, {}, async ({ streams, accountChecks, pass, flush }) => {
    const one = page({ concerns: (task) => task === 'one' });
    const all = page({ loadsItself: true });
    await flush();
    assert.deepEqual([one.loads, all.loads], [1, 0]);
    assert.equal(streams.length, 1, 'one stream for the window');
    streams[0].open();
    await flush();
    assert.deepEqual([one.loads, all.loads], [2, 1]);
    // Also a task that nobody here has heard of.
    streams[0].hint('another');
    await flush();
    assert.deepEqual([one.loads, all.loads], [2, 2]);
    streams[0].hint('one');
    await flush();
    assert.deepEqual([one.loads, all.loads], [3, 3]);

    // The server ends every stream after a while. What it would have said meanwhile is loaded.
    streams[0].fail();
    assert.equal(streams[0].readyState, 2);
    await pass(1);
    assert.equal(accountChecks.count, 1);
    streams[1].open();
    await flush();
    assert.deepEqual([one.loads, all.loads], [4, 4]);
  });
});

test('a further page neither opens another stream nor shortens the pause after a failure', async (t) => {
  await inBrowser(t, {}, async ({ streams, accountChecks, pass }) => {
    page();
    streams[0].fail();
    await pass(1);
    streams[1].fail();
    page();
    await pass(1);
    assert.equal(streams.length, 2);
    await pass(1);
    assert.equal(streams.length, 3);
    assert.equal(accountChecks.count, 2);
  });
});

test('hints during a load lead to one more', async (t) => {
  await inBrowser(t, {}, async ({ streams, flush }) => {
    const slow = page();
    await flush();
    const answer = Promise.withResolvers();
    slow.answer = () => answer.promise;
    streams[0].open();
    for (const task of ['a', 'b', 'c']) streams[0].hint(task);
    await flush();
    assert.equal(slow.loads, 2);
    answer.resolve(false);
    await flush();
    assert.equal(slow.loads, 3);
  });
});

test('without the stream a page still loads every 30 seconds, and sooner after a failure', async (t) => {
  await inBrowser(t, {}, async ({ pass, flush }) => {
    const quiet = page();
    await flush();
    quiet.answer = async () => { throw new TypeError('Failed to fetch'); };
    for (const [index, seconds] of [30, 6, 12, 24, 30, 30].entries()) {
      await pass(seconds - 1);
      assert.equal(quiet.loads, index + 1);
      await pass(1);
      assert.equal(quiet.loads, index + 2);
    }
    quiet.answer = async () => false;
    await pass(30);
    await pass(29);
    assert.equal(quiet.loads, 8);
    await pass(1);
    assert.equal(quiet.loads, 9);
  });
});

test('a refused connection is tried again with growing pauses, each time after a look at the session', async (t) => {
  await inBrowser(t, {}, async ({ streams, accountChecks, pass }) => {
    page();
    for (const [index, seconds] of [1, 2, 4, 8, 16, 30, 30].entries()) {
      streams.at(-1).fail();
      await pass(seconds - 1);
      assert.equal(streams.length, index + 1);
      await pass(1);
      assert.equal(streams.length, index + 2);
      assert.equal(accountChecks.count, index + 1);
    }
    // One that breaks off at once is not better.
    streams.at(-1).open();
    streams.at(-1).fail();
    await pass(29);
    assert.equal(streams.length, 8);
    await pass(1);
    assert.equal(streams.length, 9);
    streams.at(-1).open();
    await pass(31);
    streams.at(-1).fail();
    await pass(1);
    assert.equal(streams.length, 10);
  });
});

test('nobody connects again after the session has ended', async (t) => {
  await inBrowser(t, {}, async ({ streams, accountChecks, pass, flush }) => {
    const open = page();
    await flush();
    accountChecks.then = advanceSessionContext;
    streams[0].fail();
    await pass(1);
    assert.equal(accountChecks.count, 1);
    assert.equal(open.signal.aborted, true);
    await pass(60);
    await open.reload();
    assert.equal(streams.length, 1);
    assert.equal(open.loads, 1);
  });
});

test('a hidden window has no stream and loads again when it comes back', async (t) => {
  await inBrowser(t, {}, async ({ streams, show, pass, flush }) => {
    const open = page();
    streams[0].open();
    await flush();
    await show('hidden');
    assert.equal(streams[0].readyState, 2);
    await pass(5);
    assert.equal(streams.length, 1);
    const before = open.loads;
    await show('visible');
    assert.equal(open.loads, before + 1, 'also when no stream opens');
    assert.equal(streams.length, 2);
    streams[1].open();
    await flush();
    assert.equal(open.loads, before + 2);

    // Going away during the pause before the next connection ends the pause.
    streams[1].fail();
    await show('hidden');
    await pass(10);
    assert.equal(streams.length, 2);
  });
});

test('the stream ends with the last page that needs it', async (t) => {
  await inBrowser(t, {}, async ({ streams, pass, leave, show, flush }) => {
    const finished = page();
    const open = page();
    streams[0].open();
    await flush();
    finished.answer = async () => true;
    streams[0].hint('any');
    await flush();
    streams[0].hint('any');
    await flush();
    assert.equal(streams[0].readyState, 1);
    assert.equal(finished.loads, 3, 'a final answer stays');
    leave();
    assert.equal(streams[0].readyState, 2);
    assert.equal(open.signal.aborted, true);
    await pass(60);
    await show('visible');
    assert.equal(streams.length, 1);
    assert.equal(open.loads, 4);
  });
});
