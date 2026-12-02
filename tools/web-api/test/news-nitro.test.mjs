// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import test from 'node:test';
import { loadServerSource } from '../../web-spa/test/server-fixture.mjs';
import { loadRegistryWrapper } from './wrapper.mjs';

const require = createRequire(new URL('../../../server/package.json', import.meta.url));
const h3 = require('h3');
const { createApp, createError, defineEventHandler, toNodeListener } = h3;

async function mountHandlers(t, routes, modules, onRequest) {
  const app = createApp({ onRequest });
  for (const [path, file] of routes) {
    const { default: handler } = await loadServerSource(
      `server/server/api/v1/${file}.ts`, { h3, ...modules }, { createError, defineEventHandler },
    );
    app.use(path, handler);
  }
  const server = createServer(toNodeListener(app));
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, resolve);
  });
  t.after(async () => {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  });
  const { address, port, family } = server.address();
  const origin = `http://${family === 'IPv6' ? `[${address}]` : address}:${port}`;
  const nativeFetch = globalThis.fetch;
  t.mock.method(globalThis, 'fetch', (url, options) => nativeFetch(new URL(url, origin), options));
  return (await loadRegistryWrapper()).$registryFetch;
}

test('Nitro news lists accept zero, one and repeated tags and preserve nullable article fields', async (t) => {
  const articles = [{
    id: 'sample', title: 'Sample', description: 'Summary', content: 'Content',
    imageObjectId: null, publishedAt: new Date('2026-01-01T00:00:00.000Z'),
    authorId: null, author: null, tags: [],
  }];
  const queries = [];
  const fetch = await mountHandlers(t, [
    ['/api/v1/news', 'news/index.get'],
    ['/api/v1/admin/news', 'admin/news/index.get'],
  ], {
    '~/server/internal/acls': { getUserIdACL: async () => 'sample', allowSystemACL: async () => true },
    '~/server/internal/news': { fetch: async (options) => { queries.push(options); return articles; } },
  });
  for (const key of ['GET /api/v1/news', 'GET /api/v1/admin/news']) {
    for (const [tags, expectedTags] of [
      [undefined, undefined],
      [[], undefined],
      [[''], undefined],
      [['one'], ['one']],
      [['', 'two'], ['', 'two']],
      [['one & ü', 'two,three'], ['one & ü', 'two,three']],
    ]) {
      const query = { limit: '5', skip: '2', order: 'asc', ...(tags && { tags }) };
      const { status, body } = await fetch(key, { query });
      assert.equal(status, 200);
      assert.deepEqual(body, [{ ...articles[0], publishedAt: articles[0].publishedAt.toISOString() }]);
      assert.deepEqual(queries.at(-1), {
        take: 5, skip: 2, orderBy: 'asc', search: undefined,
        ...(expectedTags ? { tags: expectedTags } : {}),
      });
    }
  }
});

test('Nitro notification readall and clear wait for storage and return bodyless 204 only on success', { timeout: 10000 }, async (t) => {
  const calls = [];
  let entered;
  let write;
  let response;
  function store(call) {
    calls.push(call);
    entered.resolve();
    return write.promise;
  }
  const fetch = await mountHandlers(t, [
    ['/api/v1/notifications/readall', 'notifications/readall.post'],
    ['/api/v1/notifications/clear', 'notifications/clear.post'],
  ], {
    '~/server/internal/acls': { getUserIdACL: async () => 'sample', fetchAllACLs: async () => ['notifications:mark'] },
    '~/server/internal/db/database': {
      notification: {
        updateMany: (options) => store({ update: options }),
        deleteMany: (options) => store({ delete: options }),
      },
    },
  }, (event) => {
    response = event.node.res;
  });
  const where = { userId: 'sample', acls: { hasSome: ['notifications:mark'] } };
  const update = { update: { where, data: { read: true } } };
  const remove = { delete: { where } };
  for (const key of ['POST /api/v1/notifications/readall', 'POST /api/v1/notifications/clear']) {
    for (const fails of [false, true]) {
      entered = Promise.withResolvers();
      write = Promise.withResolvers();
      // A handler that fails to await the write must fail the HTTP assertions.
      void write.promise.catch(() => {});
      const pending = fetch(key);
      const rejected = fails && assert.rejects(pending, (error) => error.response?.status === 500);
      try {
        await entered.promise;
        assert.equal(response.headersSent, false, `${key} sent a response before storage finished`);
      } finally {
        if (fails) write.reject(new Error('Storage failed'));
        else write.resolve();
      }
      if (rejected) {
        await rejected;
      } else {
        const answer = await pending;
        assert.equal(answer.status, 204);
        assert.equal(answer.kind, 'empty');
        assert.equal(Object.hasOwn(answer, 'body'), false);
      }
    }
  }
  assert.deepEqual(calls, [update, update, remove, remove]);
});
