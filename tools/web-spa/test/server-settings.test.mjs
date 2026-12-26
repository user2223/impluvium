// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { isTooLarge } from '../../../server/shared/api/upload.ts';
import { browser, refused, run } from './page-script.mjs';

const READ = 'GET /api/v1/settings';
const CHANGE = 'PATCH /api/v1/admin/settings';
const UPLOAD = 'POST /api/v1/admin/settings/logo';

test('the name and the logo are saved together, and the page shows them afterwards', async () => {
  const answers = {
    [READ]: () => ({ generalSettings: { serverName: 'Cellar', mLogoObjectId: null } }),
    [CHANGE]: () => { throw refused(400, 'invalid_request_body'); },
  };
  const { context, requests } = await browser('/admin/settings', (key) => answers[key]());
  let reloads = 0;
  context.window = { location: { reload: () => { reloads++; } } };
  const page = await run('pages/admin/settings/index.vue', context,
    'serverName, logo, customLogo, changed, offer, save, saving, problem');
  assert.equal(page.changed.value, false);
  page.serverName.value = 'Cellar ';
  assert.equal(page.changed.value, false);
  page.serverName.value = 'Attic';
  assert.equal(page.changed.value, true);
  page.offer({ id: 'picture' });
  assert.deepEqual([page.logo.value, page.customLogo.value], ['picture', 'picture']);

  await page.save();
  assert.match(page.problem.value, /invalid_request_body/);
  assert.deepEqual([reloads, page.saving.value], [0, false]);
  answers[CHANGE] = () => undefined;
  await page.save();
  assert.deepEqual([reloads, page.problem.value], [1, undefined]);
  assert.deepEqual(requests.at(-1), [CHANGE, { generalSettings: { serverName: 'Attic', mLogoObjectId: 'picture' } }]);

  // The own logo stays on offer when the other one is chosen.
  page.logo.value = null;
  assert.equal(page.customLogo.value, 'picture');
});

test('a logo is sent as it is, and a refused one can be tried again', async () => {
  const picture = new File(['bytes'], 'logo.png', { type: 'image/png' });
  const answers = { [UPLOAD]: () => { throw refused(415, 'unsupported_media_type'); } };
  const { context, requests, emitted } = await browser('/admin/settings', (key) => answers[key]());
  const open = { value: true };
  Object.assign(context, {
    isTooLarge,
    defineModel: () => open,
    defineProps: () => ({ target: { key: UPLOAD }, accept: 'image/png' }),
  });
  const { file, uploadFile_wrapper, uploadLoading, uploadError } = await run('components/Modal/UploadFile.vue', context,
    'file, uploadFile_wrapper, uploadLoading, uploadError');
  const upload = async () => {
    uploadFile_wrapper();
    while (uploadLoading.value) await new Promise((resolve) => { setImmediate(resolve); });
  };
  file.value = [picture];
  await upload();
  assert.match(uploadError.value, /unsupported_media_type/);
  assert.deepEqual([open.value, emitted], [true, []]);
  answers[UPLOAD] = () => ({ id: 'picture' });
  await upload();
  assert.deepEqual([open.value, uploadError.value], [false, undefined]);
  assert.deepEqual(emitted, [['logo-upload', { id: 'picture' }]]);
  assert.equal(requests.at(-1)[1], picture);

  // The server would refuse it before the browser has sent it all.
  file.value = [new File([new Uint8Array(10 * 1024 * 1024 + 1)], 'large.png', { type: 'image/png' })];
  await upload();
  assert.equal(uploadError.value, 'uploadTooLarge');
  assert.equal(requests.length, 2);
});
