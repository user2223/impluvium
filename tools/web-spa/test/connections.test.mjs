import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { setImmediate as flush } from 'node:timers/promises';
import { isClientRequest } from '../../../server/composables/client-request.ts';
import { loadRegistryWrapper } from '../../web-api/test/wrapper.mjs';
import { WebSocketHandler } from '../../../server/composables/ws.ts';
import { advanceSessionContext, confirmSessionContext } from '../../../server/composables/session-context.ts';
import { startNotificationConnection, useNotifications, useNotificationConnection } from '../../../server/composables/notifications.ts';
import { startTaskConnection, useTask, useTaskReady, useTaskConnection } from '../../../server/composables/task.ts';
import { startSystemConnection, useSystemData, useSystemConnection } from '../../../server/composables/admin-home.ts';
import { formatRamBytes, getRamBarColor } from '../../../server/utils/ram.ts';
import { notification as notificationRow, systemSample } from '../../web-api/test/fixtures/socket-consumer-types.mts';
import { taskSocketFixture } from './server-fixture.mjs';

function taskFrame(id, log, progress) {
  return JSON.stringify({ id, name: 'Task', success: false, progress, log, actions: [] });
}

async function connectionFixture(run, protocol = 'https:', userAgent = 'Mozilla/5.0') {
  const originals = new Map();
  const install = (name, value) => {
    if (!originals.has(name)) originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  };
  const sockets = [];
  const timers = new Map();
  const scheduledTimers = [];
  const deadlines = [];
  const states = new Map();
  let timerId = 0;
  class Socket {
    static OPEN = 1;
    readyState = 0;
    sent = [];
    constructor(url) { this.url = url; sockets.push(this); }
    send(message) { this.sent.push(message); }
    close() { this.readyState = 3; this.onclose?.({ code: 1000 }); }
    open() { this.readyState = 1; this.onopen?.(); }
    message(data) { this.onmessage?.({ data }); }
  }
  install('WebSocket', Socket);
  install('location', { protocol, host: 'example.invalid', href: `${protocol}//example.invalid/store` });
  install('navigator', { userAgent });
  install('setTimeout', (callback, delay) => { const id = ++timerId; scheduledTimers.push(delay); timers.set(id, { callback, delay }); return id; });
  install('clearTimeout', (id) => { timers.delete(id); });
  install('ref', (value) => ({ value }));
  install('useState', (key, create) => {
    if (!states.has(key)) states.set(key, { value: create() });
    return states.get(key);
  });
  install('getCurrentScope', () => undefined);
  const nativeTimeout = AbortSignal.timeout;
  AbortSignal.timeout = (milliseconds) => {
    assert.equal(milliseconds, 15000, 'Every snapshot must have a 15-second deadline');
    const deadline = new AbortController();
    deadlines.push(deadline);
    return deadline.signal;
  };
  const pendingLists = [];
  install('$registryFetch', (key, options) => {
    assert.equal(key, 'GET /api/v1/notifications');
    assert.ok(deadlines.length, 'Every snapshot attempt must have a deadline');
    assert.equal(options.signal.aborted, false);
    assert.deepEqual(Object.keys(options), ['signal']);
    return new Promise((resolve, reject) => pendingLists.push({
      resolve: (body) => resolve({ status: 200, kind: 'json', body }),
      reject,
      options,
    }));
  });
  const disposers = [];
  const retry = () => {
    assert.equal(timers.size, 1);
    const [id, timer] = [...timers][0];
    timers.delete(id);
    timer.callback();
    return timer.delay;
  };
  try {
    advanceSessionContext();
    install('isClientRequest', isClientRequest);
    // Evaluate the app's actual computed value against the consumer states.
    const app = await readFile(new URL('../../../server/app.vue', import.meta.url), 'utf8');
    const warning = app.match(/const connectionInterrupted = computed\([\s\S]*?\n\);/);
    assert.ok(warning, 'The app must compute its live update warning');
    const interrupted = new Function('computed', 'notificationStatus', 'taskStatus', 'systemStatus',
      `${warning[0]}\nreturn connectionInterrupted;`)(
      (getter) => ({ get value() { return getter(); } }),
      useNotificationConnection(), useTaskConnection(), useSystemConnection(),
    );
    await run({ sockets, timers, scheduledTimers, deadlines, pendingLists, disposers, retry, interrupted, install });
  } finally {
    for (const dispose of disposers) dispose();
    advanceSessionContext();
    AbortSignal.timeout = nativeTimeout;
    for (const [name, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  }
}

function responseError(status) {
  return Object.assign(new Error(`Snapshot failed with HTTP ${status}`), { response: { status } });
}

test('channels follow sessions, reconnect with capped backoff and stop on auth failure', async () => {
  await connectionFixture(async ({ sockets, timers, pendingLists, disposers, retry, interrupted }) => {
    let resets = 0;
    const statuses = [];
    const frames = [];
    const channel = new WebSocketHandler('/api/v1/task', (user) => user.admin,
      (status) => statuses.push(status), () => { resets++; });
    disposers.push(() => channel.dispose());
    channel.listen((frame) => frames.push(frame));
    channel.send('old-queued-message');
    assert.equal(sockets.length, 0);
    confirmSessionContext({ id: 'synthetic-user', admin: false });
    assert.equal(sockets.length, 0);
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    assert.equal(sockets.length, 1);
    const old = sockets.at(-1);
    assert.equal(old.url, 'wss://example.invalid/api/v1/task');
    old.open();
    assert.deepEqual(old.sent, []);
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    assert.equal(sockets.length, 1);
    // No successful application frame: retries grow even if a handshake opens.
    for (const expected of [1000, 2000, 4000, 8000, 16000, 30000, 30000]) {
      sockets.at(-1).close();
      assert.equal(statuses.at(-1), 'interrupted');
      assert.equal(retry(), expected);
      sockets.at(-1).open();
    }
    sockets.at(-1).message('current-frame');
    assert.deepEqual(frames, ['current-frame']);
    sockets.at(-1).message('unauthenticated');
    assert.equal(statuses.at(-1), 'unauthenticated');
    assert.equal(timers.size, 0);
    const count = sockets.length;
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    assert.equal(sockets.length, count);
    advanceSessionContext();
    old.message('old-frame');
    assert.deepEqual(frames, ['current-frame']);
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    assert.equal(sockets.length, count + 1);
    assert.ok(resets >= 3);
    channel.dispose();
    advanceSessionContext();

    // Exercise the production consumers, not only the socket wrapper.
    disposers.push(startNotificationConnection(), startTaskConnection(), startSystemConnection());
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    const notification = sockets.findLast((socket) => socket.url.endsWith('/notifications/ws'));
    const task = sockets.findLast((socket) => socket.url.endsWith('/task'));
    const system = sockets.findLast((socket) => socket.url.endsWith('/system-data/ws'));
    notification.open(); task.open(); system.open();
    const watched = useTask('synthetic-task');
    assert.deepEqual(task.sent, ['connect/synthetic-task']);
    task.message('connect');
    assert.equal(useTaskReady().value, true);
    task.message(taskFrame('synthetic-task', ['first'], 1));
    task.message(taskFrame('synthetic-task', ['second'], 2));
    assert.deepEqual(watched.value.log, ['first', 'second']);
    const live = notificationRow('live', 'Live');
    const tied = notificationRow('tied');
    const lastTied = notificationRow('last-tied');
    const older = { ...notificationRow('older'), created: '2026-01-02T03:04:02.000Z' };
    const missed = { ...notificationRow('missed'), created: '2026-01-02T03:04:04.000Z' };
    notification.message(JSON.stringify(older));
    notification.message(JSON.stringify({ ...live, title: 'Initial live' }));
    notification.message(JSON.stringify(tied));
    notification.message(JSON.stringify(lastTied));
    assert.deepEqual(useNotifications().value.map((item) => item.id), ['last-tied', 'tied', 'live', 'older']);
    notification.message(JSON.stringify(live));
    assert.deepEqual(useNotifications().value, [live, lastTied, tied, older]);
    pendingLists.at(-1).resolve([{ ...live, title: 'Snapshot' }, lastTied, tied, missed, older]);
    await flush();
    assert.deepEqual(useNotifications().value, [live, lastTied, tied, missed, older]);
    assert.equal(useNotificationConnection().value, 'connected');
    system.message(JSON.stringify({ totalRam: 100, freeRam: 20, cpuLoad: 5, cpuCores: 4 }));
    assert.equal(useSystemData().value.freeRam, 20n);
    assert.equal(useSystemConnection().value, 'connected');

    task.close();
    retry();
    const recovered = sockets.at(-1);
    recovered.open();
    assert.equal(watched.value, undefined);
    assert.deepEqual(recovered.sent, ['connect/synthetic-task']);
    recovered.message(taskFrame('synthetic-task', ['first', 'second', 'third'], 3));
    assert.deepEqual(watched.value.log, ['first', 'second', 'third']);
    recovered.message('disconnect/synthetic-task');
    assert.equal(watched.value.progress, 3);
    assert.strictEqual(useTask('synthetic-task'), watched);
    recovered.close();
    retry();
    sockets.at(-1).open();
    assert.deepEqual(sockets.at(-1).sent, [], 'Completed tasks must not be resubscribed');
    assert.deepEqual(watched.value.log, ['first', 'second', 'third']);
    notification.close();
    retry();
    const recoveredNotification = sockets.at(-1);
    recoveredNotification.open();
    // An HTTP failure must recover even while the reopened socket stays open.
    const socketCount = sockets.length;
    const rejectSnapshot = async () => {
      const error = Object.assign(responseError(503), { status: 401 });
      const first = pendingLists.at(-1);
      const count = pendingLists.length;
      first.reject(error);
      await flush();
      assert.equal(pendingLists.length, count + 1, 'A transient failure retries immediately once');
      assert.strictEqual(pendingLists.at(-1).options.signal, first.options.signal);
      assert.equal(timers.size, 0);
      pendingLists.at(-1).reject(error);
      await flush();
      assert.equal(pendingLists.length, count + 1);
    };
    for (const delay of [1000, 2000, 4000, 8000, 16000, 30000, 30000]) {
      await rejectSnapshot();
      assert.equal(useNotificationConnection().value, 'interrupted');
      assert.equal(interrupted.value, true);
      assert.equal(retry(), delay);
      assert.equal(interrupted.value, true);
      assert.equal(sockets.length, socketCount);
    }
    const recoveredLive = { ...live, title: 'Recovered live' };
    const outage = { ...missed, id: 'missed-during-outage' };
    recoveredNotification.message(JSON.stringify(recoveredLive));
    pendingLists.at(-1).resolve([live, outage]);
    await flush();
    assert.equal(useNotificationConnection().value, 'connected');
    assert.deepEqual(useNotifications().value, [recoveredLive, outage]);
    assert.equal(timers.size, 0);
    recoveredNotification.close();
    retry();
    sockets.at(-1).open();
    await rejectSnapshot();
    assert.equal(timers.size, 1);
    advanceSessionContext();
    assert.equal(timers.size, 0, 'Logout must cancel a scheduled list recovery');
    assert.equal(watched.value, undefined, 'Logout must clear completed task snapshots too');
    for (const status of [401, 403]) {
      confirmSessionContext({ id: 'synthetic-admin', admin: true });
      const denied = sockets.findLast((socket) => socket.url.endsWith('/notifications/ws'));
      denied.open();
      const deniedCount = pendingLists.length;
      pendingLists.at(-1).reject(responseError(status));
      await flush();
      assert.equal(pendingLists.length, deniedCount, 'Authentication failures must stop immediate retries');
      assert.equal(useNotificationConnection().value, 'unauthenticated');
      assert.equal(timers.size, 0, 'Authentication failures must stop list retries');
      denied.close();
      retry();
      sockets.at(-1).open();
      assert.equal(pendingLists.length, deniedCount, 'A socket reconnect cannot retry a denied list before login');
      advanceSessionContext();
    }
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    sockets.findLast((socket) => socket.url.endsWith('/notifications/ws')).open();
    const oldList = pendingLists.at(-1);
    advanceSessionContext();
    assert.equal(oldList.options.signal.aborted, true);
    assert.deepEqual(useNotifications().value, []);
    assert.equal(watched.value, undefined);
    assert.equal(useTaskReady().value, false);
    oldList.resolve([notificationRow('old-session', 'Old')]);
    notification.message(JSON.stringify(notificationRow('old-frame')));
    await flush();
    assert.deepEqual(useNotifications().value, []);
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    const newTask = sockets.findLast((socket) => socket.url.endsWith('/task'));
    newTask.open();
    assert.deepEqual(newTask.sent, []);
    const next = useTask('new-task');
    newTask.message(taskFrame('new-task', ['new'], 10));
    assert.deepEqual(next.value.log, ['new']);
  });
});

test('live notification retries share the original deadline and recover without backoff', async () => {
  await connectionFixture(async ({ sockets, timers, deadlines, pendingLists, disposers, retry, interrupted }) => {
    disposers.push(startNotificationConnection());
    confirmSessionContext({ id: 'synthetic-user', admin: false });
    sockets.at(-1).open();
    const first = pendingLists.at(-1);
    const unavailable = responseError(503);
    first.reject(unavailable);
    await flush();
    assert.equal(pendingLists.length, 2);
    assert.equal(deadlines.length, 1);
    assert.strictEqual(pendingLists.at(-1).options.signal, first.options.signal);
    assert.equal(timers.size, 0);
    assert.equal(interrupted.value, false, 'A first transient failure must not raise the warning');
    const snapshot = [notificationRow('after-retry')];
    pendingLists.at(-1).resolve(snapshot);
    await flush();
    assert.equal(useNotificationConnection().value, 'connected');
    assert.deepEqual(useNotifications().value, snapshot);

    sockets.at(-1).close();
    assert.equal(retry(), 1000);
    sockets.at(-1).open();
    const timed = pendingLists.at(-1);
    timed.reject(unavailable);
    await flush();
    assert.equal(pendingLists.length, 4);
    assert.equal(deadlines.length, 2);
    const second = pendingLists.at(-1);
    assert.strictEqual(second.options.signal, timed.options.signal);
    const timeout = new DOMException('The request timed out', 'TimeoutError');
    deadlines.at(-1).abort(timeout);
    assert.equal(second.options.signal.reason, timeout);
    second.reject(timeout);
    await flush();
    assert.equal(pendingLists.length, 4, 'The expired deadline cannot start another immediate attempt');
    assert.equal(useNotificationConnection().value, 'interrupted');
    assert.equal(timers.size, 1);
  });
});

test('a live snapshot retries HTTP 503 immediately through the registry within one deadline', async () => {
  await connectionFixture(async ({ sockets, timers, deadlines, disposers, interrupted, install, retry }) => {
    const { $registryFetch } = await loadRegistryWrapper();
    install('$registryFetch', $registryFetch);
    const calls = [];
    install('fetch', (url, options) => {
      assert.equal(url, '/api/v1/notifications');
      assert.equal(options.method, 'GET');
      return new Promise((resolve) => calls.push({ resolve, signal: options.signal }));
    });
    disposers.push(startNotificationConnection());
    const session = { id: 'sample-user', admin: false };
    confirmSessionContext(session);
    sockets.at(-1).open();
    assert.equal(calls.length, 1);
    calls[0].resolve(new Response(null, { status: 503 }));
    await flush();
    assert.equal(calls.length, 2);
    assert.equal(deadlines.length, 1);
    assert.equal(timers.size, 0);
    assert.equal(interrupted.value, false);
    const snapshot = [notificationRow('snapshot')];
    calls[1].resolve(Response.json(snapshot));
    await flush();
    assert.deepEqual(useNotifications().value, snapshot);
    assert.equal(useNotificationConnection().value, 'connected');
    assert.equal(interrupted.value, false);
    assert.equal(timers.size, 0);

    advanceSessionContext();
    confirmSessionContext(session);
    sockets.at(-1).open();
    const timeout = new DOMException('The request timed out', 'TimeoutError');
    deadlines.at(-1).abort(timeout);
    await flush();
    assert.equal(calls.length, 3, 'An expired deadline leaves no time for an immediate retry');
    assert.equal(calls[2].signal.aborted, true);
    assert.equal(interrupted.value, true);
    assert.equal(retry(), 1000);

    const first = calls.at(-1);
    first.resolve(new Response(null, { status: 503 }));
    await flush();
    const second = calls.at(-1);
    assert.notEqual(second, first);
    const callCount = calls.length;
    assert.equal(deadlines.length, 3, 'The immediate retry keeps the original deadline');
    deadlines.at(-1).abort(timeout);
    await flush();
    assert.equal(second.signal.aborted, true);
    assert.equal(calls.length, callCount, 'An expired retry must not start a third attempt');
    assert.equal(interrupted.value, true);
    assert.equal(retry(), 2000);
  });
});

test('notification recovery validates snapshots and incremental frames and stops on HTTP 401', async () => {
  await connectionFixture(async ({ sockets, timers, pendingLists, disposers, retry }) => {
    disposers.push(startNotificationConnection());
    confirmSessionContext({ id: 'sample-user', admin: false });
    const socket = sockets.at(-1);
    socket.open();
    const increment = { ...notificationRow('live'), nonce: 'sample-nonce' };
    socket.message(JSON.stringify(increment));
    const invalidTimestamps = [
      'bad-date',
      '2026-02-29T03:04:05.000Z',
      '2026-01-02T03:04:05.000+00:00',
      '2026-01-02T03:04:05Z',
    ];
    for (const frame of ['{', 'null', JSON.stringify({ ...increment, actions: [1] }),
      ...invalidTimestamps.map((created) => JSON.stringify({ ...increment, created }))]) {
      socket.message(frame);
      assert.deepEqual(useNotifications().value, [increment]);
    }

    for (const [patch, delay] of [[{ read: 'false' }, 1000], [{ created: 'bad-date' }, 2000]]) {
      pendingLists.at(-1).resolve([notificationRow('snapshot'), { ...notificationRow('invalid'), ...patch }]);
      await flush();
      assert.deepEqual(useNotifications().value, [increment]);
      assert.equal(useNotificationConnection().value, 'interrupted');
      assert.equal(retry(), delay);
    }

    pendingLists.at(-1).reject(Object.assign(new Error('Local failure'), { status: 401 }));
    await flush();
    assert.equal(useNotificationConnection().value, 'interrupted');
    assert.equal(retry(), 4000);

    pendingLists.at(-1).reject(responseError(401));
    await flush();
    assert.equal(useNotificationConnection().value, 'unauthenticated');
    assert.equal(timers.size, 0);
  });
});

test('system recovery retains the last sample until a valid frame and converts exact RAM bytes', async () => {
  await connectionFixture(async ({ sockets, timers, disposers, retry }) => {
    disposers.push(startSystemConnection());
    confirmSessionContext({ id: 'sample-admin', admin: true });
    const socket = sockets.at(-1);
    socket.open();
    socket.message(JSON.stringify(systemSample));
    const snapshot = { ...systemSample, totalRam: 9_007_199_254_740_991n, freeRam: 0n };
    assert.deepEqual(useSystemData().value, snapshot);
    assert.equal(useSystemConnection().value, 'connected');

    socket.close();
    assert.equal(retry(), 1000);
    const reopened = sockets.at(-1);
    reopened.open();
    for (const key of ['totalRam', 'freeRam']) {
      for (const invalid of [-1, 1.5, '0', 9_007_199_254_740_992]) {
        reopened.message(JSON.stringify({ ...systemSample, [key]: invalid }));
        assert.deepEqual(useSystemData().value, snapshot);
        assert.equal(useSystemConnection().value, 'interrupted');
      }
      for (const token of ['9007199254740990.5', '9007199254740993', '1.0', '1e1']) {
        const frame = JSON.stringify({ ...systemSample, [key]: 'token' }).replace('"token"', token);
        reopened.message(frame);
        assert.deepEqual(useSystemData().value, snapshot);
        assert.equal(useSystemConnection().value, 'interrupted');
      }
    }
    const wire = JSON.stringify(systemSample);
    const invalidIntegers = [
      '{"totalRam":9007199254740990.5,' + wire.slice(1),
      '{"\\u0066reeRam":1,' + wire.slice(1),
      '{"cpuCores":4,' + wire.slice(1),
      wire.replace('"cpuCores":8', '"cpuCores":3.9999999999999999'),
      wire.replace('"cpuCores":8', '"cpuCores":4.0000000000000001'),
    ];
    for (const frame of invalidIntegers) {
      reopened.message(frame);
      assert.deepEqual(useSystemData().value, snapshot, frame);
      assert.equal(useSystemConnection().value, 'interrupted', frame);
    }
    reopened.message(JSON.stringify({
      ...systemSample,
      totalRam: 0,
      note: ['"totalRam":1.5', { totalRam: 1.5, cpuCores: 1.5 }],
    })
      .replace('"totalRam"', '"\\u0074otalRam"'));
    assert.deepEqual(useSystemData().value, { ...snapshot, totalRam: 0n });
    assert.equal(useSystemConnection().value, 'connected');
    reopened.message('unauthenticated');
    assert.equal(useSystemConnection().value, 'unauthenticated');
    assert.equal(timers.size, 0);
  });
});

test('malformed system JSON is rejected before scanning its tokens', async (t) => {
  await connectionFixture(async ({ sockets, disposers }) => {
    disposers.push(startSystemConnection());
    confirmSessionContext({ id: 'sample-admin', admin: true });
    const socket = sockets.at(-1);
    socket.open();
    const malformed = '{"totalRam":7,"note":"' + '\\"'.repeat(16_384);
    const replace = t.mock.method(String.prototype, 'replace');
    const matchAll = t.mock.method(String.prototype, 'matchAll');
    try {
      socket.message(malformed);
      assert.equal(replace.mock.calls.some((call) => call.this === malformed), false);
      assert.equal(matchAll.mock.calls.some((call) => call.this === malformed), false);
    } finally {
      replace.mock.restore();
      matchAll.mock.restore();
    }
    assert.equal(useSystemConnection().value, 'connecting');
  });
});

test('admin RAM uses exact color thresholds and keeps TiB as the largest label unit', () => {
  for (const [used, color] of [
    [69999n, 'blue'], [70000n, 'blue'], [70001n, 'orange'],
    [90000n, 'orange'], [90004n, 'red'],
  ]) {
    assert.equal(getRamBarColor(used, 100000n), color);
  }
  assert.equal(getRamBarColor(0n, 0n), 'blue');
  assert.equal(formatRamBytes(0n), '0 B');
  assert.equal(formatRamBytes(1536n), '1.50 KiB');
  assert.equal(formatRamBytes(2n ** 50n - 1n), '1024.00 TiB');
  assert.equal(formatRamBytes(2n ** 50n), '1024.00 TiB');
  assert.equal(formatRamBytes(9_007_199_254_740_991n), '8192.00 TiB');
});

test('the task server authentication frame stops the task consumer until a new signin', async () => {
  const server = await taskSocketFixture();
  await connectionFixture(async ({ sockets, timers, scheduledTimers, disposers }) => {
    disposers.push(startTaskConnection());
    const session = { id: 'sample-admin', admin: true };
    confirmSessionContext(session);
    let socket = sockets.at(-1);
    socket.open();
    let peer = server.peer(new Headers(), (frame) => socket.message(frame));
    await server.route.open(peer);
    assert.equal(useTaskConnection().value, 'unauthenticated');
    assert.equal(useTaskReady().value, false);
    assert.equal(timers.size, 0);
    assert.deepEqual(scheduledTimers, []);
    confirmSessionContext(session);
    assert.equal(sockets.length, 1, 'Session confirmation cannot restart a blocked channel');

    advanceSessionContext();
    server.signIn();
    confirmSessionContext(session);
    assert.equal(sockets.length, 2, 'A new signin restarts the task channel');
    socket = sockets.at(-1);
    socket.open();
    peer = server.peer(new Headers(), (frame) => socket.message(frame));
    await server.route.open(peer);
    const task = useTask('sample-task');
    await server.route.message(peer, { text: () => socket.sent.at(-1) });
    assert.equal(task.value.error.title, 'Unknown task');
    assert.equal(useTaskConnection().value, 'connected', 'A task ACL denial is not an authentication failure');

    server.state.session = undefined;
    await server.route.message(peer, { text: () => 'connect/sample-task' });
    assert.equal(useTaskConnection().value, 'unauthenticated');
    assert.equal(useTaskReady().value, false);
    assert.equal(timers.size, 0);
    assert.deepEqual(scheduledTimers, [], 'Authentication failure must schedule zero reconnects');
    confirmSessionContext(session);
    assert.equal(sockets.length, 2);
    await server.route.close(peer);
  });
});

for (const [protocol, userAgent] of [
  ['server:', 'Mozilla/5.0'],
  ['file:', 'Mozilla/5.0'],
  ['http:', 'impluvium-desktop/0.0.0 (windows; x86_64)'],
]) {
  test(`${protocol} with ${userAgent} disables live updates until the session changes without scheduling retries`, async () => {
    await connectionFixture(async ({ sockets, timers, scheduledTimers, pendingLists, disposers, interrupted }) => {
      if (protocol === 'http:') {
        location.host = 'server.localhost';
        location.href = 'http://server.localhost/store';
      }
      disposers.push(startNotificationConnection(), startTaskConnection(), startSystemConnection());
      const session = { id: 'synthetic-admin', admin: true };
      const assertUnavailable = () => {
        assert.equal(sockets.length, 0);
        assert.equal(timers.size, 0);
        assert.deepEqual(scheduledTimers, [], 'Unavailable channels must never schedule a timer');
        assert.equal(useNotificationConnection().value, 'unavailable');
        assert.equal(useTaskConnection().value, 'unavailable');
        assert.equal(useSystemConnection().value, 'unavailable');
        assert.equal(useTaskReady().value, false);
        assert.deepEqual(useSystemData().value, { totalRam: 0n, freeRam: 0n, cpuLoad: 0, cpuCores: 0 });
        assert.equal(interrupted.value, false);
      };
      confirmSessionContext(session);
      assert.equal(useTask('unavailable-task').value, undefined);
      assertUnavailable();
      assert.equal(pendingLists.length, 1, 'Notifications still load one HTTP snapshot');
      pendingLists.at(-1).resolve([notificationRow('snapshot', 'Snapshot')]);
      await flush();
      assert.deepEqual(useNotifications().value.map((item) => item.id), ['snapshot']);
      assertUnavailable();
      confirmSessionContext(session);
      assert.equal(pendingLists.length, 1);

      for (const status of [503, 401, 403]) {
        advanceSessionContext();
        confirmSessionContext(session);
        const count = pendingLists.length;
        pendingLists.at(-1).reject(responseError(status));
        await flush();
        confirmSessionContext(session);
        assertUnavailable();
        assert.equal(pendingLists.length, count, 'A failed snapshot must not retry in this session');
      }

      advanceSessionContext();
      confirmSessionContext(session);
      const obsolete = pendingLists.at(-1);
      advanceSessionContext();
      confirmSessionContext(session);
      assert.equal(obsolete.options.signal.aborted, true);
      obsolete.resolve([notificationRow('obsolete')]);
      await flush();
      assert.deepEqual(useNotifications().value, []);
      pendingLists.at(-1).resolve([notificationRow('current')]);
      await flush();
      assert.deepEqual(useNotifications().value.map((item) => item.id), ['current']);

      location.protocol = 'http:';
      navigator.userAgent = 'Mozilla/5.0';
      confirmSessionContext(session);
      assertUnavailable();
      advanceSessionContext();
      confirmSessionContext(session);
      assert.equal(sockets.length, 3, 'A new session must re-evaluate transport availability');
      assert.ok(sockets.every((socket) => socket.url.startsWith('ws://')));
      assert.equal(interrupted.value, false);
      assert.equal(timers.size, 0);
    }, protocol, userAgent);
  });
}

for (const [protocol, scheme] of [['http:', 'ws:'], ['https:', 'wss:']]) {
  test(`${protocol} only warns after a failure and throughout recovery`, async () => {
    await connectionFixture(async ({ sockets, timers, pendingLists, disposers, retry, interrupted }) => {
      disposers.push(startNotificationConnection(), startTaskConnection(), startSystemConnection());
      assert.equal(interrupted.value, false);
      confirmSessionContext({ id: 'synthetic-admin', admin: true });
      assert.equal(sockets.length, 3);
      assert.ok(sockets.every((socket) => socket.url.startsWith(`${scheme}//example.invalid/`)));
      assert.equal(useNotificationConnection().value, 'connecting');
      assert.equal(useTaskConnection().value, 'connecting');
      assert.equal(useSystemConnection().value, 'connecting');
      assert.equal(interrupted.value, false, 'The first connection attempt must not warn');
      assert.equal(timers.size, 0);

      const [notification, task, system] = sockets;
      notification.open(); system.open();
      assert.equal(interrupted.value, false, 'Initial snapshot recovery must not warn');
      pendingLists.at(-1).resolve([]);
      await flush();
      const systemFrame = JSON.stringify({ totalRam: 100, freeRam: 20, cpuLoad: 5, cpuCores: 4 });
      system.message(systemFrame);

      task.close();
      assert.equal(interrupted.value, true, 'A failed first connection must warn');
      retry();
      assert.equal(interrupted.value, true);
      sockets.at(-1).open();
      assert.equal(interrupted.value, true, 'A handshake alone does not restore the channel');
      sockets.at(-1).message('connect');
      assert.equal(interrupted.value, false);

      sockets.at(-1).close();
      assert.equal(interrupted.value, true, 'A dropped established connection must warn');
      retry();
      assert.equal(interrupted.value, true);
      sockets.at(-1).open();
      sockets.at(-1).message('connect');
      assert.equal(interrupted.value, false);

      notification.close();
      assert.equal(interrupted.value, true);
      retry();
      sockets.at(-1).open();
      assert.equal(interrupted.value, true, 'The warning must remain until the HTTP snapshot returns');
      pendingLists.at(-1).resolve([]);
      await flush();
      assert.equal(interrupted.value, false);

      system.onerror();
      assert.equal(interrupted.value, true);
      retry();
      sockets.at(-1).open();
      assert.equal(interrupted.value, true);
      sockets.at(-1).message(systemFrame);
      assert.equal(interrupted.value, false);
      sockets.at(-1).message('unauthenticated');
      assert.equal(interrupted.value, true);
      assert.equal(timers.size, 0);
      advanceSessionContext();
      assert.equal(interrupted.value, false);
      confirmSessionContext({ id: 'synthetic-admin', admin: true });
      assert.equal(interrupted.value, false, 'A new session starts without an interruption warning');
    }, protocol);
  });
}

test('a constructor failure warns until a retry restores application state', async () => {
  await connectionFixture(async ({ sockets, timers, disposers, retry, interrupted, install }) => {
    const Socket = globalThis.WebSocket;
    install('WebSocket', class {
      constructor() { throw new Error('Connection failed'); }
    });
    disposers.push(startTaskConnection());
    confirmSessionContext({ id: 'synthetic-admin', admin: true });
    assert.equal(sockets.length, 0);
    assert.equal(timers.size, 1);
    assert.equal(interrupted.value, true);
    install('WebSocket', Socket);
    assert.equal(retry(), 1000);
    assert.equal(interrupted.value, true);
    sockets.at(-1).open();
    sockets.at(-1).message('connect');
    assert.equal(interrupted.value, false);
  });
});

test('the interruption warning uses English and German messages from i18n', async () => {
  const app = await readFile(new URL('../../../server/app.vue', import.meta.url), 'utf8');
  assert.match(app, /\$t\("errors\.liveUpdatesInterrupted"\)/);
  for (const [locale, expected] of [
    ['en_us', 'Live updates are interrupted. Displayed values may be out of date.'],
    ['de', 'Die Live-Aktualisierung ist unterbrochen. Angezeigte Werte sind möglicherweise nicht mehr aktuell.'],
  ]) {
    const messages = JSON.parse(await readFile(new URL(`../../../server/i18n/locales/${locale}.json`, import.meta.url), 'utf8'));
    assert.equal(messages.errors.liveUpdatesInterrupted, expected);
  }
});
