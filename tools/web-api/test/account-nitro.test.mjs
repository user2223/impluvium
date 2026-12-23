// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { compileFunction } from 'node:vm';
import { loadRegistryWrapper } from './wrapper.mjs';

const server = new URL('../../../server/', import.meta.url);
const require = createRequire(new URL('package.json', server));
const h3 = require('h3');
const arktype = await import(pathToFileURL(require.resolve('arktype')));
const origin = 'http://192.0.2.1';
const userId = 'sample-user';
const mfaMethods = { WebAuthn: 'WebAuthn', TOTP: 'TOTP' };
const tokenModes = { User: 'User', System: 'System' };

async function loadSource(file, modules, exports = '') {
  const script = stripTypeScriptTypes(await readFile(new URL(file, server), 'utf8'))
    .replace(/^import (.+?) from "([^"]+)";$/gm, (_, binding, name) => {
      assert.ok(Object.hasOwn(modules, name), `Missing test dependency ${name} for ${file}`);
      return `const ${binding} = modules[${JSON.stringify(name)}]${binding.startsWith('{') ? '' : '.default'};`;
    })
    .replace(/^export default /m, 'return ')
    .replace(/^export (?=const |async function )/gm, '');
  return compileFunction(script + exports, ['modules'], {
    filename: file,
    contextExtensions: [h3, { useTranslation: async () => (key) => key }],
  })(modules);
}

const validators = await loadSource('server/arktype.ts', {
  arktype,
  'arktype/config': await import(pathToFileURL(require.resolve('arktype/config'))),
}, '\nreturn { readDropValidatedBody, throwingArktype };');

// Nitro mounts its handlers in a preemptive H3 router, which owns the status
// and serialization of returned values, including implicit empty responses.
async function fixture(routes, { acl = {}, prisma, modules } = {}) {
  const dependencies = {
    h3,
    arktype,
    '~/server/arktype': validators,
    '~/server/internal/acls': { default: acl, aclManager: acl },
    '~/server/internal/db/database': { default: prisma },
    '~/prisma/client/enums': { MFAMec: mfaMethods, APITokenMode: tokenModes },
    '~/prisma/client/client': { MFAMec: mfaMethods },
    ...modules,
  };
  const router = h3.createRouter({ preemptive: true });
  for (const [method, path, file] of routes) {
    router[method](`/api/v1${path}`, await loadSource(`server/api/v1/${file}.ts`, dependencies));
  }
  return h3.toWebHandler(h3.createApp().use(router.handler));
}

async function withRegistry(run, handle) {
  const nativeFetch = globalThis.fetch;
  const { $registryFetch } = await loadRegistryWrapper();
  globalThis.fetch = (path, options) => handle(new Request(new URL(path, origin), options));
  try {
    await run($registryFetch);
  } finally {
    globalThis.fetch = nativeFetch;
  }
}

test('Nitro sends an anonymous user as a 200 JSON null and a signed-in user as an account', async () => {
  const account = {
    id: userId, username: 'sample', displayName: 'Sample', email: 'sample@[192.0.2.1]',
    profilePictureObjectId: 'portrait', admin: false, enabled: true,
  };
  let currentUser;
  const handle = await fixture([['get', '/user', 'user/index.get']], {
    acl: { getUserACL: async () => currentUser },
  });
  const anonymous = await handle(new Request(`${origin}/api/v1/user`));
  assert.equal(anonymous.status, 200);
  assert.match(anonymous.headers.get('content-type'), /^application\/json\b/);
  assert.equal(await anonymous.text(), 'null');
  await withRegistry(async (fetch) => {
    assert.equal((await fetch('GET /api/v1/user')).body, null);
    currentUser = account;
    assert.deepEqual((await fetch('GET /api/v1/user')).body, account);
  }, handle);
});

