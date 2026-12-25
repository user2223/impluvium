// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { failureStatus, failureText, readFailure } from '../../../server/shared/api/error.ts';

const server = new URL('../../../server/', import.meta.url);
const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
const refused = (status, code, fields) => Object.assign(new Error(), {
  response: { status, headers: new Headers() },
  data: { code, message: `Refused: ${code}.`, request_id: 'request', ...(fields && { fields }) },
});

/** Runs the script of a page, or a composable, with the names it finds in Nuxt. */
async function run(file, context, result) {
  const source = await readFile(new URL(file, server), 'utf8');
  const script = file.endsWith('.vue') ? source.match(/<script setup lang="ts">([\s\S]*?)<\/script>/)[1] : source;
  const code = stripTypeScriptTypes(script)
    .replace(/^import \{[^}]*\} from "[^"]+";$/gm, '')
    .replaceAll('export ', '');
  return new AsyncFunction(...Object.keys(context), `${code}\nreturn { ${result} };`)(...Object.values(context));
}

/** A browser at an address. `answer` gets every request. */
async function browser(address, answer) {
  const url = new URL(address, 'https://games.example.test');
  const state = { requests: [], went: [], signinName: { value: '' }, emitted: [] };
  const context = {
    failureStatus, failureText, readFailure,
    throwAccountLoadError: (error) => { throw error; },
    ref: (value) => ({ value }),
    reactive: (value) => value,
    useSigninError: () => async () => 'other',
    computed: (get) => ({ get value() { return get(); } }),
    useState: () => state.signinName,
    useI18n: () => ({ t: (key) => key }),
    watch: () => {},
    useHead: () => {},
    definePageMeta: () => {},
    defineModel: () => ({ value: true }),
    defineEmits: () => (...event) => { state.emitted.push(event); },
    useRoute: () => ({ path: url.pathname, hash: url.hash, fullPath: url.pathname + url.search }),
    useRouter: () => ({
      replace: async (target) => { state.went.push(['replace', target]); },
      push: async (target) => { state.went.push(['push', target]); },
    }),
    $registryFetch: async (key, options) => {
      state.requests.push([key, options?.body]);
      return { body: await answer(key) };
    },
  };
  Object.assign(context, await run('composables/link.ts', context, 'takeCode, isInvalidLink, useOneTimeLink, useSigninName'));
  Object.assign(context, await run('composables/recent-signin.ts', context, 'useRecentSignin'));
  return { ...state, context };
}

const register = (context) => run('pages/auth/register.vue', context, 'link, problem, canRetry, open, fixed, explain, create');
const account = { username: 'max.mustermann', displayName: 'Max', email: 'max@example.test', password: 'a long password' };

test('the registration takes the code out of the address and sends it only in a body', async () => {
  const { context, requests, went, signinName } = await browser('/auth/register#code=c0de', (key) =>
    key === 'POST /api/v1/auth/link' ? { kind: 'invitation', username: 'max.mustermann', email: null } : undefined);
  const { fixed, create, explain } = await register(context);
  assert.deepEqual(went.splice(0), [['replace', { path: '/auth/register', hash: '' }]]);
  assert.deepEqual(fixed.value, { username: 'max.mustermann' });
  await create(account);
  assert.deepEqual(requests, [
    ['POST /api/v1/auth/link', { code: 'c0de' }],
    ['POST /api/v1/auth/link/account', { code: 'c0de', ...account }],
  ]);
  assert.deepEqual(went, [['push', '/auth/signin']]);
  assert.equal(signinName.value, 'max.mustermann');

  assert.equal(explain(refused(409, 'username_taken')), 'auth.register.nameTaken');
  assert.equal(explain(refused(400, 'invalid_invite')), 'auth.link.invalid');
  assert.equal(explain(refused(503, 'not_ready')), undefined);
});

test('somebody who may choose the name can choose another one', async () => {
  const { context } = await browser('/auth/register#code=c0de', () => ({ kind: 'invitation', username: null, email: null }));
  const { fixed, explain } = await register(context);
  assert.deepEqual(fixed.value, {});
  assert.equal(explain(refused(409, 'username_taken')), undefined);
});

test('an invalid link is final, and any other failure can be tried again with the same code', async () => {
  const answers = [new TypeError('Failed to fetch'), refused(400, 'invalid_invite')];
  const { context, requests } = await browser('/auth/register#code=c0de', () => { throw answers.shift(); });
  const { link, problem, canRetry, open } = await register(context);
  assert.deepEqual([link.value, canRetry.value], [undefined, true]);
  await open();
  assert.deepEqual([link.value, canRetry.value, problem.value], [undefined, false, 'auth.link.invalid']);
  assert.deepEqual(requests, Array(2).fill(['POST /api/v1/auth/link', { code: 'c0de' }]));
});

