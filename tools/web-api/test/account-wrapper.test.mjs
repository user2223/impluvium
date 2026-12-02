// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';

const { loadRegistryWrapper } = await import('./wrapper.mjs');
const origin = 'http://192.0.2.1';

async function fixture(run, reply) {
  const { $registryFetch } = await loadRegistryWrapper();
  const nativeFetch = globalThis.fetch;
  const requests = [];
  globalThis.fetch = async (path, options) => {
    const request = new Request(new URL(path, origin), options);
    const body = await request.text();
    requests.push({
      method: request.method,
      path: new URL(request.url).pathname,
      type: request.headers.get('content-type'),
      body,
    });
    return reply(request);
  };
  try {
    await run($registryFetch, requests);
  } finally {
    globalThis.fetch = nativeFetch;
  }
}

test('the registry wrapper keeps WebAuthn assertion and registration JSON distinct', async () => {
  const credential = {
    id: 'sample-credential', rawId: 'sample-credential', type: 'public-key',
    clientExtensionResults: { credProps: { rk: false } },
  };
  const assertion = {
    ...credential,
    response: { clientDataJSON: 'client', authenticatorData: 'authenticator', signature: 'signature' },
  };
  const registration = {
    ...credential,
    response: { clientDataJSON: 'client', attestationObject: 'attestation', transports: ['internal'] },
  };
  await fixture(async (fetch, requests) => {
    const signIn = await fetch('POST /api/v1/auth/passkey/finish', { body: assertion });
    const secondFactor = await fetch('POST /api/v1/auth/mfa/webauthn/finish', { body: assertion });
    const enrolled = await fetch('POST /api/v1/user/mfa/webauthn/finish', { body: registration });
    assert.deepEqual(signIn.body, {});
    assert.deepEqual(secondFactor.body, {});
    assert.equal(enrolled.status, 204);
    assert.equal(Object.hasOwn(enrolled, 'body'), false);
    assert.deepEqual(requests, [
      { method: 'POST', path: '/api/v1/auth/passkey/finish', type: 'application/json', body: JSON.stringify(assertion) },
      { method: 'POST', path: '/api/v1/auth/mfa/webauthn/finish', type: 'application/json', body: JSON.stringify(assertion) },
      { method: 'POST', path: '/api/v1/user/mfa/webauthn/finish', type: 'application/json', body: JSON.stringify(registration) },
    ]);
  }, (request) => new URL(request.url).pathname.startsWith('/api/v1/auth/')
    ? Response.json({})
    : new Response(null, { status: 204 }));
});

test('token creation preserves expiry presence and revocation sends a UUID path without a body', async () => {
  const id = 'da9d632b-2f6e-446d-b924-4056ea38ae01';
  const token = 'sample-token';
  const userBody = { name: 'Sample', acls: ['read'] };
  const adminBody = { name: 'Sample', acls: ['user:read'], expiry: '2030-01-01T12:00:00+01:00' };
  await fixture(async (fetch, requests) => {
    assert.equal((await fetch('POST /api/v1/user/token', { body: userBody })).body.token, token);
    assert.equal((await fetch('POST /api/v1/admin/token', { body: adminBody })).body.token, token);
    assert.equal((await fetch('DELETE /api/v1/user/token/{id}', { params: { id } })).status, 204);
    assert.equal((await fetch('DELETE /api/v1/admin/token/{id}', { params: { id } })).status, 204);
    await assert.rejects(fetch('DELETE /api/v1/user/token/{id}', { params: { id: 'invalid' } }), /Invalid parameter/);
    assert.deepEqual(requests, [
      { method: 'POST', path: '/api/v1/user/token', type: 'application/json', body: JSON.stringify(userBody) },
      { method: 'POST', path: '/api/v1/admin/token', type: 'application/json', body: JSON.stringify(adminBody) },
      { method: 'DELETE', path: `/api/v1/user/token/${id}`, type: null, body: '' },
      { method: 'DELETE', path: `/api/v1/admin/token/${id}`, type: null, body: '' },
    ]);
  }, (request) => request.method === 'POST'
    ? Response.json({ id, token })
    : new Response(null, { status: 204 }));
});
