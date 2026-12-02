// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { networkInterfaces } from 'node:os';
import { Readable } from 'node:stream';
import test from 'node:test';
import { loadServerSource } from '../../web-spa/test/server-fixture.mjs';
import { registryRoutes } from '../../../server/shared/api/generated/routes.ts';
import { registryAnswer } from '../../../server/shared/api/request.ts';

const require = createRequire(new URL('../../../server/package.json', import.meta.url));
const h3 = require('h3');

async function nitroGet(t, path, file, modules, globals = {}) {
  const { default: handler } = await loadServerSource(`server/server/api/v1/${file}.ts`, { h3, ...modules }, {
    defineEventHandler: h3.defineEventHandler,
    createError: h3.createError,
    getQuery: h3.getQuery,
    getRouterParam: h3.getRouterParam,
    setHeader: h3.setHeader,
    setResponseHeader: h3.setResponseHeader,
    setResponseStatus: h3.setResponseStatus,
    sendRedirect: h3.sendRedirect,
    defineRouteMeta() {},
    ...globals,
  });
  const router = h3.createRouter({ preemptive: true });
  router.get(`/api/v1${path}`, handler);
  const server = createServer(h3.toNodeListener(h3.createApp().use(router.handler)));
  const loopback = Object.values(networkInterfaces()).flat().find((entry) =>
    entry?.internal && entry.family === 'IPv4')?.address;
  assert.ok(loopback);
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, loopback, resolve);
  });
  t.after(async () => {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  });
  const origin = `http://${loopback}:${server.address().port}`;
  return (url, headers) => fetch(origin + url, { headers, redirect: 'manual' });
}

test('the Nitro token handler writes anonymous JSON null and returns grants for a credential', async (t) => {
  const key = 'GET /api/v1/token';
  const grants = ['user:read'];
  const request = await nitroGet(t, '/token', 'token.get', {
    '~/server/internal/acls': {
      async fetchAllACLs(event) {
        return event.headers.get('authorization') === 'Bearer sample' ? grants : undefined;
      },
    },
  });
  for (const [headers, expected] of [
    [undefined, null],
    [{ Authorization: 'Bearer invalid' }, null],
    [{ Authorization: 'Bearer sample' }, grants],
  ]) {
    const response = await request('/api/v1/token', headers);
    assert.equal(response.status, 200);
    assert.match(response.headers.get('Content-Type'), /^application\/json\b/);
    assert.equal(await response.clone().text(), JSON.stringify(expected));
    assert.deepEqual((await registryAnswer(registryRoutes[key], response)).body, expected);
  }
});

test('the Nitro OIDC callback sends each redirect with Location and an HTML body', async (t) => {
  const key = 'GET /api/v1/auth/oidc/callback';
  let enabled = false;
  let signinResult;
  let redirect;
  const manager = {
    async authorize(code, state) {
      assert.equal(code, 'sample-code');
      assert.equal(state, 'sample-state');
      return { user: { id: 'sample-user' }, claims: { iss: 'sample-issuer' }, options: { redirect } };
    },
  };
  const request = await nitroGet(t, '/auth/oidc/callback', 'auth/oidc/callback.get', {
    '~/server/internal/auth': { getAuthProviders: () => enabled ? { OpenID: manager } : {} },
    '~/server/internal/session': {
      async signin(event, userId, options) {
        assert.equal(userId, 'sample-user');
        assert.deepEqual(options, { rememberMe: true, oidc: { iss: 'sample-issuer' } });
        h3.setCookie(event, 'sample-session', 'sample-value');
        return signinResult;
      },
    },
    '~/server/internal/userstats': { async cacheUserSessions() {} },
  });
  for (const branch of [
    { enabled: false, location: '/auth/signin' },
    { enabled: true, signinResult: 'signin', location: '/' },
    { enabled: true, signinResult: 'signin', redirect: '/store', location: '/store' },
    { enabled: true, signinResult: '2fa', redirect: '/store?page=2', location: '/auth/mfa?redirect=%2Fstore%3Fpage%3D2' },
  ]) {
    ({ enabled, signinResult, redirect } = branch);
    const response = await request('/api/v1/auth/oidc/callback?code=sample-code&state=sample-state');
    assert.equal(response.status, 302);
    assert.equal(response.headers.get('Location'), branch.location);
    assert.equal(response.headers.get('Cache-Control'), 'no-store');
    if (enabled) assert.match(response.headers.get('Set-Cookie'), /^sample-session=sample-value/);
    assert.match(response.headers.get('Content-Type'), /^text\/html\b/);
    assert.match(await response.clone().text(), /http-equiv="refresh"/i);
    assert.equal((await registryAnswer(registryRoutes[key], response)).headers.Location, branch.location);
  }
});

test('the Nitro emoji handler delivers the raw SVG with the registry media type', async (t) => {
  const key = 'GET /api/v1/emoji/{codepoint}';
  const svg = '<svg><text>Sample</text></svg>';
  const request = await nitroGet(t, '/emoji/:codepoint', 'emoji/[codepoint]/index.get', {
    '~/server/internal/acls': { hasACL: async () => true },
  }, {
    useStorage(namespace) {
      assert.equal(namespace, 'assets:twemoji');
      return {
        async getItemRaw(file) {
          assert.equal(file, '1f600.svg');
          return svg;
        },
      };
    },
  });
  const response = await request('/api/v1/emoji/1f600');
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('Content-Type'), 'image/svg+xml');
  assert.equal(response.headers.get('Cache-Control'), 'private, max-age=31536000');
  const answer = await registryAnswer(registryRoutes[key], response);
  assert.equal(answer.kind, 'stream');
  assert.deepEqual(new Uint8Array(await new Response(answer.body).arrayBuffer()), new TextEncoder().encode(svg));
});

test('the Nitro object handler streams bytes or sends an empty 304 for the matching ETag', async (t) => {
  const key = 'GET /api/v1/object/{id}';
  const etag = '"sample-etag"';
  const bytes = Buffer.from([0, 255, 128, 16]);
  let reads = 0;
  const request = await nitroGet(t, '/object/:id', 'object/[id]/index.get', {
    '~/server/internal/acls': { getUserIdACL: async () => 'sample-user' },
    '~/server/internal/objects': {
      async checkPermission(id, user) {
        assert.equal(id, 'sample');
        assert.equal(user, 'sample-user');
        return { mime: 'application/octet-stream' };
      },
      async fetchHash(id) { assert.equal(id, 'sample'); return etag; },
      async fetch(id) {
        assert.equal(id, 'sample');
        reads++;
        return Readable.from([bytes]);
      },
    },
    'sanitize-filename': require('sanitize-filename'),
  });
  for (const [headers, status] of [
    [undefined, 200],
    [{ 'If-None-Match': '"other-etag"' }, 200],
    [{ 'If-None-Match': etag }, 304],
  ]) {
    const response = await request('/api/v1/object/sample', headers);
    assert.equal(response.status, status);
    assert.equal(response.headers.get('etag'), etag);
    assert.equal(response.headers.get('Cache-Control'), 'private, max-age=31536000, s-maxage=31536000, immutable');
    const answer = await registryAnswer(registryRoutes[key], response);
    if (status === 200) {
      assert.equal(response.headers.get('Content-Type'), 'application/octet-stream');
      assert.equal(answer.kind, 'binary');
      assert.deepEqual(Buffer.from(await answer.body.arrayBuffer()), bytes);
    } else {
      assert.equal(response.body, null);
      assert.equal(answer.kind, 'empty');
      assert.equal(Object.hasOwn(answer, 'body'), false);
    }
  }
  assert.equal(reads, 2);
});
