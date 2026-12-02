// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { startTaskConnection, useTask, useTaskConnection, useTaskReady } from '../../../server/composables/task.ts';
import { advanceSessionContext, confirmSessionContext } from '../../../server/composables/session-context.ts';

function withTaskConnection(run) {
  const sockets = [];
  const timers = new Map();
  const states = new Map();
  let scope;
  function mountTask(id = 'sample-task') {
    const callbacks = [];
    scope = callbacks;
    try {
      const task = useTask(id);
      return { task, unmount: () => callbacks.forEach((callback) => callback()) };
    } finally {
      scope = undefined;
    }
  }
  class Socket {
    static OPEN = 1;
    readyState = 0;
    sent = [];
    constructor(url) { this.url = url; sockets.push(this); }
    send(frame) { this.sent.push(frame); }
    open() { this.readyState = 1; this.onopen?.(); }
    close(code = 1000) { this.readyState = 3; this.onclose?.({ code }); }
    message(data) { this.onmessage?.({ data }); }
  }
  const globals = {
    WebSocket: Socket,
    location: { protocol: 'https:', host: '192.0.2.1' },
    setTimeout: (callback) => { const handle = Symbol(); timers.set(handle, callback); return handle; },
    clearTimeout: (handle) => timers.delete(handle),
    isClientRequest: () => false,
    useState: (key, init) => {
      if (!states.has(key)) states.set(key, { value: init() });
      return states.get(key);
    },
    ref: (value) => ({ value }),
    getCurrentScope: () => scope,
    onScopeDispose: (callback) => scope.push(callback),
  };
  const previous = new Map();
  for (const [key, value] of Object.entries(globals)) {
    previous.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, { configurable: true, value });
  }
  const retry = () => {
    assert.equal(timers.size, 1);
    const [[handle, callback]] = timers;
    timers.delete(handle);
    callback();
    const socket = sockets.at(-1);
    socket.open();
    return socket;
  };
  const stop = startTaskConnection();
  try {
    confirmSessionContext({ id: 'task-admin', admin: true });
    const first = sockets.at(-1);
    const base = { id: 'sample-task', name: 'Sample', success: false, progress: 20, actions: [] };
    const frame = (socket, log, fields) => socket.message(JSON.stringify({ ...base, log, ...fields }));
    run({ first, retry, frame, mountTask });
  } finally {
    stop();
    advanceSessionContext();
    for (const [key, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
  }
}

test('the task socket replaces reconnect snapshots and reset logs, then keeps the final result', () => {
  withTaskConnection(({ first, retry, frame }) => {
    const task = useTask('sample-task');
    assert.equal(first.url, 'wss://192.0.2.1/api/v1/task');
    assert.deepEqual(first.sent, []);
    first.open();
    assert.deepEqual(first.sent, ['connect/sample-task']);
    assert.equal(useTaskReady().value, false);
    first.message('connect');
    assert.equal(useTaskConnection().value, 'connected');
    frame(first, ['first'], { error: null });
    assert.equal(task.value.error, null);
    frame(first, ['second']);
    assert.equal(Object.hasOwn(task.value, 'error'), false);
    assert.deepEqual(task.value.log, ['first', 'second']);
    frame(first, ['reset'], { reset: true });
    assert.deepEqual(task.value.log, ['reset']);
    frame(first, ['other task'], { id: 'unused' });
    frame(first, [42]);
    frame(first, ['malformed'], { actions: null });
    assert.deepEqual(task.value.log, ['reset']);

    first.close();
    assert.equal(useTaskReady().value, false);
    assert.equal(useTaskConnection().value, 'interrupted');
    const second = retry();
    assert.equal(task.value, undefined);
    assert.deepEqual(second.sent, ['connect/sample-task']);
    first.message('error/sample-task/Old/stale frame');
    assert.equal(task.value, undefined);
    second.message('connect');
    second.message('error/sample-task/Denied/See /admin/task');
    assert.deepEqual(task.value.error, { title: 'Denied', description: 'See /admin/task' });
    assert.strictEqual(useTask('sample-task'), task);
    assert.deepEqual(second.sent, ['connect/sample-task', 'connect/sample-task']);
    const historical = { error: { reason: ['stored', null] }, actions: ['stored action'] };
    frame(second, ['complete snapshot'], historical);
    assert.deepEqual(task.value.log, ['complete snapshot']);
    assert.deepEqual(task.value.error, historical.error);
    assert.deepEqual(task.value.actions, historical.actions);
    second.message('disconnect/sample-task');
    second.message('error/sample-task/Old/late frame');
    frame(second, ['late log']);
    second.close();
    assert.deepEqual(retry().sent, []);
    assert.deepEqual(task.value.log, ['complete snapshot']);
    advanceSessionContext();
    assert.equal(task.value, undefined);
  });
});

test('a task stream keeps ordered logs across a page unmount and revisit', () => {
  withTaskConnection(({ first, frame, mountTask }) => {
    first.open();
    first.message('connect');
    const page = mountTask();
    frame(first, ['first']);
    page.unmount();

    frame(first, ['while away']);
    const reopened = mountTask();
    // Nitro can still deliver an update before answering a redundant subscription.
    frame(first, ['after revisiting']);
    if (first.sent.length > 1) {
      frame(first, ['first', 'while away', 'after revisiting']);
    }
    assert.deepEqual(reopened.task.value.log, ['first', 'while away', 'after revisiting']);
    assert.deepEqual(first.sent, ['connect/sample-task']);
    assert.strictEqual(reopened.task, page.task);
    reopened.unmount();
  });
});

test('an archived task is released after the last viewer and can be fetched again on the same socket', () => {
  withTaskConnection(({ first, frame, mountTask }) => {
    first.open();
    const firstPage = mountTask();
    const secondPage = mountTask();
    frame(first, ['archived'], { success: false, error: null });
    first.message('disconnect/sample-task');
    firstPage.unmount();
    assert.deepEqual(secondPage.task.value.log, ['archived']);
    secondPage.unmount();
    assert.equal(secondPage.task.value, undefined);

    const reopened = mountTask();
    assert.equal(reopened.task.value, undefined);
    assert.deepEqual(first.sent, ['connect/sample-task', 'connect/sample-task']);
    reopened.unmount();
    frame(first, ['while away']);
    first.message('disconnect/sample-task');
    assert.equal(reopened.task.value, undefined);
  });
});

test('a replacement socket requests only streams with current viewers', () => {
  withTaskConnection(({ first, retry, frame, mountTask }) => {
    first.open();
    const observed = mountTask('observed');
    frame(first, ['live'], { id: 'observed' });
    const historical = mountTask('historical');
    frame(first, ['snapshot without a terminal frame'], { id: 'historical' });
    historical.unmount();
    const pending = mountTask('pending');
    pending.unmount();
    const finished = mountTask('finished');
    frame(first, ['final'], { id: 'finished' });
    first.message('disconnect/finished');

    first.close();
    const replacement = retry();
    assert.deepEqual(replacement.sent, ['connect/observed']);
    assert.equal(historical.task.value, undefined);
    assert.equal(observed.task.value, undefined);
    assert.deepEqual(finished.task.value.log, ['final']);
    frame(replacement, ['replacement'], { id: 'observed' });
    assert.deepEqual(observed.task.value.log, ['replacement']);
  });
});

test('revisiting a rejected task asks for a fresh snapshot', () => {
  withTaskConnection(({ first, frame, mountTask }) => {
    first.open();
    const missing = mountTask();
    first.message('error/sample-task/Unknown task/Unavailable');
    assert.equal(missing.task.value.error.title, 'Unknown task');
    frame(first, ['unsolicited']);
    assert.equal(missing.task.value.error.title, 'Unknown task');
    missing.unmount();

    const reopened = mountTask();
    assert.deepEqual(first.sent, ['connect/sample-task', 'connect/sample-task']);
    assert.equal(reopened.task.value, undefined);
    frame(first, ['now available']);
    assert.deepEqual(reopened.task.value.log, ['now available']);
  });
});

test('an authentication failure clears mounted and cached task snapshots before a revisit', () => {
  for (const deny of [
    (socket) => socket.message('unauthenticated'),
    (socket) => socket.close(1008),
    (socket) => socket.close(4401),
    (socket) => socket.close(4403),
  ]) {
    withTaskConnection(({ first, frame, mountTask }) => {
      first.open();
      first.message('connect');
      const history = mountTask('history');
      frame(first, ['private history'], { id: 'history' });
      first.message('disconnect/history');
      const running = mountTask();
      frame(first, ['private log'], { error: { description: 'Private diagnostic' } });
      running.unmount();

      deny(first);
      assert.equal(useTaskConnection().value, 'unauthenticated');
      assert.equal(useTaskReady().value, false);
      assert.equal(history.task.value, undefined);
      assert.equal(running.task.value, undefined);
      const reopened = mountTask();
      frame(first, ['late private log']);
      assert.equal(reopened.task.value, undefined);
    });
  }
});
