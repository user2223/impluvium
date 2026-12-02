import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import test from 'node:test';
import { runInNewContext } from 'node:vm';
import * as sessionContext from '../../../server/composables/session-context.ts';
import { failureMessage, failureStatus, readFailure } from '../../../server/shared/api/error.ts';
import { loadRegistryWrapper } from '../../web-api/test/wrapper.mjs';
import { loadServerSource } from './server-fixture.mjs';

const id = 'sample-client';
const userId = 'sample-user';
const token = 'sample-pairing-token';
const client = { userId, peer: {}, data: { name: 'Sample client' } };
const externalUrl = 'https://example.invalid';
const systemConfig = { getExternalUrl: () => externalUrl };
const intent = { 'X-Impluvium-Pairing': 'claim' };
const spaApprovalHeaders = { Origin: 'null', 'Sec-Fetch-Site': 'same-origin' };

function pairingRequest(method, headers = {}) {
  const raw = Object.fromEntries(new Headers(headers));
  return {
    method,
    node: { req: { headers: raw } },
    headers: new Headers(Object.entries(raw).filter(([, value]) => value !== '')),
  };
}

for (const [route, answer, expectedCalls] of [
  ['index.get', client.data, ['query', ['lookup', id], ['claim', id, userId]]],
  ['code/index.get', id, ['query', ['code', 'SAMPLE']]],
  ['callback/index.post', {
    redirect: `impluvium://handshake/${id}/${token}`,
    token: `${id}/${token}`,
  }, ['body', ['lookup', id], ['issue', id]]],
  ['code/index.post', undefined, ['body', ['lookup', id], ['issue', id], ['send', id, token]]],
]) {
  test(`browser pairing ${route} requires a finished sign-in`, async () => {
    const calls = [];
    let session;
    const sessionHandler = { getSession: async () => session };
    const createError = ({ statusCode }) => Object.assign(new Error('Request rejected'), { statusCode });
    const guard = await loadServerSource('server/server/internal/clients/pairing-session.ts', {
      '~/server/internal/config/sys-conf': { systemConfig },
      '~/server/internal/session': sessionHandler,
    }, { createError });
    const { default: handler } = await loadServerSource(`server/server/api/v1/client/auth/${route}.ts`, {
      'node:crypto': { randomUUID },
      '~/server/internal/clients/pairing-session': guard,
      '~/server/internal/session': sessionHandler,
      '~/server/internal/clients/handler': {
        async fetchClient(id) { calls.push(['lookup', id]); return client; },
        async fetchClientIdByCode(code) { calls.push(['code', code]); return id; },
        async attachUserId(id, userId) { calls.push(['claim', id, userId]); },
        async generateAuthToken(id) { calls.push(['issue', id]); return token; },
        async sendAuthToken(id, token) { calls.push(['send', id, token]); },
      },
    }, {
      createError,
      defineEventHandler: (handler) => handler,
      getQuery: () => { calls.push('query'); return { id, code: 'sample' }; },
      readBody: async () => { calls.push('body'); return { id }; },
      setHeader() {},
    });
    const isApproval = route.endsWith('.post');
    const requests = isApproval
      ? [pairingRequest('POST', { Origin: externalUrl }), pairingRequest('POST', spaApprovalHeaders)]
      : [pairingRequest('GET', intent)];
    for (const incomplete of [undefined, {}, { authenticated: { userId, level: 10, requiredLevel: 20 } }]) {
      session = incomplete;
      for (const request of requests) {
        await assert.rejects(handler(request), { statusCode: 403 });
        assert.deepEqual(calls, [], 'Denied sessions cannot read or change pairing state');
      }
    }
    for (const level of [10, 20]) {
      session = { authenticated: { userId, level, requiredLevel: level } };
      for (const request of requests) {
        assert.deepEqual(await handler(request), answer);
        assert.deepEqual(calls.splice(0), expectedCalls);
      }
    }
    if (isApproval) {
      for (const headers of [
        intent,
        { Origin: '' },
        { Origin: 'https://other.example.invalid' },
        { Origin: externalUrl, 'Sec-Fetch-Site': '' },
        { Origin: 'null' },
        ...['cross-site', 'same-site', 'none', '', 'same-origin, same-origin'].map((site) => ({
          Origin: 'null', 'Sec-Fetch-Site': site,
        })),
        { Origin: 'null, null', 'Sec-Fetch-Site': 'same-origin' },
      ]) {
        await assert.rejects(handler(pairingRequest('POST', headers)), { statusCode: 403 });
        assert.deepEqual(calls, [], 'Denied origins cannot read the body or issue credentials');
      }
    }
  });
}

