// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { checkRegistryTypes } from '../check-registry-types.mjs';
import { readFile } from 'node:fs/promises';

const root = fileURLToPath(new URL('../../../', import.meta.url));

test('the strict registry program accepts the wrapper and rejects a deliberate type error', async () => {
  assert.match(await checkRegistryTypes(), /all 3 wrapper modules/);
  const fixture = join(dirname(fileURLToPath(import.meta.url)), 'fixtures/registry-type-error.ts');
  await assert.rejects(checkRegistryTypes([fixture]), /registry-type-error.ts/);
});

for (const [shape, before, after, consumer] of [
  ['AdminGameImageForm', 'id: string,', 'gameId: string,', /shared\/api\/upload\.ts/],
  ['AdminCompanyImageForm', 'files: Array<AdminUploadFile>', 'parts: Array<AdminUploadFile>', /shared\/api\/upload\.ts/],
  ['AdminSettingsLogoForm', 'files: Array<AdminUploadFile>', 'parts: Array<AdminUploadFile>', /shared\/api\/upload\.ts/],
  ['AdminGameMetadataForm', 'name?: string,', 'name?: number,', /registry-foundation-types\.ts/],
  ['NewsCreateForm', 'title: string,', 'headline: string,', /registry-foundation-types\.ts/],
  ['AdminUploadFile', 'filename: string,', 'filename: number,', /shared\/api\/multipart\.ts/],
]) test(`multipart ${shape} mutations fail the named typed upload consumers and restoration passes`, async () => {
  const file = join(root, `server/shared/api/shapes/${shape}.ts`);
  const source = await readFile(file, 'utf8');
  assert.ok(source.includes(before));
  await assert.rejects(checkRegistryTypes([], new Map([[file, source.replace(before, after)]])), consumer);
  assert.match(await checkRegistryTypes(), /foundation modules/);
});

for (const [before, after] of [
  ['"Windows" | "Linux" | "macOS"', '"Windows" | "Linux" | "macOS" | "Other"'],
  ['"Windows" | "Linux" | "macOS"', '"Windows" | "Linux"'],
]) test(`runtime enum exhaustiveness rejects ${after} and restoration passes`, async () => {
  const file = join(root, 'server/shared/api/shapes/Platform.ts');
  const source = await readFile(file, 'utf8');
  assert.ok(source.includes(before));
  await assert.rejects(checkRegistryTypes([], new Map([[file, source.replace(before, after)]])), /runtime\.ts/);
  assert.match(await checkRegistryTypes(), /foundation modules/);
});
