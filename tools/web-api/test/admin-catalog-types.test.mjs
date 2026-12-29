// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkRegistryTypes } from '../check-registry-types.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const fixtures = join(root, 'tools/web-api/test/fixtures');
const shapes = join(root, 'server/shared/api/shapes');
const routes = join(root, 'server/shared/api/generated/routes.ts');

test('catalog registry calls accept their final shapes and reject invalid path, body and enum inputs', async () => {
  assert.match(await checkRegistryTypes([join(fixtures, 'admin-catalog-types.ts')]), /Strict registry check passed/);
});

async function script(file) {
  return readFile(join(root, 'server', file), 'utf8');
}

function section(source, expression) {
  const match = source.match(expression);
  assert.ok(match, `Missing consumer code for ${expression}`);
  return match[0];
}

const declarations = `
import type { RegistryFetch } from '../../../../server/shared/api/client';
import type {
  AdminCompanyResponse, AdminGame, AdminGamePatch, CompanyAction,
} from '../../../../server/shared/api/shapes';
declare const $registryFetch: RegistryFetch;
declare function ref<T>(value: T): { value: T };
declare function adminCatalogError(title: string): (error: unknown) => never;
`;

const consumerCases = {
  CompanyDetail: async () => {
    const source = await script('pages/admin/metadata/companies/[id]/index.vue');
    return `
declare const company: {value: AdminCompanyResponse['company']};
declare function removeGame(id: string): Promise<void>;
${section(source, /^function buildToggleProxy\([^]*?^\}/m)}
${section(source, /^const published = .*\nconst developed = .*$/m)}
`;
  },
  GameDetail: async () => {
    const source = await script('pages/admin/library/[id]/index.vue');
    return `
declare const params: { id: string };
declare const throwAccountLoadError: (error: unknown) => never;
declare function computed<T>(getter: () => T): { readonly value: T };
declare function shallowRef<T>(value: T): { value: T };
${section(source, /^const \{ body \} = await [^]*?^const game = .*$/m)}
${section(source, /^const entered = [^]*?^\}\);\nconst draft = .*$/m)}
${section(source, /^const changes = [^]*?^\}\);$/m)}
`;
  },
};

for (const [name, file, before, after, consumer] of [
  ['game DTO', join(shapes, 'AdminGame.ts'), 'shortDescription: string,', 'summary: string,', 'GameDetail'],
  ['change of a game', join(shapes, 'AdminGamePatch.ts'), 'released?: string | null,', 'released?: string,', 'GameDetail'],
  ['company action enum', join(shapes, 'CompanyAction.ts'), '"developed" | "published"', '"developed" | "producer"', 'CompanyDetail'],
  ['game path parameters', routes, '"/api/v1/admin/game/{id}", { "id": string }, never, RequestBody<"none"', '"/api/v1/admin/game/{id}", { "gameId": string }, never, RequestBody<"none"', 'GameDetail'],
]) test(`changing the ${name} fails the ${consumer} consumer and restoration passes`, async () => {
  const fixture = join(fixtures, `${consumer}.consumer.ts`);
  const sources = new Map([[fixture, declarations + await consumerCases[consumer]()]]);
  const original = await readFile(file, 'utf8');
  assert.ok(original.includes(before));
  assert.match(await checkRegistryTypes([fixture], sources), /Strict registry check passed/);
  sources.set(file, original.replace(before, after));
  await assert.rejects(checkRegistryTypes([fixture], sources), new RegExp(`\\b${consumer}\\.consumer\\.ts`));
  sources.delete(file);
  assert.match(await checkRegistryTypes([fixture], sources), /Strict registry check passed/);
});
