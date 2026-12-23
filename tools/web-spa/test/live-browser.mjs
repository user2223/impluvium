// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { setImmediate as flush } from 'node:timers/promises';
import { advanceSessionContext } from '../../../server/composables/session-context.ts';

/**
 * Runs a test in a browser whose clock only moves on request, and whose event
 * streams do what the test says.
 */
export async function inBrowser(t, extra, run) {
  const streams = [];
  const disposals = [];
  const accountChecks = { count: 0, then: () => {} };
  class Stream extends EventTarget {
    static OPEN = 1;
    readyState = 0;
    constructor(path) {
      super();
      assert.equal(path, '/api/v1/events');
      streams.push(this);
    }
    close() { this.readyState = 2; }
    open() { this.readyState = 1; this.dispatchEvent(new Event('open')); }
    hint(task) { this.dispatchEvent(new MessageEvent('task', { data: task })); }
    fail() { this.dispatchEvent(new Event('error')); }
  }
  const document = new EventTarget();
  document.visibilityState = 'visible';
  const globals = {
    document,
    EventSource: Stream,
    useNuxtApp: () => ({ runWithContext: (callback) => callback() }),
    checkSession: async () => { accountChecks.count++; accountChecks.then(); },
    onScopeDispose: (callback) => { disposals.push(callback); },
    ref: (value) => ({ value }),
    ...extra,
  };
  const originals = Object.keys(globals).map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)]);
  for (const [name, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pass = async (seconds) => {
    t.mock.timers.tick(seconds * 1000);
    await flush();
  };
  const show = async (visibilityState) => {
    document.visibilityState = visibilityState;
    document.dispatchEvent(new Event('visibilitychange'));
    await flush();
  };
  const leave = () => { for (const dispose of disposals.splice(0)) dispose(); };
  try {
    await run({ streams, accountChecks, pass, show, leave, flush });
  } finally {
    leave();
    advanceSessionContext();
    t.mock.timers.reset();
    for (const [name, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  }
}
