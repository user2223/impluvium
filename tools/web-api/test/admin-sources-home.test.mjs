// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import { workingLibrarySource } from '../../../server/server/internal/library/source.ts';
import { fsStats } from '../../../server/server/internal/utils/files.ts';
import { formatSourceBytes, sourceUtilization } from '../../../server/utils/source-utilization.ts';
import { adminSourcesNitroFixture } from './fixtures/admin-sources-nitro.mjs';
import { loadRegistryWrapper } from './wrapper.mjs';

test('filesystem byte counts use native bigint stats through decimal JSON serialization', (t) => {
  const statfs = t.mock.method(fs, 'statfsSync', () => ({
    bavail: 3002399751580331n,
    blocks: 6148914691236517205n,
    bsize: 3n,
  }));
  const stats = fsStats('library');
  assert.deepEqual(statfs.mock.calls[0].arguments, ['library', { bigint: true }]);
  assert.equal(JSON.stringify(stats), '{"freeSpace":"9007199254740993","totalSpace":"18446744073709551615"}');
});

test('source projection keeps only the wire fields and omits unavailable statistics', () => {
  const source = {
    id: 'sample', name: 'Sample', backend: 'Filesystem', options: { baseDir: 'library', label: null },
  };
  const record = { ...source, games: [], internal: true };
  assert.deepEqual(workingLibrarySource(record, false), { ...source, working: false });
  assert.deepEqual(workingLibrarySource(record, true), { ...source, working: true });
  const fsStats = { freeSpace: '0', totalSpace: '0' };
  assert.deepEqual(workingLibrarySource(record, true, fsStats), { ...source, working: true, fsStats });
});

test('source utilization preserves exact ratios and distinguishes absent from zero totals', () => {
  assert.equal(sourceUtilization(undefined), undefined);
  assert.deepEqual(sourceUtilization({ totalSpace: '0', freeSpace: '0' }), { percentage: 0, color: 'blue' });
  assert.deepEqual(sourceUtilization({ totalSpace: '1', freeSpace: '2' }), { percentage: 0, color: 'blue' });
  // A one-byte difference at the rounding boundary disappears in a JS number.
  const totalSpace = '18446744073709551200';
  assert.deepEqual(sourceUtilization({ totalSpace, freeSpace: '18423685643617414261' }), { percentage: 0.13, color: 'blue' });
  assert.deepEqual(sourceUtilization({ totalSpace, freeSpace: '18423685643617414262' }), { percentage: 0.12, color: 'blue' });
  for (const [freeSpace, percentage, color] of [
    ['30000', 70, 'blue'], ['29999', 70, 'orange'],
    ['10000', 90, 'orange'], ['9999', 90, 'red'],
  ]) {
    assert.deepEqual(sourceUtilization({ totalSpace: '100000', freeSpace }), { percentage, color });
  }
});

test('source byte counts retain the legacy units and use exact decimal formatting', () => {
  for (const [bytes, expected] of [
    ['0', '0 B'], ['1023', '1023 B'], ['1030', '1.01 KiB'],
    ['1099511627776', '1.00 TiB'], ['1125899906842624', '1024.00 TiB'],
    ['18446744073709551615', '16777216.00 TiB'],
  ]) assert.equal(formatSourceBytes(bytes), expected);
});

test('the Nitro home and source handlers preserve projected stats through the registry wrapper', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const createBody = { name: 'Sample', backend: 'Filesystem', options: { baseDir: 'library' } };
  const offline = { ...createBody, id: 'offline', working: false };
  const { dispatch } = await adminSourcesNitroFixture([{ ...offline, internal: true }]);
  t.mock.method(fs, 'statfsSync', () => ({
    bavail: 3002399751580331n, blocks: 6148914691236517205n, bsize: 3n,
  }));
  const request = t.mock.method(globalThis, 'fetch', dispatch);
  const headers = { Authorization: 'sample' };
  const created = await $registryFetch('POST /api/v1/admin/library/sources', { body: createBody, headers });
  const id = 'source-1';
  const online = { ...createBody, id, working: true, fsStats: { freeSpace: '9007199254740993', totalSpace: '18446744073709551615' } };
  assert.deepEqual(created.body, online);
  const sources = [offline, online];
  assert.deepEqual((await $registryFetch('GET /api/v1/admin/home')).body, {
    version: 'sample', gameCount: 0, userStats: { userCount: 0, activeSessions: 0 }, sources,
  });
  assert.deepEqual((await $registryFetch('GET /api/v1/admin/library/sources')).body, sources);
  const patchBody = { id, name: 'Updated', options: { baseDir: 'updated-library', label: null } };
  const patched = await $registryFetch('PATCH /api/v1/admin/library/sources', { body: patchBody, headers });
  assert.deepEqual(patched.body, { ...patchBody, backend: 'Filesystem', working: true });
  assert.equal(Object.hasOwn(patched.body, 'fsStats'), false);
  const [post, , , patch] = request.mock.calls;
  assert.deepEqual(JSON.parse(post.arguments[1].body), createBody);
  assert.deepEqual(JSON.parse(patch.arguments[1].body), patchBody);
  assert.equal(post.arguments[1].headers.get('Authorization'), 'sample');
  assert.equal(patch.arguments[1].headers.get('Authorization'), 'sample');
});

test('out-of-range filesystem totals are omitted during create, list and home', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const { dispatch, records } = await adminSourcesNitroFixture();
  t.mock.method(fs, 'statfsSync', () => ({ bavail: 1n, blocks: 2n ** 52n, bsize: 4096n }));
  t.mock.method(globalThis, 'fetch', dispatch);
  const body = { name: 'Sample', backend: 'Filesystem', options: { baseDir: 'library' } };
  const created = await $registryFetch('POST /api/v1/admin/library/sources', { body });
  const source = { ...body, id: 'source-1', working: true };
  assert.deepEqual(created.body, source);
  assert.deepEqual((await $registryFetch('GET /api/v1/admin/library/sources')).body, [source]);
  assert.deepEqual((await $registryFetch('GET /api/v1/admin/home')).body.sources, [source]);
  assert.equal(records.size, 1);
});

test('failed filesystem reads leave source creation without a persisted or registered source', async (t) => {
  const { dispatch, records, libraryManager } = await adminSourcesNitroFixture();
  t.mock.method(fs, 'statfsSync', () => { throw new Error('Filesystem unavailable'); });
  const body = JSON.stringify({ name: 'Sample', backend: 'Filesystem', options: { baseDir: 'library' } });
  await assert.rejects(dispatch('/api/v1/admin/library/sources', { method: 'POST', body }), {
    statusCode: 400, statusMessage: 'Failed to create source: Error: Filesystem unavailable',
  });
  assert.equal(records.size, 0);
  assert.equal(libraryManager.getLibrary('source-1'), undefined);
});
