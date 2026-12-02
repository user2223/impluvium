// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import { Writable } from 'node:stream';
import test from 'node:test';

async function loadSocketSource(file, bindings) {
  const source = await readFile(new URL(`../../../server/server/${file}`, import.meta.url), 'utf8');
  const code = stripTypeScriptTypes(source)
    .replace(/^import .*;$/gm, '')
    .replace(/^export (?!default)/gm, '')
    .replace(/^export default /m, 'return ');
  return new Function(...Object.keys(bindings), code)(...Object.values(bindings));
}

async function taskFixture() {
  const tasks = new Map();
  const timers = [];
  const persisting = Promise.withResolvers();
  const saved = Promise.withResolvers();
  const aclManager = { isAuthenticated: async () => true, hasACL: async () => true };
  const handler = await loadSocketSource('internal/tasks/index.ts', {
    aclManager,
    prisma: { task: {
      findFirst: async ({ where }) => tasks.get(where.id),
      create: async ({ data }) => {
        persisting.resolve();
        await saved.promise;
        tasks.set(data.id, data);
      },
    } },
    taskGroups: {
      'cleanup:objects': { concurrency: true },
      'import:version': { concurrency: true },
    },
    ArkErrors: class {},
    type: () => (value) => value,
    Writable,
    logger: {},
    pino: Object.assign((_options, stream) => ({
      info(msg) { stream.write(JSON.stringify({ time: 'now', msg, level: 'info' })); },
    }), { stdTimeFunctions: { isoTime: () => '' } }),
    cleanupInvites: { taskGroup: 'cleanup:invitations' },
    cleanupSessions: { taskGroup: 'cleanup:sessions' },
    checkUpdate: { taskGroup: 'check:update' },
    cleanupObjects: { taskGroup: 'cleanup:objects' },
    checkIntegrity: { taskGroup: 'import:check-integrity' },
    setTimeout: (callback) => timers.push(callback),
  });
  const route = await loadSocketSource('api/v1/task/index.get.ts', {
    taskHandler: handler, aclManager, defineWebSocketHandler: (callbacks) => callbacks,
  });
  async function peer(id) {
    const frames = [];
    const socket = { id, request: { headers: new Headers() }, send: (frame) => frames.push(frame) };
    await route.open(socket);
    assert.deepEqual(frames, ['connect']);
    frames.length = 0;
    return {
      frames,
      subscribe(taskId) { return route.message(socket, { text: () => `connect/${taskId}` }); },
      close() { route.close(socket); },
    };
  }
  function flush() {
    assert.equal(timers.length, 1);
    timers.shift()();
  }
  return { tasks, handler, persisting, saved, peer, flush, aclManager };
}

test('Nitro notification sockets serialize the notification itself and send the unauthenticated frame', async () => {
  let publish;
  let permitted = false;
  const route = await loadSocketSource('api/v1/notifications/ws.get.ts', {
    defineWebSocketHandler: (callbacks) => callbacks,
    aclManager: {
      async getUserIdACL() { return permitted ? 'sample-user' : undefined; },
      async fetchAllACLs() { return ['user:notifications:listen']; },
    },
    logger: {},
    notificationSystem: {
      listen(userId, acls, peerId, listener) {
        assert.equal(userId, 'sample-user');
        assert.deepEqual(acls, ['user:notifications:listen']);
        assert.equal(peerId, 'sample-peer');
        publish = listener;
      },
    },
  });
  const frames = [];
  const peer = { id: 'sample-peer', request: { headers: new Headers() }, send(frame) { frames.push(frame); } };
  await route.open(peer);
  assert.deepEqual(frames, ['unauthenticated']);
  assert.equal(publish, undefined);
  permitted = true;
  await route.open(peer);

  const notice = {
    id: 'sample-notice', nonce: null, userId: 'sample-user', acls: ['user:notifications:read'],
    created: new Date('2026-01-01T00:00:00.000Z'), title: 'Sample', description: 'Sample notification',
    actions: ['open:/store'], read: false,
  };
  publish(notice);
  assert.equal(frames.length, 2);
  assert.deepEqual(JSON.parse(frames[1]), { ...notice, created: notice.created.toISOString() });
});