test('Nitro lists passkey timestamps and keeps unset MFA methods absent', async () => {
  const created = 1735689600123;
  const passkey = { id: 'sample-credential', name: 'Sample', created, counter: 4, publicKey: 'key-bytes' };
  const webauthn = { userId, enabled: true, mec: 'WebAuthn', version: 1, credentials: { passkeys: [passkey] } };
  const totp = { userId, enabled: false, mec: 'TOTP', version: 1, credentials: { secret: 'sample-secret' } };
  let rows = [webauthn];
  const handle = await fixture([['get', '/user/mfa', 'user/mfa/index.get']], {
    acl: { getUserIdACL: async () => userId },
    prisma: { linkedMFAMec: { findMany: async () => structuredClone(rows) } },
  });
  await withRegistry(async (fetch) => {
    const { body } = await fetch('GET /api/v1/user/mfa');
    const summary = { id: passkey.id, name: passkey.name, created: '2025-01-01T00:00:00.123Z' };
    assert.deepEqual(body, {
      mecs: { WebAuthn: { ...webauthn, credentials: [summary] } },
      available: ['WebAuthn', 'TOTP'],
    });
    assert.equal(Date.parse(summary.created), created);
    rows = [totp];
    assert.deepEqual((await fetch('GET /api/v1/user/mfa')).body.mecs, { TOTP: { ...totp, credentials: {} } });
  }, handle);
});

test('Nitro distinguishes omitted settings, explicit logo null and a logo value', async () => {
  const values = { serverName: 'Sample', mLogoObjectId: 'old-logo', showGamePanelTextDecoration: false };
  const removedLogos = [];
  const logoWrites = [];
  const applicationSettings = {
    get: async (key) => values[key],
    set: async (key, value) => {
      // Commit after the caller yields, as a real settings write does.
      await new Promise((resolve) => setImmediate(resolve));
      if (key === 'mLogoObjectId') logoWrites.push(value);
      values[key] = value;
    },
    getSettings: async () => ({
      generalSettings: { serverName: values.serverName, mLogoObjectId: values.mLogoObjectId },
      store: { showGamePanelTextDecoration: values.showGamePanelTextDecoration },
    }),
  };
  const handle = await fixture([
    ['get', '/settings', 'settings/index.get'],
    ['patch', '/admin/settings', 'admin/settings/index.patch'],
  ], {
    acl: { getUserACL: async () => ({ id: userId }), allowSystemACL: async () => true },
    modules: {
      '~/server/internal/config/application-configuration': { applicationSettings },
      '~/server/internal/objects': { default: { deleteAsSystem: async (id) => removedLogos.push(id) } },
    },
  });
  await withRegistry(async (fetch) => {
    const initial = (await fetch('GET /api/v1/settings')).body;
    assert.deepEqual((await fetch('PATCH /api/v1/admin/settings', { body: {} })).body, initial);
    const store = { showGamePanelTextDecoration: true };
    assert.deepEqual((await fetch('PATCH /api/v1/admin/settings', { body: { store } })).body, { ...initial, store });
    for (const [input, expected] of [[null, null], ['new-logo', 'new-logo'], ['', null], ['', null], ['final-logo', 'final-logo']]) {
      const body = { generalSettings: { serverName: 'Sample', mLogoObjectId: input } };
      const settings = { generalSettings: { ...body.generalSettings, mLogoObjectId: expected }, store };
      assert.deepEqual((await fetch('PATCH /api/v1/admin/settings', { body })).body, settings);
      assert.deepEqual((await fetch('GET /api/v1/settings')).body, settings);
    }
    assert.deepEqual(removedLogos, ['old-logo', 'new-logo']);
    assert.deepEqual(logoWrites, [null, 'new-logo', null, 'final-logo']);
    for (const body of [{ store: null }, { generalSettings: null }, { generalSettings: { serverName: 'Sample' } }]) {
      await assert.rejects(fetch('PATCH /api/v1/admin/settings', { body }), (error) => error.response.status === 400);
    }
    assert.equal((await fetch('GET /api/v1/settings')).body.generalSettings.mLogoObjectId, 'final-logo');
  }, handle);
});

test('Nitro sends selected group members as JSON and a concurrent deletion as 204', async () => {
  const id = 'sample-group';
  const createdAt = new Date('2025-01-01T00:00:00Z');
  const group = { id, name: 'Sample', description: '', createdAt, updatedAt: createdAt };
  const selectedUser = { id: userId, username: 'sample', displayName: 'Sample' };
  let updated = { ...group, users: [selectedUser] };
  let beforeUpdate = group;
  const handle = await fixture([['patch', '/admin/groups/:id/members', 'admin/groups/[id]/members.patch']], {
    acl: { allowSystemACL: async () => true },
    prisma: {
      userGroup: {
        findUnique: async ({ where, include }) => {
          assert.equal(where.id, id);
          return include ? updated : beforeUpdate;
        },
        update: async ({ where, data }) => {
          assert.deepEqual(where, { id });
          assert.deepEqual(data, { users: { set: [{ id: userId }] } });
        },
      },
    },
  });
  const options = { params: { id }, body: { userIds: [userId] } };
  await withRegistry(async (fetch) => {
    const answer = await fetch('PATCH /api/v1/admin/groups/{id}/members', options);
    assert.equal(answer.status, 200);
    assert.deepEqual(answer.body, { ...updated, createdAt: createdAt.toISOString(), updatedAt: createdAt.toISOString() });
    updated = null;
    const empty = await fetch('PATCH /api/v1/admin/groups/{id}/members', options);
    assert.equal(empty.status, 204);
    assert.equal(empty.kind, 'empty');
    assert.equal(Object.hasOwn(empty, 'body'), false);
    beforeUpdate = null;
    await assert.rejects(fetch('PATCH /api/v1/admin/groups/{id}/members', options), (error) => error.response.status === 404);
  }, handle);
});

