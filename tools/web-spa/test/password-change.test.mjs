// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

const server = new URL('../../../server/', import.meta.url);

test('a password change says what happened, also when the answer got lost', async () => {
  const source = await readFile(new URL('composables/user.ts', server), 'utf8');
  const code = stripTypeScriptTypes(source)
    .replace('"~/shared/api/error"', JSON.stringify(new URL('shared/api/error.ts', server).href))
    .replace('"./session-context"', JSON.stringify(new URL('composables/session-context.ts', server).href));
  const { confirmSessionContext, onSessionContext, sessionContext } = await import(new URL('composables/session-context.ts', server));
  const ada = { id: 'ada', admin: true };
  const user = { value: ada };
  confirmSessionContext(ada);
  // The application forgets the account whenever a session ends.
  const stop = onSessionContext((session) => { if (!session) user.value = undefined; });
  const { generation } = sessionContext();
  let announcements = 0;
  const { usePasswordChange } = await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`);
  let answer;
  globalThis.useI18n = () => ({ t: (key) => key });
  globalThis.useState = () => user;
  globalThis.announceSessionChange = () => { announcements++; };
  globalThis.$registryFetch = async (key, { body }) => {
    assert.equal(key, 'POST /api/v1/user/password');
    assert.deepEqual(body, { currentPassword: 'old', newPassword: 'new' });
    if (answer) throw answer;
  };
  const failure = (status, code, fields) => ({
    response: { status },
    data: { code, message: `message of ${code}`, request_id: 'request', ...(fields && { fields }) },
  });
  try {
    for (const [given, text] of [
      [undefined, 'account.password.changed'],
      [failure(400, 'invalid_request_body', [{ field: 'currentPassword', code: 'wrong' }]), 'account.password.wrong'],
      [failure(400, 'invalid_request_body', [{ field: 'newPassword', code: 'too_short' }]), 'account.password.tooShort'],
      [failure(429, 'too_many_attempts'), 'message of too_many_attempts'],
      [failure(503, 'not_ready'), 'message of not_ready'],
      // In all these cases the server may have changed the password.
      [new TypeError('Failed to fetch'), 'account.password.unclear'],
      [failure(500, 'internal_error'), 'account.password.unclear'],
      [failure(408, 'request_timeout'), 'account.password.unclear'],
      [{ response: { status: 502 }, data: '<html>' }, 'account.password.unclear'],
    ]) {
      answer = given;
      assert.deepEqual(await usePasswordChange()('old', 'new'), { changed: !given, text });
      // Only the change itself brings a new session, for the same account.
      assert.equal(announcements, 1);
      assert.ok(sessionContext().generation > generation);
      assert.deepEqual(sessionContext().session, ada);
      assert.equal(user.value, ada, 'the page still shows the account');
    }
  } finally {
    stop();
    for (const name of ['useI18n', 'useState', 'announceSessionChange', '$registryFetch']) delete globalThis[name];
  }
});
