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

async function mountHandlers(t, routes, modules) {
  const app = createApp();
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

test('the inherited server gives the news in the parts that the web interface asks for', async (t) => {
  const articles = [{
    id: 'sample', title: 'Sample', description: 'Summary', content: 'Content',
    imageObjectId: null, publishedAt: new Date('2026-01-01T00:00:00.000Z'),
    authorId: null, author: null, tags: [],
  }];
  const queries = [];
  const fetch = await mountHandlers(t, [['/api/v1/news', 'news/index.get']], {
    '~/server/internal/acls': { getUserIdACL: async () => 'sample' },
    '~/server/internal/news': { fetch: async (options) => { queries.push(options); return articles; } },
  });
  const { status, body } = await fetch('GET /api/v1/news', { query: { limit: '10', skip: '20' } });
  assert.equal(status, 200);
  assert.deepEqual(body, [{ ...articles[0], publishedAt: articles[0].publishedAt.toISOString() }]);
  assert.equal(queries.length, 1);
  assert.deepEqual([queries[0].take, queries[0].skip], [10, 20]);
});