test('Nitro sends setup, client and token revocation, and MFA writes as empty 204s', async () => {
  const id = 'da9d632b-2f6e-446d-b924-4056ea38ae01';
  const credential = { id: 'credential', rawId: 'credential', type: 'public-key', clientExtensionResults: {} };
  const registration = { ...credential, response: { clientDataJSON: 'client', attestationObject: 'attestation' } };
  const webauthn = { userId, mec: 'WebAuthn', credentials: { passkeys: [{ id: credential.id }] } };
  const code = '123456';
  const handle = await fixture([
    ['post', '/setup', 'setup.post'],
    ['delete', '/user/client/:id', 'user/client/[id]/index.delete'],
    ['delete', '/user/token/:id', 'user/token/[id]/index.delete'],
    ['delete', '/admin/token/:id', 'admin/token/[id]/index.delete'],
    ['post', '/user/mfa/totp/finish', 'user/mfa/totp/finish.post'],
    ['post', '/user/mfa/webauthn/finish', 'user/mfa/webauthn/finish.post'],
    ['delete', '/user/mfa/webauthn', 'user/mfa/webauthn/index.delete'],
  ], {
    acl: {
      allowSystemACL: async () => true, getUserIdACL: async () => userId, allowUserSuperlevel: async () => userId,
    },
    prisma: {
      aPIToken: { deleteMany: async () => ({ count: 1 }) },
      linkedMFAMec: {
        findUnique: async ({ where }) => where.userId_mec.mec === 'TOTP' ? { credentials: { secret: [] } } : structuredClone(webauthn),
        update: async () => {},
      },
    },
    modules: {
      '~/server/internal/clients/handler': { default: { removeClient: async () => {} } },
      'otp-io': { totp: async () => code, SecretKey: Uint8Array },
      'otp-io/crypto': { hmac: () => {} },
      '~/server/internal/auth/totp': {
        dropDecodeArrayBase64: () => new Uint8Array(), dropEncodeArrayBase64: () => 'publicKey',
      },
      '~/server/internal/auth/webauthn': { getRpId: async () => new URL(origin).hostname },
      '~/server/internal/session': {
        default: {
          getSessionDataKey: async () => JSON.stringify({ challenge: 'challenge', user: { id: userId } }),
          deleteSessionDataKey: async () => {},
        },
      },
      '~/server/internal/config/sys-conf': { systemConfig: { getExternalUrl: async () => origin } },
      '@simplewebauthn/server': {
        verifyRegistrationResponse: async () => ({
          verified: true,
          registrationInfo: {
            credential: { id: credential.id, publicKey: new Uint8Array(), counter: 0 },
            credentialDeviceType: 'singleDevice',
            credentialBackedUp: false,
          },
        }),
      },
    },
  });
  await withRegistry(async (fetch) => {
    for (const [key, options] of [
      ['POST /api/v1/setup', {
        body: { code: 'code', username: 'sample', email: 'sample@example.test', displayName: 'Sample', password: 'password' },
      }],
      ['DELETE /api/v1/user/client/{id}', { params: { id } }],
      ['DELETE /api/v1/user/token/{id}', { params: { id } }],
      ['DELETE /api/v1/admin/token/{id}', { params: { id } }],
      ['POST /api/v1/user/mfa/totp/finish', { body: { code } }],
      ['POST /api/v1/user/mfa/webauthn/finish', { body: registration }],
      ['DELETE /api/v1/user/mfa/webauthn', { body: { id: credential.id } }],
    ]) {
      const answer = await fetch(key, options);
      assert.equal(answer.status, 204, key);
      assert.equal(answer.kind, 'empty', key);
      assert.equal(Object.hasOwn(answer, 'body'), false, key);
    }
  }, handle);
});