test('Nitro delivers an archived task as a snapshot followed by the existing disconnect frame', async () => {
  const { tasks, handler, peer } = await taskFixture();
  const archived = {
    id: 'archived', name: 'Archived', success: false, progress: 20, log: ['saved'],
    error: { description: 'Stored error' }, actions: ['stored action'], acls: [],
  };
  tasks.set(archived.id, archived);
  const socket = await peer('viewer');
  await socket.subscribe(archived.id);
  const { acls, ...snapshot } = archived;
  assert.deepEqual([JSON.parse(socket.frames[0]), ...socket.frames.slice(1)], [
    snapshot, 'disconnect/archived',
  ]);
  assert.equal(handler.clientRegistry.has('viewer'), false);
  socket.close();
});

test('a running task gives each socket only the logs added since its own snapshot', async () => {
  const { handler, persisting, saved, peer, flush, aclManager } = await taskFixture();
  const complete = Promise.withResolvers();
  let run;
  const starting = handler.create({
    name: 'Cleanup', taskGroup: 'cleanup:objects', acls: [],
    run(context) { run = context; return complete.promise; },
  });
  flush();
  const id = await starting;

  const first = await peer('first');
  const second = await peer('second');
  await first.subscribe(id);
  run.logger.info('first line');
  await second.subscribe(id);
  run.logger.info('second line');
  flush();
  const lines = (frame) => JSON.parse(frame).log.map((entry) => JSON.parse(entry).msg);
  assert.deepEqual(first.frames.map(lines), [[], ['first line', 'second line']]);
  assert.deepEqual(second.frames.map(lines), [['first line'], ['second line']]);

  const last = await peer('last');
  const entered = Promise.withResolvers();
  const allowed = Promise.withResolvers();
  aclManager.hasACL = () => { entered.resolve(); return allowed.promise; };
  const late = last.subscribe(id);
  await entered.promise;
  complete.resolve();
  await Promise.resolve();
  flush();
  await persisting.promise;
  // The task still occupies the pool while its database write is pending.
  allowed.resolve(true);
  await late;

  assert.deepEqual(lines(last.frames[0]), ['first line', 'second line']);
  assert.equal(JSON.parse(last.frames[0]).success, true);
  assert.equal(last.frames[1], `disconnect/${id}`);
  assert.equal(handler.clientRegistry.has('last'), false);
  saved.resolve();
  first.close();
  second.close();
  last.close();
});

test('a completed child import sends every viewer a final update and disconnect without being archived', async () => {
  const { handler, peer, flush, saved, tasks } = await taskFixture();
  const complete = Promise.withResolvers();
  const parent = { logger: {}, progress() {}, addAction() {} };
  const child = handler.create({
    name: 'Import version', taskGroup: 'import:version', acls: [],
    run: () => complete.promise,
  }, parent);
  const [{ id }] = handler.runningTasks();
  flush();

  const viewers = await Promise.all(['first', 'second'].map(async (clientId) => {
    const socket = await peer(clientId);
    await socket.subscribe(id);
    return { clientId, socket };
  }));
  for (const { socket } of viewers) {
    assert.equal(JSON.parse(socket.frames[0]).success, false);
  }

  saved.resolve();
  complete.resolve();
  await Promise.resolve();
  flush();
  assert.equal(await child, id);

  for (const { clientId, socket } of viewers) {
    assert.equal(JSON.parse(socket.frames[1]).success, true);
    assert.deepEqual(socket.frames.slice(2), [`disconnect/${id}`]);
    assert.equal(handler.clientRegistry.has(clientId), false);
    socket.close();
  }
  assert.equal(handler.hasTaskID(id), false);
  assert.equal(tasks.has(id), false);
});
