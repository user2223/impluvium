// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

const server = new URL('../../../server/', import.meta.url);
const { loadRegistryWrapper } = await import('./wrapper.mjs');
const { failureStatus, failureText } = await import(new URL('shared/api/error.ts', server));
const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
const createError = ({ statusCode, cause, fatal = false }) => Object.assign(
  new Error('Page load failed', { cause }),
  { statusCode, fatal },
);

const helper = stripTypeScriptTypes(await readFile(new URL('utils/account-load-error.ts', server), 'utf8'))
  .replace(/^import [^\n]+\n/m, '')
  .replace('export function ', 'return function ');
const throwAccountLoadError = new Function('failureStatus', 'createError', helper)(failureStatus, createError);

async function runPage(file, context, result = '') {
  const source = await readFile(new URL(file, server), 'utf8');
  const script = source.match(/<script setup lang="ts">([\s\S]*?)<\/script>/)?.[1];
  assert.ok(script, `Missing setup script in ${file}`);
  const code = stripTypeScriptTypes(script)
    .replace(/^import \{[^}]*\} from "[^"]+";$/gm, '');
  return new AsyncFunction(...Object.keys(context), code + '\n' + result)(...Object.values(context));
}

for (const [page, path, search, status, query] of [
  ['pages/auth/register.vue', '/api/v1/auth/signup/simple', '?id=expired-invitation', 404, { id: 'expired-invitation' }],
  ['pages/account/devices.vue', '/api/v1/user/client', '', 403, {}],
]) test(`${page} raises a fatal HTTP ${status} with the registry cause during page navigation`, async () => {
  const { $registryFetch } = await loadRegistryWrapper();
  const nativeFetch = globalThis.fetch;
  let requests = 0;
  globalThis.fetch = async (request) => {
    requests++;
    const url = new URL(request, 'http://192.0.2.1');
    assert.equal(url.pathname, path);
    assert.equal(url.search, search);
    return Response.json({ message: 'Foreign message' }, {
      status, headers: { 'x-request-id': 'sample-request' },
    });
  };
  try {
    await assert.rejects(runPage(page, {
      $registryFetch, throwAccountLoadError, createError,
      useI18n: () => ({ t: (key) => key }),
      useRoute: () => ({ query }),
      useRouter: () => ({}),
    }), (error) => {
      assert.equal(error.fatal, true);
      assert.equal(error.statusCode, status);
      assert.equal(failureStatus(error.cause), status);
      assert.match(failureText(error.cause, 'Unknown response'), /sample-request/);
      assert.doesNotMatch(failureText(error.cause, 'Unknown response'), /Foreign message/);
      return true;
    });
    assert.equal(requests, 1);
  } finally {
    globalThis.fetch = nativeFetch;
  }
});

test('a cancelled account page load preserves the cancellation error', async () => {
  const cancelled = new DOMException('Page load cancelled', 'AbortError');
  await assert.rejects(runPage('pages/account/devices.vue', {
    $registryFetch: async () => { throw cancelled; },
    throwAccountLoadError,
  }), (error) => error === cancelled);
});

async function groupPage({ status = 200, patchError, refreshError } = {}) {
  const requests = [];
  const group = { id: 'sample-group', name: 'Sample', description: '', users: [], bannedAgeRatings: [] };
  let selectionAtFollowup;
  let page;
  const id = 'sample-user';
  page = await runPage('pages/admin/users/groups/[id].vue', {
    $registryFetch: async (key, options) => {
      requests.push(key);
      switch (key) {
        case 'GET /api/v1/admin/groups/{id}':
          assert.deepEqual(options, { params: { id: group.id } });
          if (page) {
            selectionAtFollowup = page.selectedUserId.value;
            if (refreshError) throw refreshError;
          }
          return { body: group };
        case 'GET /api/v1/admin/users':
          return { body: [{ id }] };
        case 'GET /api/v1/admin/auth':
          return { body: {} };
        case 'PATCH /api/v1/admin/groups/{id}/members':
          assert.deepEqual(options, { params: { id: group.id }, body: { userIds: [id] } });
          if (patchError) throw patchError;
          return status === 200 ? { status, body: group } : { status };
        default:
          assert.fail(`Unexpected request ${key}`);
      }
    },
    throwAccountLoadError,
    useHead: () => {},
    definePageMeta: () => {},
    useRoute: () => ({ params: { id: group.id } }),
    useRouter: () => ({
      push: async (path) => {
        assert.equal(path, '/admin/users');
        selectionAtFollowup = page.selectedUserId.value;
        requests.push(path);
      },
    }),
    ref: (value) => ({ value }),
    computed: (getter) => ({ get value() { return getter(); } }),
    watch: () => {},
    inferMaxAgeFromBannedRatings: () => null,
    ageRatingOrganizationValues: [],
  }, 'return { addMember, selectedUserId, group };');
  page.selectedUserId.value = id;
  requests.length = 0;
  return { ...page, requests, selectionAtFollowup: () => selectionAtFollowup };
}

test('adding a group member clears selection before a refresh that fails', async () => {
  const refreshError = new Error('Refresh failed');
  const page = await groupPage({ refreshError });
  await assert.rejects(page.addMember(), (error) => error === refreshError);
  assert.equal(page.selectionAtFollowup(), '');
  assert.equal(page.selectedUserId.value, '');
  assert.deepEqual(page.requests, ['PATCH /api/v1/admin/groups/{id}/members', 'GET /api/v1/admin/groups/{id}']);
});

test('a failed group member PATCH keeps the selected user', async () => {
  const patchError = new Error('Update failed');
  const page = await groupPage({ patchError });
  await assert.rejects(page.addMember(), (error) => error === patchError);
  assert.equal(page.selectedUserId.value, 'sample-user');
  assert.deepEqual(page.requests, ['PATCH /api/v1/admin/groups/{id}/members']);
});

test('adding a group member clears selection before leaving a deleted group', async () => {
  const page = await groupPage({ status: 204 });
  await page.addMember();
  assert.equal(page.selectionAtFollowup(), '');
  assert.equal(page.selectedUserId.value, '');
  assert.equal(page.group.value, null);
  assert.deepEqual(page.requests, ['PATCH /api/v1/admin/groups/{id}/members', '/admin/users']);
});
