// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import * as runtime from '../../../server/shared/api/shapes/runtime.ts';

function equalVariants(actual, expected) {
  assert.equal(new Set(actual).size, actual.length, 'runtime variants must be unique');
  assert.deepEqual([...actual].sort(), [...expected].sort());
}

test('every generated runtime array contains exactly its Rust-derived TypeScript enum variants', async () => {
  const arrays = Object.entries(runtime).filter(([name]) => name.endsWith('Values'));
  assert.equal(arrays.length, 14);
  assert.ok(runtime.authProviderValues);
  assert.ok(runtime.mfaMethodValues);
  for (const [constant, values] of arrays) {
    const name = constant[0].toUpperCase() + constant.slice(1, -'Values'.length);
    const source = await readFile(new URL(`../../../server/shared/api/shapes/${name}.ts`, import.meta.url), 'utf8');
    const union = new RegExp(`export type ${name} = ([^;]+);`).exec(source)?.[1];
    assert.ok(union, `missing string enum ${name}`);
    equalVariants(values, union.split('|').map((part) => JSON.parse(part.trim())));
  }
});

test('enum equality refuses both added and removed variants and duplicates', () => {
  equalVariants(['one', 'two'], ['two', 'one']);
  assert.throws(() => equalVariants(['one'], ['one', 'two']), assert.AssertionError);
  assert.throws(() => equalVariants(['one', 'two'], ['one']), assert.AssertionError);
  assert.throws(() => equalVariants(['one', 'one'], ['one']), assert.AssertionError);
});
