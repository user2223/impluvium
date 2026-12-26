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

const fixture = fileURLToPath(new URL('./fixtures/library-types.ts', import.meta.url));
const run = promisify(execFile);

const mutations = [
  ['shapes/LibrarySourceState.ts', '| "outside"', '| "outside" | "other"', /library-types\.ts/, /composables\/library-sources\.ts\(\d+,\d+\): error TS2339: Property 'other' does not exist/],
  ['shapes/LibraryFolderUse.ts', '| "game"', '| "game" | "other"', /library-types\.ts/, /components\/Modal\/EditSource\.vue\(\d+,\d+\): error TS2339: Property 'other' does not exist/],
  ['shapes/LibrarySourcePatch.ts', 'id: string,', 'sourceId: string,', /library-types\.ts/, /components\/Modal\/EditSource\.vue\(\d+,\d+\): error TS2353:.*'id' does not exist in type 'LibrarySourcePatch'/],
  ['shapes/LibraryGameAdd.ts', 'folder: string,', 'path: string,', /library-types\.ts/, /components\/SourceImport\.vue\(\d+,\d+\): error TS2322:/],
  ['shapes/LibrarySort.ts', '"added"', '"day"', /library-types\.ts/, /pages\/admin\/library\/index\.vue\(\d+,\d+\): error TS2322:/],
  ['generated/routes.ts', '"PATCH /api/v1/admin/library/sources":', '"PATCH /api/v1/admin/library/sources/{id}":', /library-types\.ts/, /components\/Modal\/EditSource\.vue\(\d+,\d+\): error TS2345:.*PATCH \/api\/v1\/admin\/library\/sources/],
];

function mutate(source, path, before, after) {
  assert.ok(source.includes(before), `Missing mutation target in ${path}`);
  return source.replaceAll(before, after);
}

test('library types reject incompatible contract mutations', async () => {
  assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);
  for (const [path, before, after, diagnostic] of mutations) {
    const file = fileURLToPath(new URL(`../../../server/shared/api/${path}`, import.meta.url));
    const source = await readFile(file, 'utf8');
    await assert.rejects(checkRegistryTypes([fixture], new Map([[file, mutate(source, path, before, after)]])), diagnostic);
  }
  assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);
});

test('production library Vue consumers reject incompatible contract mutations', async () => {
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
