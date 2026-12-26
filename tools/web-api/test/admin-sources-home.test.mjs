// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import { workingLibrarySource } from '../../../server/server/internal/library/source.ts';
import { fsStats } from '../../../server/server/internal/utils/files.ts';
import { adminSourcesNitroFixture } from './fixtures/admin-sources-nitro.mjs';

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
