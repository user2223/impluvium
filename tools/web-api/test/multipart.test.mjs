// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { multipartFiles, registryMultipart } from '../../../server/shared/api/multipart.ts';
import { uploadMultipart } from '../../../server/shared/api/upload.ts';

test('multipart descriptors preserve named file order, duplicate names, filenames and bytes', async () => {
  const files = [
    { name: 'repeated', filename: 'first.png', content: new Uint8Array([0, 255, 128]) },
    { name: 'repeated', filename: 'second.png', content: new Uint8Array([1, 2]).buffer },
    { filename: 'last.png', content: new Blob(['last'], { type: 'image/png' }) },
  ];
  const form = registryMultipart('POST /api/v1/admin/game/image', { files, id: 'sample' });
  assert.deepEqual([...form.keys()], ['repeated', 'repeated', 'last.png', 'id']);
  assert.deepEqual(form.getAll('repeated').map(({ name }) => name), ['first.png', 'second.png']);
  assert.deepEqual(new Uint8Array(await form.getAll('repeated')[0].arrayBuffer()), new Uint8Array([0, 255, 128]));
  assert.deepEqual(new Uint8Array(await form.getAll('repeated')[1].arrayBuffer()), new Uint8Array([1, 2]));
  assert.equal(form.get('last.png').type, 'image/png');
  assert.equal(await form.get('last.png').text(), 'last');
  assert.equal(form.get('id'), 'sample');
  assert.equal(form.has('files'), false);
  assert.equal(files[0].name, 'repeated');
});

test('typed metadata and news fields keep empty text, omission and JSON tag encoding', () => {
  const metadata = registryMultipart('POST /api/v1/admin/game/{id}/metadata', { files: [], name: '', description: undefined });
  assert.deepEqual([...metadata], [['name', '']]);
  const news = registryMultipart('POST /api/v1/admin/news', {
    files: [], title: '', description: 'Sample', content: 'Content', tags: JSON.stringify(['one', 'two']),
  });
  assert.deepEqual([...news], [['title', ''], ['description', 'Sample'], ['content', 'Content'], ['tags', '["one","two"]']]);
  assert.equal(registryMultipart('POST /api/v1/admin/news', { files: [], title: '', description: '', content: '' }).has('tags'), false);
});

test('file selections use filenames as field names and reject invalid multipart encodings', () => {
  const selected = [new File(['first'], 'same.png'), new File(['second'], 'same.png')];
  const files = multipartFiles(selected);
  assert.equal(files[0].content, selected[0]);
  assert.deepEqual(files.map(({ name, filename }) => [name, filename]), [['same.png', 'same.png'], ['same.png', 'same.png']]);
  assert.equal(registryMultipart('POST /api/v1/admin/settings/logo', { files }).getAll('same.png').length, 2);
  const game = uploadMultipart({ key: 'POST /api/v1/admin/game/image', fields: { id: 'sample' } }, selected);
  assert.equal(game.get('id'), 'sample');
  assert.equal(game.getAll('same.png').length, 2);
  for (const key of ['POST /api/v1/admin/company/{id}/icon', 'POST /api/v1/admin/company/{id}/banner', 'POST /api/v1/admin/settings/logo']) {
    const form = uploadMultipart({ key, params: { id: 'sample' }, fields: {} }, selected);
    assert.deepEqual([...form.keys()], ['same.png', 'same.png']);
  }
  assert.throws(() => registryMultipart('GET /api/v1', { files: [] }), /multipart registry route/);
  assert.throws(() => registryMultipart('POST /api/v1/admin/game/image', { files: [], id: 1 }), /multipart text/);
  assert.throws(() => registryMultipart('POST /api/v1/admin/settings/logo', { files: 'wrong' }), /multipart files/);
  assert.throws(() => registryMultipart('POST /api/v1/admin/settings/logo', { files: [{ filename: '', content: new Blob() }] }), /filename/);
});
