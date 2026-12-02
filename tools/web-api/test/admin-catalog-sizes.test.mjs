// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { clientSize, diskSize, readManifestSizes } from '../../../server/server/internal/admin-catalog/version-size.ts';

test('catalog sizes preserve raw u64 manifest tokens and sum selected files without rounding', () => {
  const base = readManifestSizes(`{
    "size": 18446744073709551615,
    "chunks": {
      "retained": { "files": [{ "filename": "game", "length": 9007199254740993 }, { "filename": "replaced", "length": 2 }] },
      "discarded": { "files": [{ "filename": "obsolete", "length": 99 }] }
    }
  }`);
  const delta = readManifestSizes('{"size":3,"chunks":{"new":{"files":[{"filename":"replaced","length":3}]}}}');
  assert.equal(diskSize(base), '18446744073709551615');
  assert.deepEqual(clientSize('delta', {
    fileList: { game: 'base', replaced: 'delta' },
    manifests: { base: { chunks: { retained: {} } }, delta: { chunks: { new: {} } } },
  }, new Map([['base', base], ['delta', delta]])), {
    versionId: 'delta', installSize: '9007199254740996', downloadSize: '9007199254740998',
  });
});

test('catalog sizes handle unreadable manifests, imprecise numbers and u64 aggregate overflow', () => {
  assert.equal(readManifestSizes('{'), undefined);
  assert.equal(diskSize(readManifestSizes('{')), null);
  assert.equal(diskSize(readManifestSizes({ size: 1, chunks: {} })), '1');
  assert.equal(diskSize(readManifestSizes({ size: Number(9007199254740993n), chunks: {} })), null);
  const source = readManifestSizes(`{
    "size": 18446744073709551615,
    "chunks": {"selected":{"files":[{"filename":"a","length":18446744073709551615},{"filename":"b","length":1}]}}
  }`);
  assert.throws(() => clientSize('sample', {
    fileList: { a: 'sample', b: 'sample' },
    manifests: { sample: { chunks: { selected: {} } } },
  }, new Map([['sample', source]])), /out of range/);
});
