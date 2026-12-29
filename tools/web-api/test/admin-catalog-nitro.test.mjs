// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { networkInterfaces } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { loadServerSource } from '../../web-spa/test/server-fixture.mjs';
import { registryMultipart } from '../../../server/shared/api/multipart.ts';
import { callbackResponseType, createProgram, formatDiagnostics } from '../compiler.mjs';
import { comparisonTypes, responseComparator } from '../nitro-comparison.mjs';
import { loadRegistryWrapper } from './wrapper.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const require = createRequire(join(root, 'server/package.json'));
const h3 = require('h3');
const arktype = await import(pathToFileURL(require.resolve('arktype')).href);
const arktypeConfig = await import(pathToFileURL(require.resolve('arktype/config')).href);

const globals = {
  defineEventHandler: h3.defineEventHandler,
  createError: h3.createError,
  getRouterParam: h3.getRouterParam,
  getQuery: h3.getQuery,
  readBody: h3.readBody,
  readMultipartFormData: h3.readMultipartFormData,
  setResponseStatus: h3.setResponseStatus,
};
const arktypeHelpers = await loadServerSource('server/server/arktype.ts', {
  arktype, 'arktype/config': arktypeConfig,
}, globals);

async function serve(routes, mocks, run) {
  const app = h3.createApp();
  const router = h3.createRouter({ preemptive: true });
  for (const [method, url, path] of routes) {
    const { default: handler } = await loadServerSource(`server/server/api/v1/admin/${path}.ts`, {
      '~/server/internal/acls': { allowSystemACL: async () => true },
      '~/server/arktype': arktypeHelpers,
      arktype,
      ...mocks,
    }, globals);
    router.add(url, handler, method);
  }
  app.use(router.handler);
  const server = createServer(h3.toNodeListener(app));
  const loopback = Object.values(networkInterfaces()).flat().find((entry) =>
    entry?.internal && entry.family === 'IPv4')?.address;
  assert.ok(loopback);
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, loopback, resolve);
  });
  const nativeFetch = globalThis.fetch;
  const origin = `http://${loopback}:${server.address().port}`;
  const responses = [];
  try {
    globalThis.fetch = async (url, options) => {
      const response = await nativeFetch(new URL(url, origin), options);
      responses.push(response.clone());
      return response;
    };
    const { $registryFetch } = await loadRegistryWrapper();
    await run($registryFetch, responses);
  } finally {
    globalThis.fetch = nativeFetch;
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  }
}

const images = { mBannerObjectId: 'banner', mCoverObjectId: 'cover', mImageLibraryObjectIds: ['banner', 'cover'] };
const created = new Date('2025-01-01T00:00:00.000Z');
const game = {
  ...images, id: 'sample', metadataSource: 'Manual', metadataId: 'sample', type: 'Game',
  created, mReleased: created, mName: 'Sample', mShortDescription: '', mDescription: '',
  featured: false, mIconObjectId: 'icon', mImageCarouselObjectIds: [], libraryId: 'sample-library', libraryPath: 'sample-game',
};
const gameWire = { ...game, created: created.toISOString(), mReleased: created.toISOString() };

async function uploads(events) {
  class ObjectTransactionalHandler {
    new() {
      return [
        (bytes) => { events.push(['file', bytes.toString()]); return 'new-image'; },
        async () => { events.push(['pull']); },
        () => { events.push(['dump']); },
      ];
    }
  }
  return loadServerSource('server/server/internal/utils/handlefileupload.ts', {
    '../objects/transactional': { ObjectTransactionalHandler },
  }, globals);
}

async function emptyResponse(answer, response) {
  assert.equal(answer.status, 204);
  assert.equal(answer.kind, 'empty');
  assert.equal(Object.hasOwn(answer, 'body'), false);
  assert.equal(response.status, 204);
  assert.equal(await response.text(), '');
}

