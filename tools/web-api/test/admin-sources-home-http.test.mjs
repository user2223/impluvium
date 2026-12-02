// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createServer, request } from 'node:http';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

const require = createRequire(new URL('../../../server/package.json', import.meta.url));

test('the Nitro source deletion handler responds with HTTP 204 and an empty body', async () => {
  const h3 = require('h3');
  const path = '/api/v1/admin/library/sources';
  const file = new URL('../../../server/server/api/v1/admin/library/sources/index.delete.ts', import.meta.url);
  const source = await readFile(file, 'utf8');
  const code = stripTypeScriptTypes(source).replace(/^import .*;\n/gm, '').replace('export default ', 'return ');
  const removed = [];
  // Run the production handler and H3 response path with isolated store and ACL dependencies.
  const bindings = {
    defineEventHandler: h3.eventHandler,
    sendNoContent: h3.sendNoContent,
    createError: h3.createError,
    type: () => ({ configure: () => undefined }),
    throwingArktype: undefined,
    readDropValidatedBody: (event) => h3.readBody(event),
    aclManager: { allowSystemACL: () => true },
    prisma: { library: { deleteMany: ({ where }) => ({ count: where.id === 'sample' ? 1 : 0 }) } },
    libraryManager: { removeLibrary: (id) => removed.push(id) },
  };
  const handler = new Function(...Object.keys(bindings), code)(...Object.values(bindings));
  const app = h3.createApp();
  app.use(path, handler);
  const server = createServer(h3.toNodeListener(app));
  const directory = await mkdtemp(join(tmpdir(), 'source-delete-'));
  const socketPath = join(directory, 'http.sock');
  try {
    await new Promise((resolve, reject) => {
      server.once('error', reject);
      server.listen(socketPath, resolve);
    });
    const body = JSON.stringify({ id: 'sample' });
    const response = await new Promise((resolve, reject) => {
      const req = request({ socketPath, path, method: 'DELETE', headers: {
        'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(body),
      } }, async (reply) => {
        try {
          const chunks = [];
          for await (const chunk of reply) chunks.push(chunk);
          resolve({ status: reply.statusCode, body: Buffer.concat(chunks).toString() });
        } catch (error) {
          reject(error);
        }
      });
      req.on('error', reject);
      req.end(body);
    });
    assert.deepEqual(response, { status: 204, body: '' });
    assert.deepEqual(removed, ['sample']);
  } finally {
    if (server.listening) await new Promise((resolve) => server.close(resolve));
    await rm(directory, { recursive: true, force: true });
  }
});
