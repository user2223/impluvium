import assert from 'node:assert/strict';
import test from 'node:test';
import { loadServerSource } from './server-fixture.mjs';

const id = 'sample-client';
const userId = 'sample-user';
const token = 'sample-pairing-token';
const client = { userId, peer: {}, data: { name: 'Sample client' } };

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
      '~/server/internal/session': sessionHandler,
    }, { createError });
    const { default: handler } = await loadServerSource(`server/server/api/v1/client/auth/${route}.ts`, {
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
    });
    const request = { headers: new Headers() };
    for (const incomplete of [undefined, {}, { authenticated: { userId, level: 10, requiredLevel: 20 } }]) {
      session = incomplete;
      await assert.rejects(handler(request), { statusCode: 403 });
      assert.deepEqual(calls, [], 'Denied sessions cannot read or change pairing state');
    }
    for (const level of [10, 20]) {
      session = { authenticated: { userId, level, requiredLevel: level } };
      assert.deepEqual(await handler(request), answer);
      assert.deepEqual(calls.splice(0), expectedCalls);
    }
  });
}