test('upload image returns the updated game on 200 and discards the staged upload on 204', async () => {
  let result = { ...game, mImageLibraryObjectIds: [...images.mImageLibraryObjectIds, 'new-image'] };
  const events = [];
  await serve([['post', '/api/v1/admin/game/image', 'game/image/index.post']], {
    '~/server/internal/db/database': { game: {
      count: async ({ where }) => { assert.equal(where.id, game.id); return 1; },
      updateManyAndReturn: async () => result ? [result] : [],
    } },
    '~/server/internal/utils/handlefileupload': await uploads(events),
  }, async (fetch, responses) => {
    const key = 'POST /api/v1/admin/game/image';
    const body = registryMultipart(key, { id: game.id, files: [{ filename: 'image.png', content: new Blob(['image']) }] });
    const uploaded = await fetch(key, { body });
    assert.equal(uploaded.status, 200);
    assert.deepEqual(uploaded.body, { ...gameWire, mImageLibraryObjectIds: result.mImageLibraryObjectIds });
    assert.deepEqual(events, [['file', 'image'], ['pull']]);
    result = undefined;
    await emptyResponse(await fetch(key, { body }), responses.at(-1));
    assert.deepEqual(events.slice(2), [['file', 'image'], ['dump']]);
  });
});

for (const [method, url, path, key, body] of [
  ['delete', '/api/v1/admin/company/:id', 'company/[id]/index.delete', 'DELETE /api/v1/admin/company/{id}'],
  ['delete', '/api/v1/admin/company/:id/game', 'company/[id]/game.delete', 'DELETE /api/v1/admin/company/{id}/game', { id: game.id }],
  ['patch', '/api/v1/admin/company/:id/game', 'company/[id]/game.patch', 'PATCH /api/v1/admin/company/{id}/game', { id: game.id, action: 'developed', enabled: true }],
  ['patch', '/api/v1/admin/game/:id/tags', 'game/[id]/tags.patch', 'PATCH /api/v1/admin/game/{id}/tags', { tags: [] }],
  ['delete', '/api/v1/admin/tags/:id', 'tags/[id]/index.delete', 'DELETE /api/v1/admin/tags/{id}'],
]) test(`${key} sends a bodyless 204 through H3`, async () => {
  const counted = { deleteMany: async () => ({ count: 1 }) };
  await serve([[method, url, path]], {
    '~/server/internal/db/database': {
      company: counted, gameTag: counted,
      game: { findUnique: async () => ({ id: game.id, tags: [] }), update: async () => {} },
    },
  }, async (fetch, responses) => {
    const options = { params: { id: game.id }, ...(body ? { body } : {}) };
    await emptyResponse(await fetch(key, options), responses[0]);
  });
});

test('mass import filters absent and empty version lists before answering', async () => {
  const version = { type: 'local', name: 'next', identifier: 'next' };
  await serve([['get', '/api/v1/admin/import/massversion', 'import/massversion/index.get']], {
    '~/server/internal/db/database': { game: {
      findMany: async () => ['present', 'empty', 'absent'].map((id) =>
        ({ ...game, id, libraryPath: id, versions: [], unimportedGameVersions: [] })),
    } },
    '~/server/internal/library': {
      libraryManager: {
        fetchUnimportedGameVersions: async (_, path) => ({ present: [version], empty: [] })[path],
      },
    },
  }, async (fetch) => {
    const mass = await fetch('GET /api/v1/admin/import/massversion');
    assert.deepEqual(mass.body, [{ id: 'present', name: game.mName, icon: game.mIconObjectId, versions: [version] }]);
  });
});

test('catalog Nitro projections match the registry DTOs in both directions', () => {
  const paths = [
    ['GET /api/v1/admin/import/massversion', 'import/massversion/index.get'],
  ];
  const probe = join(root, 'server/server/admin-catalog-contract-probe.ts');
  const source = [
    'import type { RegistryRouteMap } from "../shared/api/generated/routes";',
    comparisonTypes,
    ...paths.map(([key], i) => `type Expected${i} = RegistryRouteMap[${JSON.stringify(key)}]["answers"]["body"];`),
  ].join('\n');
  const { ts, program, checker } = createProgram(root, new Map([[probe, source]]));
  const probeFile = program.getSourceFile(probe);
  assert.ok(probeFile);
  const diagnostics = program.getSemanticDiagnostics(probeFile);
  assert.equal(diagnostics.length, 0, formatDiagnostics(ts, diagnostics));
  const aliases = new Map(probeFile.statements.filter(ts.isTypeAliasDeclaration)
    .map((node) => [node.name.text, checker.getTypeAtLocation(node)]));
  const compare = responseComparator(ts, checker, aliases);
  for (const [i, [key, path]] of paths.entries()) {
    const handler = program.getSourceFile(join(root, `server/server/api/v1/admin/${path}.ts`));
    assert.ok(handler, path);
    const observed = callbackResponseType(ts, checker, handler);
    assert.deepEqual(compare(aliases.get(`Expected${i}`), observed), [], key);
  }
});
