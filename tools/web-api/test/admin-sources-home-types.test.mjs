// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import test from 'node:test';
import { checkRegistryTypes } from '../check-registry-types.mjs';
import { withIndependentUi } from '../check-ui.mjs';

const fixture = fileURLToPath(new URL('./fixtures/admin-sources-home-types.ts', import.meta.url));
const run = promisify(execFile);

const mutations = [
  ['shapes/LibraryFsStats.ts', 'totalSpace: DecU64', 'totalSpace: number', /source-utilization\.ts/, /components\/SourceTable\.vue\(\d+,\d+\): error TS2345:.*number.*string/],
  ['shapes/LibraryBackend.ts', '"FlatFilesystem";', '"FlatFilesystem" | "Other";', /admin-sources-home-types\.ts/, /pages\/admin\/library\/sources\/index\.vue\(\d+,\d+\): error TS2741: Property 'Other' is missing/],
  ['shapes/LibrarySourcePatch.ts', 'id: string,', 'sourceId: string,', /admin-sources-home-types\.ts/, /pages\/admin\/library\/sources\/index\.vue\(\d+,\d+\): error TS2353:.*'id' does not exist in type 'LibrarySourcePatch'/],
  ['generated/routes.ts', '"PATCH /api/v1/admin/library/sources":', '"PATCH /api/v1/admin/library/sources/{id}":', /admin-sources-home-types\.ts/, /pages\/admin\/library\/sources\/index\.vue\(\d+,\d+\): error TS2345:.*PATCH \/api\/v1\/admin\/library\/sources/],
];

function mutate(source, path, before, after) {
  assert.ok(source.includes(before), `Missing mutation target in ${path}`);
  return source.replaceAll(before, after);
}

test('admin sources and home types reject incompatible contract mutations', async () => {
  assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);
  for (const [path, before, after, diagnostic] of mutations) {
    const file = fileURLToPath(new URL(`../../../server/shared/api/${path}`, import.meta.url));
    const source = await readFile(file, 'utf8');
    await assert.rejects(checkRegistryTypes([fixture], new Map([[file, mutate(source, path, before, after)]])), diagnostic);
  }
  assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);
});

test('production admin sources Vue consumers reject incompatible contract mutations', async () => {
  await withIndependentUi(async (app) => {
    const typecheck = () => run('pnpm',
      ['exec', 'vue-tsc', '--noEmit', '--pretty', 'false', '-p', 'tsconfig.ui.json'], { cwd: app });
    await typecheck();
    for (const [path, before, after, , diagnostic] of mutations) {
      const file = join(app, 'shared/api', path);
      const source = await readFile(file, 'utf8');
      try {
        await writeFile(file, mutate(source, path, before, after));
        await assert.rejects(typecheck(), (error) => {
          assert.ok(error.code > 0);
          assert.match(`${error.stdout}\n${error.stderr}`, diagnostic);
          return true;
        });
      } finally {
        await writeFile(file, source);
      }
    }
    await typecheck();
  });
});
