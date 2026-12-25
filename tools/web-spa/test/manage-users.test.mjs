// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { browser, refused, run } from './page-script.mjs';

const DISABLE = 'POST /api/v1/admin/users/{id}/disable';
const ENABLE = 'POST /api/v1/admin/users/{id}/enable';
const PREVIEW = 'GET /api/v1/admin/users/{id}/purge-impact';
const PURGE = 'POST /api/v1/admin/users/{id}/purge';
const signIn = ['push', { path: '/auth/signin', query: { redirect: '/admin/users', superlevel: 'true' } }];
const lost = () => { throw new TypeError('Failed to fetch'); };

/** The list of users with `max`. `answers` has a function for each request. */
async function administration(answers, enabled) {
  const page = await browser('/admin/users', (key) => answers[key]());
  const user = { id: 'max', username: 'max', enabled };
  const list = { now: [{ id: 'me', enabled: true }, user] };
  Object.assign(page.context, {
    defineProps: () => ({ user }),
    onMounted: () => {},
    fetchUsers: async () => {
      if (!list.now) throw new TypeError('Failed to fetch');
      return list.now;
    },
    useUsers: () => ({}),
    useUser: () => ({}),
  });
  Object.assign(page.context, await run('composables/user-action.ts', page.context, 'useUserAction'));
  return { ...page, list, user };
}

test('disabling somebody closes the dialog once the account is disabled, also when the answer gets lost', async () => {
  const answers = { [DISABLE]: () => undefined };
  const { context, requests, emitted, list, user } = await administration(answers, true);
  const { disable, problem } = await run('components/Modal/DisableUser.vue', context, 'disable, problem');
  await disable();
  assert.deepEqual(requests, [[DISABLE, undefined]]);
  assert.deepEqual(emitted.splice(0), [['close']]);

  answers[DISABLE] = lost;
  await disable();
  assert.deepEqual(emitted, []);
  assert.equal(problem.value, 'errors.unknown');
  list.now = [{ ...user, enabled: false }];
  await disable();
  assert.deepEqual(emitted, [['close']]);
});

test('enabling somebody needs a recent sign-in', async () => {
  const answers = { [ENABLE]: () => { throw refused(403, 'forbidden'); } };
  const { context, went, user } = await administration(answers, false);
  const { enable, problem } = await run('pages/admin/users/index.vue', context, 'enable, problem');
  await enable(user);
  assert.deepEqual(went, [signIn]);
  assert.equal(problem.value, undefined);
  answers[ENABLE] = () => { throw refused(503, 'not_ready'); };
  await enable(user);
  assert.match(problem.value, /not_ready/);
});

test('an account is deleted as its preview shows it, and after a change there is a new preview', async () => {
  const tokens = ['first', 'second'];
  const answers = {
    [PREVIEW]: () => ({ status: 'ready', impact: {}, impactToken: tokens.shift() }),
    [PURGE]: () => { throw refused(409, 'purge_impact_changed'); },
  };
  const { context, requests, emitted } = await administration(answers, false);
  const { load, remove, preview, problem } = await run(
    'components/Modal/DeleteUser.vue', context, 'load, remove, preview, problem');
  await remove();
  assert.deepEqual(requests, [], 'nothing goes without a preview');
  await load();
  await remove();
  assert.deepEqual(emitted, []);
  assert.equal(preview.value.impactToken, 'second');
  assert.match(problem.value, /purge_impact_changed/);

  answers[PURGE] = () => undefined;
  await remove();
  assert.deepEqual(emitted, [['close']]);
  assert.deepEqual(requests.filter(([key]) => key === PURGE).map(([, body]) => body.impactToken), ['first', 'second']);
});

test('a deletion without an answer is over when the account is gone', async () => {
  const answers = { [PREVIEW]: () => ({ status: 'ready', impact: {}, impactToken: 'token' }), [PURGE]: lost };
  const { context, emitted, list } = await administration(answers, false);
  const { load, remove, preview } = await run('components/Modal/DeleteUser.vue', context, 'load, remove, preview');
  await load();
  list.now = undefined;
  await remove();
  assert.deepEqual(emitted, [], 'nobody knows');
  assert.ok(preview.value);
  list.now = [];
  await remove();
  assert.deepEqual(emitted, [['close']]);
});

test('a sign-in that got too old while the dialog was open is asked for once', async () => {
  const answers = {
    [PREVIEW]: () => ({ status: 'ready', impact: {}, impactToken: 'token' }),
    [PURGE]: () => { throw refused(403, 'forbidden'); },
  };
  const { context, requests, went } = await administration(answers, false);
  const { load, remove } = await run('components/Modal/DeleteUser.vue', context, 'load, remove');
  await load();
  await remove();
  assert.deepEqual(went, [signIn]);
  assert.equal(requests.length, 2);
});