test('only same-origin claims can touch pairing state', async () => {
  const calls = [];
  const createError = ({ statusCode }) => Object.assign(new Error('Claim rejected'), { statusCode });
  const guard = await loadServerSource('server/server/internal/clients/pairing-session.ts', {
    '~/server/internal/config/sys-conf': { systemConfig },
    '~/server/internal/session': { getSession: async () => ({ authenticated: { userId, level: 20, requiredLevel: 20 } }) },
  }, { createError });
  const { default: claim } = await loadServerSource('server/server/api/v1/client/auth/index.get.ts', {
    '~/server/internal/clients/pairing-session': guard,
    '~/server/internal/clients/handler': {
      async fetchClient() { calls.push('looked up'); return client; },
      async attachUserId() { calls.push('claimed'); },
    },
  }, {
    createError,
    defineEventHandler: (handler) => handler,
    getQuery: () => { calls.push('read query'); return { id }; },
    setHeader() {},
  });
  for (const headers of [
    {},
    { Origin: '', ...intent },
    { Origin: externalUrl, 'Sec-Fetch-Site': '', ...intent },
    { 'Sec-Fetch-Site': '', ...intent },
    { Origin: 'null', ...intent },
    { ...spaApprovalHeaders, ...intent },
    { Origin: 'https://other.example.invalid', 'Sec-Fetch-Site': 'same-origin', ...intent },
    { Origin: externalUrl, 'Sec-Fetch-Site': 'cross-site', ...intent },
    { 'Sec-Fetch-Site': 'same-site', ...intent },
    { 'Sec-Fetch-Site': 'none', ...intent },
    { Origin: `${externalUrl}, ${externalUrl}`, ...intent },
    { 'Sec-Fetch-Site': 'same-origin, same-origin', ...intent },
    { 'X-Impluvium-Pairing': 'claim, claim' },
  ]) {
    await assert.rejects(claim(pairingRequest('GET', headers)), { statusCode: 403 });
    assert.deepEqual(calls, []);
  }
  for (const headers of [intent, { Origin: externalUrl }, { Origin: externalUrl, 'Sec-Fetch-Site': 'none' }, { 'Sec-Fetch-Site': 'same-origin' }]) {
    assert.deepEqual(await claim(pairingRequest('GET', headers)), client.data);
    assert.deepEqual(calls.splice(0), ['read query', 'looked up', 'claimed']);
  }
});

