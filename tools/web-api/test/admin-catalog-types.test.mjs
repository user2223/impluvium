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
import { registryMultipart } from '../../../../server/shared/api/multipart';
import type {
  AdminCompanyResponse, AdminGameDetail, AdminImportGames, AdminImportSearchResults,
  AdminImportVersion, CompanyAction, GameType, UnimportedVersion,
} from '../../../../server/shared/api/shapes';
declare const $registryFetch: RegistryFetch;
declare function ref<T>(value: T): { value: T };
declare function adminCatalogError(title: string): (error: unknown) => never;
`;

const metadataFile = 'components/GameEditor/Metadata.vue';
const consumerCases = {
  Metadata: async () => {
    const source = await script(metadataFile);
    return `
declare const game: { value: AdminGameDetail };
declare const coreMetadataIconFileUpload: { value: FileList | undefined };
${section(source, /^const coreMetadataName = .*\nconst coreMetadataDescription = .*$/m)}
${section(source, /^const ageRatings = ref\([^]*?^\);/m)}
${section(source, /^async function coreMetadataUpdate\(\) \{[^]*?^\}/m)}
${section(source, /^async function saveAgeRatings\(\) \{[^]*?^\}/m)}
`;
  },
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
declare const gameId: string;
${section(source, /^const \{\s*body: \{ game: rawGame, unimportedVersions \},?\s*\} = [^]*?^\}?\);/m)}
`;
  },
  GameImport: async () => {
    const source = await script('pages/admin/library/import.vue');
    return `
declare const games: { value: AdminImportGames };
declare const metadataResults: { value: AdminImportSearchResults | undefined };
declare const currentlySelectedGame: { value: number };
declare const currentlySelectedMetadata: { value: number };
declare const bulkImportMode: { value: boolean };
declare const gameSearchResultsError: { value: string | undefined };
declare const importMode: { value: GameType };
declare const router: { push(path: string): void };
${section(source, /^async function importGame\(useMetadata: boolean\) \{[^]*?^\}/m)}
`;
  },
  VersionImport: async () => {
    const source = await script('pages/admin/library/[id]/import.vue');
    return `
declare const gameId: string;
declare const type: string;
declare const versions: UnimportedVersion[];
declare const currentlySelectedVersion: {value: number};
declare const importLoading: {value: boolean};
declare const importError: {value?: string};
declare const router: {push(path: string): void};
declare function t(key: string): string;
declare function failureText(error: unknown, fallback: string): string;
${section(source, /^const versionSettings = ref[^]*?^\}\);/m)}
${section(source, /^async function startImport\(\) \{[^]*?^\}/m)}
`;
  },
};

for (const [name, file, before, after, consumer] of [
  ['game DTO', join(shapes, 'AdminGameDetail.ts'), 'mName: string,', 'mName: number,', 'Metadata'],
  ['rating input enum', join(shapes, 'AdminAgeRatingInput.ts'), 'organization: AgeRatingOrganization,', 'organization: "ESRB",', 'Metadata'],
  ['company action enum', join(shapes, 'CompanyAction.ts'), '"developed" | "published"', '"developed" | "producer"', 'CompanyDetail'],
  ['game path parameters', routes, '"/api/v1/admin/game/{id}", { "id": string }, never, RequestBody<"none"', '"/api/v1/admin/game/{id}", { "gameId": string }, never, RequestBody<"none"', 'GameDetail'],
  ['game import body', join(shapes, 'AdminImportGame.ts'), 'path: string,', 'libraryPath: string,', 'GameImport'],
  ['version import body', join(shapes, 'AdminImportVersion.ts'), 'id: string,', 'gameId: string,', 'VersionImport'],
  ['metadata multipart fields', join(shapes, 'AdminGameMetadataForm.ts'), 'description?: string,', 'summary?: string,', 'Metadata'],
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