test('a link for a new password sets it and leads to the sign-in', async () => {
  let failure;
  const { context, requests, went, signinName } = await browser('/auth/reset#code=c0de', (key) => {
    if (key === 'POST /api/v1/auth/link') return { kind: 'password', username: 'anna.b', email: null };
    if (failure) throw failure;
  });
  const { passwords, submit, error } = await run('pages/auth/reset.vue', context, 'passwords, submit, error');
  Object.assign(passwords, { password: 'a new password', repeated: 'a typo' });
  await submit();
  assert.equal(error.value, 'setup.differentPasswords');
  passwords.repeated = 'a new password';
  for (const [refusal, text] of [
    [refused(400, 'invalid_invite'), 'auth.link.invalid'],
    [refused(400, 'invalid_request_body', [{ field: 'password', code: 'too_short' }]), 'account.password.tooShort'],
    [refused(503, 'not_ready'), 'other'],
  ]) {
    failure = refusal;
    await submit();
    assert.equal(error.value, text);
  }
  failure = undefined;
  went.length = 0;
  await submit();
  assert.deepEqual(requests.at(-1), ['POST /api/v1/auth/link/password', { code: 'c0de', password: 'a new password' }]);
  assert.deepEqual(went, [['push', '/auth/signin']]);
  assert.equal(signinName.value, 'anna.b');
});

test('each page takes only links of its kind', async () => {
  for (const [page, kind] of [['register', 'password'], ['reset', 'invitation']]) {
    const { context } = await browser(`/auth/${page}#code=c0de`, () => ({ kind, username: 'anna.b', email: null }));
    const { link, problem, canRetry } = await run(`pages/auth/${page}.vue`, context, 'link, problem, canRetry');
    assert.deepEqual([link.value, problem.value, canRetry.value], [undefined, 'auth.link.invalid', false]);
  }
});

test('an administrator with an old sign-in confirms it before the form opens, and also when it gets too old there', async () => {
  const signIn = ['push', { path: '/auth/signin', query: { redirect: '/admin/users/auth/simple', superlevel: 'true' } }];
  const answers = { 'GET /api/v1/admin/auth/invitation': () => [], 'GET /api/v1/user/superlevel': () => false };
  const { context, went } = await browser('/admin/users/auth/simple', (key) => answers[key]());
  const page = await run('pages/admin/users/auth/simple/index.vue', context, 'startInvitation, isInviting');
  await page.startInvitation();
  assert.equal(page.isInviting.value, false);
  assert.deepEqual(went.splice(0), [signIn]);
  answers['GET /api/v1/user/superlevel'] = () => true;
  await page.startInvitation();
  assert.equal(page.isInviting.value, true);
  assert.deepEqual(went, []);

  answers['POST /api/v1/admin/auth/invitation'] = () => { throw refused(403, 'forbidden'); };
  const dialog = await run('components/Modal/CreateInvitation.vue', context, 'invite, error');
  await dialog.invite();
  assert.deepEqual(went, [signIn]);
  assert.equal(dialog.error.value, undefined);
});

test('the form sends only what is decided, and says which field is wrong', async () => {
  const made = { invitation: { id: 'one' }, link: 'https://games.example.test/auth/register#code=c0de' };
  let answer = () => { throw refused(400, 'invalid_request_body', [{ field: 'username', code: 'too_short' }]); };
  const { context, requests, emitted } = await browser('/admin/users/auth/simple', () => answer());
  const { invite, error, username, days, open } = await run(
    'components/Modal/CreateInvitation.vue', context, 'invite, error, username, days, open');
  username.value = 'max';
  await invite();
  assert.equal(error.value, 'users.admin.simple.inviteUsernameFormat');
  assert.equal(open.value, true);

  answer = () => made;
  username.value = '';
  days.value = 365;
  await invite();
  const { expires, ...body } = requests[1][1];
  assert.deepEqual(body, { isAdmin: false });
  assert.ok(Math.abs(Date.parse(expires) - Date.now() - 365 * 86_400_000) < 60_000);
  assert.deepEqual(emitted, [['created', made]]);
  assert.equal(open.value, false);
});

test('an invitation that is gone already disappears from the list, any other stays', async () => {
  const answers = [[{ id: 'one' }, { id: 'two' }], refused(404, 'not_found'), refused(503, 'not_ready')];
  const { context } = await browser('/admin/users/auth/simple', () => {
    const answer = answers.shift();
    if (answer instanceof Error) throw answer;
    return answer;
  });
  const { remove, invitations, error, show, latest } = await run(
    'pages/admin/users/auth/simple/index.vue', context, 'remove, invitations, error, show, latest');
  show({ invitation: { id: 'one' }, link: 'https://games.example.test/auth/register#code=c0de' });
  assert.equal(latest.value.invitation.id, 'one');
  await remove('one');
  assert.equal(latest.value, undefined, 'a link that does not work any more');
  assert.deepEqual(invitations.value, [{ id: 'two' }]);
  await remove('two');
  assert.deepEqual(invitations.value, [{ id: 'two' }]);
  assert.match(error.value, /not_ready/);
});
