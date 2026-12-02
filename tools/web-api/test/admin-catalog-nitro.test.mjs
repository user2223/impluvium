// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import { networkInterfaces } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { loadServerSource } from '../../web-spa/test/server-fixture.mjs';
import { registryMultipart } from '../../../server/shared/api/multipart.ts';
import * as versionSize from '../../../server/server/internal/admin-catalog/version-size.ts';
import { createProgram, formatDiagnostics } from '../transition/compiler.mjs';
import { callbackResponseType } from '../transition/generate.mjs';
import { comparisonTypes, responseComparator } from '../transition/nitro-comparison.mjs';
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

async function metadataEditorMethod(name, bindings) {
  const source = await readFile(join(root, 'server/components/GameEditor/Metadata.vue'), 'utf8');
  const definition = source.match(new RegExp(`^async function ${name}\\([^]*?^\\}`, 'm'))?.[0];
  assert.ok(definition, name);
  return new Function(...Object.keys(bindings),
    `${stripTypeScriptTypes(definition)}\nreturn ${name};`)(...Object.values(bindings));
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

test('delete image returns its projection on 200 and a bodyless 204 without an updated game', async () => {
  const updated = { ...images, mBannerObjectId: 'cover', mImageLibraryObjectIds: ['cover'] };
  let exists = true;
  await serve([['delete', '/api/v1/admin/game/image', 'game/image/index.delete']], {
    '~/server/internal/objects': { deleteAsSystem: async (id) => assert.equal(id, 'banner') },
    '~/server/internal/db/database': { game: {
      findUnique: async () => structuredClone(images),
      updateManyAndReturn: async ({ data }) => {
        assert.deepEqual(data, updated);
        return exists ? [updated] : [];
      },
    } },
  }, async (fetch, responses) => {
    const key = 'DELETE /api/v1/admin/game/image';
    const options = { body: { gameId: game.id, imageId: 'banner' } };
    const removed = await fetch(key, options);
    assert.equal(removed.status, 200);
    assert.deepEqual(removed.body, updated);
    exists = false;
    const editorGame = { value: { id: game.id, ...structuredClone(images) } };
    const notices = [];
    let empty;
    const deleteImage = await metadataEditorMethod('deleteImage', {
      $registryFetch: async (...args) => (empty = await fetch(...args)),
      createModal: (kind, notice) => notices.push([kind, notice]),
      ModalType: { Notification: 'notification' },
      t: (message) => message,
      failureText: (_, fallback) => fallback,
      game: editorGame,
    });
    await deleteImage('banner');
    await emptyResponse(empty, responses.at(-1));
    assert.deepEqual(notices, [['notification', {
      title: 'errors.game.deleteImage.title',
      description: 'errors.game.deleteImage.description',
      buttonText: 'common.close',
    }]]);
    assert.deepEqual(editorGame.value, { id: game.id, ...images });
  });
});

test('editor metadata uses the named icon file and preserves multipart text through the handler', async () => {
  const events = [];
  await serve([['post', '/api/v1/admin/game/:id/metadata', 'game/[id]/metadata.post']], {
    '~/server/internal/db/database': { game: {
      updateManyAndReturn: async ({ where, data }) => {
        assert.equal(where.id, game.id);
        assert.deepEqual(data, { mName: 'Edited', mShortDescription: '', mIconObjectId: 'new-image' });
        return [{ ...game, ...data }];
      },
    } },
    '~/server/internal/utils/handlefileupload': await uploads(events),
  }, async (fetch) => {
    const icon = new File(['icon bytes'], 'icon.png', { type: 'image/png' });
    const coreMetadataUpdate = await metadataEditorMethod('coreMetadataUpdate', {
      $registryFetch: async (key, options) => {
        assert.equal(key, 'POST /api/v1/admin/game/{id}/metadata');
        const { body } = options;
        assert.deepEqual(Array.from(body.keys()).sort(), ['description', 'icon', 'name']);
        const part = body.get('icon');
        assert.ok(part instanceof File);
        assert.equal(part.name, icon.name);
        assert.equal(await part.text(), 'icon bytes');
        const response = await fetch(key, options);
        assert.equal(response.status, 200);
        return response;
      },
      registryMultipart,
      coreMetadataIconFileUpload: { value: { item: () => icon } },
      coreMetadataName: { value: 'Edited' },
      coreMetadataDescription: { value: '' },
      game: { value: { id: game.id } },
    });
    assert.deepEqual(await coreMetadataUpdate(), { ...gameWire, mName: 'Edited', mIconObjectId: 'new-image' });
    assert.deepEqual(events, [['file', 'icon bytes'], ['pull']]);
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

test('admin game detail carries exact bytes, nullable client sizes and optional unimported versions', async () => {
  const deepManifest = '{"size":17,"chunks":{},"extra":' +
    '['.repeat(20_000) + '0' + ']'.repeat(20_000) + '}';
  const cases = [
    {
      versionId: 'base',
      dropletManifest: '{"size":18446744073709551615,"chunks":{"chunk":{"files":[{"filename":"game","length":9007199254740993}]}}}',
      diskSize: '18446744073709551615',
      clientSize: { versionId: 'base', installSize: '9007199254740993', downloadSize: '9007199254740993' },
    },
    { versionId: 'broken', dropletManifest: '{', diskSize: null, clientSize: null },
    { versionId: 'deep', dropletManifest: deepManifest, diskSize: null, clientSize: null },
    { versionId: 'no-chunks', dropletManifest: '{"size":17}', diskSize: '17', clientSize: null },
    {
      versionId: 'no-size',
      dropletManifest: '{"chunks":{"chunk":{"files":[{"filename":"game","length":7}]}}}',
      diskSize: null,
      clientSize: { versionId: 'no-size', installSize: '7', downloadSize: '7' },
    },
  ];
  const versions = cases.map(({ versionId, dropletManifest }, versionIndex) => ({
    gameId: game.id, versionId, displayName: versionId, versionPath: null,
    delta: false, versionIndex, onlySetup: false, fileList: ['game'], negativeFileList: [],
    created, launches: [], setups: [],
    dropletManifest,
  }));
  let available;
  let plannerAvailable = true;
  const prisma = {
    game: { findUnique: async () => ({ ...game, versions, tags: [], ageRatings: [] }) },
    gameVersion: {
      findUnique: async ({ where }) => plannerAvailable
        ? versions.find(({ versionId }) => versionId === where.versionId)
        : null,
      findMany: async ({ where }) => {
        if (!plannerAvailable) return [];
        const ids = where.versionId?.in;
        return ids
          ? versions.filter(({ versionId }) => ids.includes(versionId))
          : versions.toSorted((a, b) => b.versionIndex - a.versionIndex || a.versionId.localeCompare(b.versionId));
      },
    },
    $transaction: async (callback) => callback(prisma),
  };
  const manifestUtils = await loadServerSource('server/server/internal/library/manifest/utils.ts', {});
  const manifestVersions = await loadServerSource('server/server/internal/library/manifest/versions.ts', {
    'node:crypto': await import('node:crypto'),
  });
  const planner = await loadServerSource('server/server/internal/library/manifest/index.ts', {
    '../../cache': { createCache: () => ({ has: async () => false, get: async () => null, set: async () => {} }) },
    '../../db/database': prisma,
    './utils': manifestUtils,
    './versions': manifestVersions,
  }, globals);
  await serve([['get', '/api/v1/admin/game/:id', 'game/[id]/index.get']], {
    '~/server/internal/admin-catalog/version-size': versionSize,
    '~/server/internal/db/database': prisma,
    '~/server/internal/library/manifest': planner,
    '~/server/internal/library': { fetchUnimportedGameVersions: async () => available },
  }, async (fetch) => {
    const key = 'GET /api/v1/admin/game/{id}';
    const options = { params: { id: game.id } };
    const { body: first } = await fetch(key, options);
    assert.equal(Object.hasOwn(first, 'unimportedVersions'), false);
    assert.deepEqual(first.game, {
      ...gameWire, tags: [], ageRatings: [],
      versions: versions.map(({ dropletManifest: _manifest, ...fields }, index) => ({
        ...fields, created: created.toISOString(),
        diskSize: cases[index].diskSize, clientSize: cases[index].clientSize,
      })),
    });
    plannerAvailable = false;
    available = [];
    const { body: second } = await fetch(key, options);
    assert.deepEqual(second.unimportedVersions, []);
    assert.equal(second.game.versions[0].clientSize, null);
    assert.equal(second.game.versions[0].diskSize, '18446744073709551615');
  });
});

test('catalog list and game imports project each library to its registry identity', async () => {
  const library = { id: game.libraryId, name: 'Sample library', backend: 'Filesystem' };
  const source = { ...library, working: true, options: { path: 'example' }, fsStats: { freeSpace: 2, totalSpace: 3 } };
  const calls = [];
  await serve([
    ['get', '/api/v1/admin/library', 'library/index.get'],
    ['get', '/api/v1/admin/import/game', 'import/game/index.get'],
  ], {
    deepmerge: require('deepmerge'),
    '~/server/internal/db/database': { game: { count: async () => 1 } },
    '~/server/internal/library': {
      fetchUnimportedGames: async () => ({ [library.id]: ['new'], removed: ['stale'] }),
      fetchLibraries: async () => [source],
      fetchGamesWithStatus: async (args) => {
        calls.push(args);
        return [{ game: { ...game, library: source, versions: [], unimportedGameVersions: [] }, status: 'offline' }];
      },
    },
  }, async (fetch) => {
    const list = await fetch('GET /api/v1/admin/library', { query: { skip: '3', limit: '4', sort: 'name', order: 'asc' } });
    assert.deepEqual(calls, [{ skip: 3, take: 4, orderBy: { mName: 'asc' } }]);
    assert.deepEqual(list.body, { results: [{
      game: { ...gameWire, library, versions: [], unimportedGameVersions: [] }, status: 'offline',
    }], count: 1 });
    const imports = await fetch('GET /api/v1/admin/import/game');
    assert.deepEqual(imports.body, { unimportedGames: [{ game: 'new', library }] });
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
    ['GET /api/v1/admin/game/{id}', 'game/[id]/index.get'],
    ['GET /api/v1/admin/library', 'library/index.get'],
    ['GET /api/v1/admin/import/game', 'import/game/index.get'],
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