test('the approval screen lists capabilities by key presence', async () => {
  const source = await readFile(new URL('../../../server/pages/client/authorize/[id].vue', import.meta.url), 'utf8');
  const scopes = source.match(/^const scopes = [\s\S]+?(?=^useHead\()/m)?.[0];
  assert.ok(scopes);
  const visible = (capabilities) => Array.from(runInNewContext(`${scopes}\nscopes.map((scope) => scope.href)`, {
    clientData: { capabilities }, ArrowDownTrayIcon: {}, UserGroupIcon: {}, LockClosedIcon: {}, CloudIcon: {},
  }));
  const standard = ['/docs/access/content', '/docs/access/status'];
  assert.deepEqual(visible({}), standard);
  assert.deepEqual(visible({ peerAPI: null }), [...standard, '/docs/access/network']);
  assert.deepEqual(visible({ cloudSaves: null }), [...standard, '/docs/access/cloud']);
  assert.deepEqual(visible({ peerAPI: false, cloudSaves: '' }), [...standard, '/docs/access/network', '/docs/access/cloud']);
});

const finished = { id: userId, admin: false };
for (const [state, cached, account, emptyStatus, expected] of [
  ['pending', undefined, null, 200, '/auth/mfa'],
  ['finished', undefined, finished, 200, undefined],
  ['anonymous', undefined, null, 204, '/auth/signin'],
  ['pending with a cached account', finished, null, 204, '/auth/mfa'],
  ['finished with a cached null', null, finished, 200, undefined],
]) {
  test(`pairing pages route a ${state} browser session`, async () => {
    const user = { value: cached };
    const requests = [];
    const globals = {
      defineNuxtRouteMiddleware: (guard) => guard,
      useError: () => ({ value: undefined }),
      useUser: () => user,
      initializeUser() { throw new Error('Pairing must refresh the shared user before the generic guard'); },
      navigateTo: (target) => target,
    };
    const { default: pairingGuard } = await loadServerSource('server/middleware/pairing-session.global.ts', {
      '../composables/request': {
        $registryFetch: async (key, options) => {
          requests.push(key);
          assert.match(options.headers['Cache-Control'], /\bno-cache\b/);
          if (key === 'GET /api/v1/user') {
            if (emptyStatus === 204) {
              throw Object.assign(new Error('Undeclared registry response'), { response: { status: 204 } });
            }
            return { body: account };
          }
          assert.equal(key, 'GET /api/v1/auth/mfa');
          if (state === 'anonymous') {
            throw Object.assign(new Error('Sign-in required'), { response: { status: 403 } });
          }
          return { body: ['TOTP'] };
        },
      },
      '../composables/session-context': sessionContext,
      '../shared/api/error': { failureMessage, failureStatus, readFailure },
    }, globals);
    const { default: userGuard } = await loadServerSource('server/middleware/require-user.global.ts', {}, globals);
    for (const path of ['/client/authorize/sample-client', '/client/code/']) {
      sessionContext.advanceSessionContext();
      sessionContext.confirmSessionContext(cached ?? null);
      user.value = cached;
      const route = { path, fullPath: `${path}?sample=value#section` };
      const target = (await pairingGuard(route)) ?? (await userGuard(route));
      assert.deepEqual(target, expected ? { path: expected, query: { redirect: route.fullPath } } : undefined);
      assert.deepEqual(user.value, account);
      assert.deepEqual(sessionContext.sessionContext().session, account);
    }
    assert.equal(await pairingGuard({ path: '/store', fullPath: '/store' }), undefined);
    const perRoute = account ? ['GET /api/v1/user'] : ['GET /api/v1/user', 'GET /api/v1/auth/mfa', 'GET /api/v1/user'];
    assert.deepEqual(requests, [...perRoute, ...perRoute]);
    sessionContext.advanceSessionContext();
  });
}

test('pairing continues when another tab completes MFA during the session probe', async () => {
  sessionContext.advanceSessionContext();
  const user = { value: null };
  let account = null;
  const requests = [];
  const globals = {
    defineNuxtRouteMiddleware: (guard) => guard,
    useError: () => ({ value: undefined }),
    useUser: () => user,
    navigateTo: (target) => target,
  };
  const { default: pairingGuard } = await loadServerSource('server/middleware/pairing-session.global.ts', {
    '../composables/request': {
      async $registryFetch(key) {
        requests.push(key);
        if (key === 'GET /api/v1/user') return { body: account };
        assert.equal(key, 'GET /api/v1/auth/mfa');
        assert.equal(account, null);
        account = finished;
        return { body: ['TOTP'] };
      },
    },
    '../composables/session-context': sessionContext,
    '../shared/api/error': { failureMessage, failureStatus, readFailure },
  }, globals);
  const { default: userGuard } = await loadServerSource('server/middleware/require-user.global.ts', {}, globals);
  const route = { path: '/client/code', fullPath: '/client/code?sample=value' };
  try {
    assert.equal(await pairingGuard(route), undefined);
    assert.equal(await userGuard(route), undefined);
    assert.deepEqual(user.value, finished);
    assert.deepEqual(sessionContext.sessionContext().session, finished);
    assert.deepEqual(requests, ['GET /api/v1/user', 'GET /api/v1/auth/mfa', 'GET /api/v1/user']);
  } finally {
    sessionContext.advanceSessionContext();
  }
});

test('a pairing session lookup cannot replace a newer sign-in', async () => {
  sessionContext.advanceSessionContext();
  const user = { value: null };
  let complete;
  const { default: pairingGuard } = await loadServerSource('server/middleware/pairing-session.global.ts', {
    '../composables/request': { $registryFetch: () => new Promise((resolve) => { complete = resolve; }) },
    '../composables/session-context': sessionContext,
    '../shared/api/error': { failureMessage, failureStatus, readFailure },
  }, {
    defineNuxtRouteMiddleware: (guard) => guard,
    useError: () => ({ value: undefined }),
    useUser: () => user,
    abortNavigation: () => false,
  });
  const route = { path: '/client/code', fullPath: '/client/code' };
  const decision = pairingGuard(route);
  const newer = { id: 'newer-user', admin: false };
  complete({ body: finished });
  sessionContext.confirmSessionContext(newer);
  user.value = newer;
  assert.equal(await decision, false);
  assert.equal(user.value, newer);
  assert.deepEqual(sessionContext.sessionContext().session, newer);
  sessionContext.advanceSessionContext();
});

test('the browser pairing composable and Nitro handlers agree on requests, answers and denials', async () => {
  const require = createRequire(new URL('../../../server/package.json', import.meta.url));
  const h3 = require('h3');
  const router = h3.createRouter({ preemptive: true });
  const app = h3.createApp();
  const pending = {
    peer: {},
    data: { mode: 'callback', name: 'Sample client', platform: 'Linux', capabilities: { peerAPI: { enabled: true }, cloudSaves: null } },
  };
  let authenticated = { userId, level: 10, requiredLevel: 20 };
  const issued = [];
  const delivered = [];
  const guard = await loadServerSource('server/server/internal/clients/pairing-session.ts', {
    '~/server/internal/config/sys-conf': { systemConfig },
    '~/server/internal/session': { getSession: async () => ({ authenticated }) },
  }, { createError: h3.createError });
  for (const [method, path, source] of [
    ['get', '/api/v1/client/auth', 'index.get'],
    ['get', '/api/v1/client/auth/code', 'code/index.get'],
    ['post', '/api/v1/client/auth/callback', 'callback/index.post'],
    ['post', '/api/v1/client/auth/code', 'code/index.post'],
  ]) {
    const { default: handler } = await loadServerSource(`server/server/api/v1/client/auth/${source}.ts`, {
      'node:crypto': { randomUUID },
      '~/server/internal/clients/pairing-session': guard,
      '~/server/internal/clients/handler': {
        async fetchClient(clientId) { return clientId === id ? pending : undefined; },
        async fetchClientIdByCode(code) { return code === 'SAMPLE+CODE' ? id : undefined; },
        async attachUserId(clientId, owner) { assert.equal(clientId, id); pending.userId = owner; },
        async generateAuthToken(clientId) { issued.push(clientId); return token; },
        async sendAuthToken(clientId, credential) { delivered.push([clientId, credential]); },
      },
    }, {
      createError: h3.createError,
      defineEventHandler: h3.eventHandler,
      setHeader: h3.setHeader,
      setResponseStatus: h3.setResponseStatus,
      getQuery(event) {
        const query = h3.getQuery(event);
        if (source === 'index.get') {
          assert.equal(h3.getHeader(event, 'X-Impluvium-Pairing'), 'claim');
          assert.deepEqual({ ...query }, { id });
        }
        return query;
      },
      async readBody(event) {
        assert.equal(h3.getHeader(event, 'Content-Type'), 'application/json');
        const body = await h3.readBody(event);
        assert.deepEqual(body, { id });
        return body;
      },
    });
    router[method](path, handler);
  }
  app.use(router);
  const server = createServer(h3.toNodeListener(app));
  const nativeFetch = globalThis.fetch;
  try {
    await new Promise((accept, reject) => {
      server.once('error', reject);
      server.listen(0, '127.0.0.1', accept);
    });
    const origin = `http://127.0.0.1:${server.address().port}`;
    const statuses = [];
    globalThis.fetch = async (url, options) => {
      const headers = new Headers(options.headers);
      // Model a same-origin mode POST from a no-referrer document at the HTTP boundary.
      if (options.method === 'POST') {
        for (const [name, value] of Object.entries(spaApprovalHeaders)) headers.set(name, value);
        options = { ...options, mode: 'same-origin', referrerPolicy: 'no-referrer' };
      }
      const response = await nativeFetch(new URL(url, origin), { ...options, headers });
      assert.equal(response.headers.get('Cache-Control'), 'no-store');
      statuses.push(response.status);
      return response;
    };
    const registry = await loadRegistryWrapper();
    const { claimPairing, lookupPairingCode, approvePairing } = await loadServerSource('server/composables/pairing.ts', {
      './request': registry,
    });

    const denied = (status) => (error) => {
      assert.equal(failureStatus(error), status);
      assert.match(failureMessage(readFailure(error)), new RegExp(`HTTP ${status}`));
      return true;
    };
    await assert.rejects(claimPairing(id), denied(403));
    assert.equal(pending.userId, undefined);

    authenticated.level = 20;
    for (const headers of [
      { Origin: '', ...intent },
      { Origin: externalUrl, 'Sec-Fetch-Site': '', ...intent },
      { 'Sec-Fetch-Site': '', ...intent },
    ]) {
      const response = await nativeFetch(new URL(`/api/v1/client/auth?id=${id}`, origin), { headers });
      assert.equal(response.status, 403);
      assert.equal(pending.userId, undefined);
      await response.text();
    }
    await assert.rejects(lookupPairingCode('invalid'), (error) => {
      assert.equal(failureStatus(error), 400);
      assert.equal(error.response.headers.get('Content-Type'), 'application/json; charset=utf-8');
      const reading = readFailure(error);
      assert.deepEqual(reading, {
        kind: 'api',
        error: { code: 'invalid_query', message: 'Invalid code.', requestId: error.response.headers.get('X-Request-Id') },
      });
      assert.equal(failureMessage(reading), 'Invalid code.');
      return true;
    });
    assert.equal(await lookupPairingCode('sample+code'), id);
    assert.deepEqual(await claimPairing(id), pending.data);
    assert.equal(pending.userId, userId);
    for (const path of ['callback', 'code']) {
      for (const headers of [
        { Origin: 'https://other.example.invalid' },
        { Origin: 'null', 'Sec-Fetch-Site': 'cross-site' },
      ]) {
        const response = await nativeFetch(new URL(`/api/v1/client/auth/${path}`, origin), {
          method: 'POST',
          headers: { ...headers, 'Content-Type': 'application/json' },
          body: JSON.stringify({ id }),
        });
        assert.equal(response.status, 403);
        await response.text();
      }
    }
    assert.deepEqual(issued, []);
    assert.deepEqual(delivered, []);
    assert.deepEqual(await approvePairing(id, 'callback'), {
      redirect: `impluvium://handshake/${id}/${token}`,
      token: `${id}/${token}`,
    });
    pending.data.mode = 'code';
    assert.equal(await approvePairing(id, 'code'), undefined);

    authenticated = { ...authenticated, userId: 'other-user' };
    await assert.rejects(approvePairing(id, 'callback'), denied(403));
    await assert.rejects(approvePairing(id, 'code'), denied(403));
    assert.deepEqual(issued, [id, id]);
    assert.deepEqual(delivered, [[id, token]]);
    assert.deepEqual(statuses, [403, 400, 200, 200, 200, 204, 403, 403]);
  } finally {
    globalThis.fetch = nativeFetch;
    if (server.listening) {
      server.closeAllConnections();
      await new Promise((accept, reject) => server.close((error) => error ? reject(error) : accept()));
    }
  }
});
