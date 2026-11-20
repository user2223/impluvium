// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { checkBoundaries, checkImportBoundary, moduleImports } from '../check-boundaries.mjs';

test('final and transition contracts cannot cross either way', () => {
  const final = 'server/shared/api/generated/routes.ts';
  const transition = 'server/shared/api/transition/generated/routes.ts';
  assert.throws(() => checkImportBoundary(final, transition), /namespace crossing/);
  assert.throws(() => checkImportBoundary(transition, final), /namespace crossing/);
  assert.throws(() => checkImportBoundary('server/shared/api/shapes/ServerInfo.ts', transition), /namespace crossing/);
  assert.throws(() => checkImportBoundary('server/composables/request.ts', transition), /namespace crossing/);
  assert.doesNotThrow(() => checkImportBoundary(final, 'server/shared/api/shapes/ServerInfo.ts'));
  assert.doesNotThrow(() => checkImportBoundary('server/composables/transition-request.ts', transition));
  assert.doesNotThrow(() => checkImportBoundary(transition, 'server/shared/api/error.ts'));
});

test('import scanning covers type, value, re-export and dynamic imports', () => {
  assert.deepEqual(moduleImports(`
    import type * as S from "../shapes";
    import { apiRoutes } from "./transition/generated/routes";
    export * from "./routes";
    export { Value } from "./value";
    import("./dynamic");
    import "./side-effect";
    // import "./comment";
  `), ['../shapes', './transition/generated/routes', './routes', './value', './dynamic', './side-effect']);
});

test('repository API imports are closed and isolated', async () => {
  assert.ok(await checkBoundaries() > 2);
});

test('a removed imported DTO file breaks import closure and restoration passes', async () => {
  const { mkdir, mkdtemp, rm, writeFile } = await import('node:fs/promises');
  const { tmpdir } = await import('node:os');
  const { join } = await import('node:path');
  const root = await mkdtemp(join(tmpdir(), 'registry-imports-'));
  const generated = join(root, 'server/shared/api/generated');
  const shapes = join(root, 'server/shared/api/shapes');
  try {
    await mkdir(generated, { recursive: true });
    await mkdir(shapes, { recursive: true });
    await writeFile(join(generated, 'routes.ts'), 'import type * as S from "../shapes";\nexport type Info = S.ServerInfo;\n');
    await writeFile(join(shapes, 'index.ts'), 'export type { ServerInfo } from "./ServerInfo";\n');
    const dto = join(shapes, 'ServerInfo.ts');
    await writeFile(dto, 'export type ServerInfo = { name: string };\n');
    await checkBoundaries(root);
    await rm(dto);
    await assert.rejects(checkBoundaries(root), /Missing imported module/);
    await writeFile(dto, 'export type ServerInfo = { name: string };\n');
    await checkBoundaries(root);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
