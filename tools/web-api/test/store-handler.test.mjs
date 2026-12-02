// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

const root = new URL('../../../', import.meta.url);
const sizeModules = [
  'server/shared/api/dec64.ts',
  'server/server/internal/library/manifest/versions.ts',
  'server/server/internal/gamesize/public.ts',
];
const gameHandler = 'server/server/api/v1/games/[id]/index.get.ts';
const depotHandler = 'server/server/api/v1/admin/depot/upload.post.ts';
const downloadModule = 'server/server/internal/library/manifest/index.ts';

async function isolatedHandler(file, dependencies, modules = [], result = '') {
  // Run the production callback with database and H3 doubles.
  const sources = await Promise.all([...modules, file].map(async (name) => {
    const source = await readFile(new URL(name, root), 'utf8');
    return stripTypeScriptTypes(source)
      .replace(/^import\b[\s\S]*?;\r?\n/gm, '')
      .replace(/^export default /m, 'return ')
      .replace(/^export /gm, '');
  }));
  return new Function(...Object.keys(dependencies), '"use strict";\n' + sources.join('\n') + '\n' + result)(
    ...Object.values(dependencies),
  );
}

async function publicGameHandler(db, transaction = callback => callback(db), cache = new Map()) {
  return isolatedHandler(gameHandler, {
    createHash,
    prisma: {
      ...db,
      $transaction(callback, options) {
        assert.equal(options.isolationLevel, 'RepeatableRead');
        return transaction(callback);
      },
    },
    aclManager: { getUserACL: async () => ({ id: 'user', admin: false }) },
    cacheHandler: {
      createCache(name) {
        assert.equal(name, 'publicGameSizes');
        return cache;
      },
    },
    getAgeRestrictionFilter: async () => undefined,
    getRouterParam: () => 'game',
    defineEventHandler: callback => callback,
  }, sizeModules);
}

test('the public game handler serializes empty and large review aggregates from an exact SQL sum', async () => {
  let result;
  const handle = await publicGameHandler({
    game: { findUnique: async () => ({ id: 'game', versions: [] }) },
    async $queryRaw(parts, id) {
      const query = parts.join('?');
      assert.match(query, /AVG\("mReviewRating"\) AS average/);
      assert.match(query, /SUM\("mReviewCount"::numeric\)::text AS count/);
      assert.match(query, /FROM "GameRating"\s+WHERE "gameId" = \?/);
      assert.equal(id, 'game');
      return [result];
    },
  });
  for (const [average, count] of [[null, null], [0.5, '9007199254740993']]) {
    result = { average, count };
    assert.deepEqual(await Response.json(await handle({})).json(), {
      game: { id: 'game' },
      rating: { _avg: { mReviewRating: average }, _sum: { mReviewCount: count } },
      sizes: [],
      platforms: [],
    });
  }
});

test('the public game handler reads either manifest representation and caches sizes until versions change', async () => {
  const manifest = '{"chunks":{"length":{"files":[{"filename":"game","length":9007199254740993}]}}}';
  const version = (versionId, versionIndex) => ({
    versionId, versionIndex, delta: false, fileList: ['game'], negativeFileList: [], launches: [], setups: [],
  });
  // Model the JSONB text projection. The test double asserts that production
  // uses the operator that handles both the scalar and object database values.
  const stored = new Map([
    ['string', JSON.stringify(manifest)],
    ['object', manifest],
  ]);
  let versions = [version('string', 1), version('object', 0)];
  let manifestQueries = 0;
  const handle = await publicGameHandler({
    game: { findUnique: async () => ({ id: 'game', versions }) },
    async $queryRaw(parts, id) {
      assert.equal(id, 'game');
      const query = parts.join('?');
      if (query.includes('"GameRating"')) return [{ average: null, count: null }];
      assert.match(query, /"dropletManifest" #>> '\{\}' AS manifest/);
      assert.doesNotMatch(query, /jsonb_typeof\("dropletManifest"\)/);
      manifestQueries++;
      return versions.map(row => {
        const value = stored.get(row.versionId);
        return { ...row, manifest: value.startsWith('"') ? JSON.parse(value) : value };
      });
    },
  });
  const expected = versionId => ({
    versionId, installSize: '9007199254740993', downloadSize: '9007199254740993',
  });
  assert.deepEqual((await handle({})).sizes, [expected('string'), expected('object')]);
  assert.deepEqual((await handle({})).sizes, [expected('string'), expected('object')]);
  assert.equal(manifestQueries, 1);
  versions = [version('object', 1), version('string', 0)];
  assert.deepEqual((await handle({})).sizes, [expected('object'), expected('string')]);
  assert.equal(manifestQueries, 2);
  stored.set('replacement', manifest);
  versions = [version('object', 1), version('replacement', 0)];
  assert.deepEqual((await handle({})).sizes, [expected('object'), expected('replacement')]);
  assert.equal(manifestQueries, 3);
});

function manifestVersion(versionId, versionIndex, length, delta = false) {
  return {
    versionId, versionIndex, delta,
    fileList: [versionId], negativeFileList: [], launches: [], setups: [],
    manifest: `{"chunks":{"length":{"files":[{"filename":"${versionId}","length":${length}}]}}}`,
  };
}

async function storeAndDownload(currentVersions) {
  const storeCache = new Map();
  const downloadCache = new Map();
  let bodyReads = 0;
  const ordered = (orderBy) => currentVersions().slice().sort((left, right) => {
    const order = right.versionIndex - left.versionIndex;
    return order || (orderBy?.some((field) => field.versionId === 'asc')
      ? left.versionId.localeCompare(right.versionId)
      : 0);
  });
  const db = {
    game: { findUnique: async ({ include }) => ({
      id: 'game', versions: ordered(include.versions.orderBy),
    }) },
    gameVersion: {
      async findMany({ where, orderBy }) {
        if (orderBy) {
          assert.ok(where.game.versions.some.versionId.in.every(
            id => currentVersions().some(row => row.versionId === id),
          ));
          return ordered(orderBy).map(row => ({ ...row, gameId: 'game' }));
        }
        bodyReads++;
        // A lookup by ID need not return the rows in chain order.
        return currentVersions().filter(row => where.versionId.in.includes(row.versionId))
          .map(row => ({ ...row, dropletManifest: row.manifest }));
      },
    },
    async $queryRaw(parts) {
      return parts.join('?').includes('"GameRating"')
        ? [{ average: null, count: null }]
        : currentVersions();
    },
  };
  const store = await publicGameHandler(db, undefined, storeCache);
  const download = await isolatedHandler(downloadModule, {
    createHash,
    prisma: { async $transaction(callback, options) {
      assert.equal(options.isolationLevel, 'RepeatableRead');
      return callback(db);
    } },
    cacheHandler: { createCache: () => downloadCache },
  }, [sizeModules[1], 'server/server/internal/library/manifest/utils.ts'],
  'return createDownloadManifestDetails;');
  return { store, download, storeCache, downloadCache, bodyReads: () => bodyReads };
}

test('store and download use the same cache key and base across a delta reorder', async () => {
  const delta = manifestVersion('delta', 2, '1', true);
  const small = manifestVersion('small', 1, '10');
  const large = manifestVersion('large', 0, '100');
  let versions = [delta, small, large];
  const { store, download, storeCache, downloadCache, bodyReads } = await storeAndDownload(() => versions);

  for (const expected of ['11', '101']) {
    const { sizes } = await store({});
    assert.equal(sizes[0].installSize, expected);
    assert.equal((await download('delta')).installSize, Number(expected));
    const key = [...storeCache.entries()].findLast(([, entry]) =>
      entry.size.versionId === 'delta')[0];
    assert.equal(downloadCache.get(key).installSize, Number(expected));
    const reads = bodyReads();
    assert.equal((await download('delta')).installSize, Number(expected));
    assert.equal(bodyReads(), reads);
    versions = [delta, { ...large, versionIndex: 1 }, { ...small, versionIndex: 0 }];
  }
  assert.equal(downloadCache.size, 2);
});

test('a tied base index uses the lower ID in both store and download', async () => {
  const delta = manifestVersion('delta', 2, '1', true);
  const small = manifestVersion('a-base', 1, '10');
  const large = manifestVersion('z-base', 1, '100');
  const { store, download } = await storeAndDownload(() => [delta, large, small]);
  assert.equal((await store({})).sizes[0].installSize, '11');
  const result = await download('delta', undefined, true);
  assert.equal(result.installSize, 11);
  assert.deepEqual(Object.keys(result.manifests), ['a-base', 'delta']);
});

test('incremental download cache tracks a reordered previous chain even when the target chain is unchanged', async () => {
  const previous = manifestVersion('previous', 5, '2', true);
  const previousBase = manifestVersion('previous-base', 4, '100');
  const target = manifestVersion('target', 2, '1', true);
  const targetBase = manifestVersion('target-base', 1, '10');
  let versions = [previous, previousBase, target, targetBase];
  const { download, downloadCache, bodyReads } = await storeAndDownload(() => versions);
  const before = await download('target', 'previous');
  assert.equal(before.downloadSize, 11);
  const reads = bodyReads();
  assert.equal((await download('target', 'previous')).downloadSize, 11);
  assert.equal(bodyReads(), reads);
  // The reordered previous version now contains the target and its base.
  versions = [previous, target, targetBase, { ...previousBase, versionIndex: 0 }];
  assert.equal((await download('target', 'previous')).downloadSize, 0);
  assert.ok(bodyReads() > reads);
  assert.equal(downloadCache.size, 4);
});

test('the public handler normalizes integral JSON file lengths before checking u64 bounds', async () => {
  const cases = [
    ['1.0', '1'],
    ['1e0', '1'],
    ['7.0', '7'],
    ['7e0', '7'],
    ['0.007e+3', '7'],
    ['700.0e-2', '7'],
    ['9007199254740993.0', '9007199254740993'],
    ['90071992547409930e-1', '9007199254740993'],
    ['18446744073709551615.0', '18446744073709551615'],
    ['18446744073709551616.0', null],
    ['7.1', null],
    ['-1', null],
    ['1e100000000000000000000', null],
    ['1e-100000000000000000000', null],
  ];
  const versions = cases.map(([value], index) => manifestVersion(`version-${index}`, -index, value));
  const handle = await publicGameHandler({
    game: { findUnique: async () => ({ id: 'game', versions }) },
    async $queryRaw(parts) {
      return parts.join('?').includes('"GameRating"') ? [{ average: null, count: null }] : versions;
    },
  });
  assert.deepEqual((await handle({})).sizes, cases.map(([, bytes], index) =>
    bytes === null ? null : { versionId: `version-${index}`, installSize: bytes, downloadSize: bytes }));
});

test('a concurrent version reorder cannot mix the original order with the new delta base', async () => {
  const delta = manifestVersion('delta', 2, '1', true);
  const small = manifestVersion('small', 1, '10');
  const large = manifestVersion('large', 0, '100');
  let versions = [delta, small, large];
  const reordered = [delta, { ...large, versionIndex: 1 }, { ...small, versionIndex: 0 }];
  const read = snapshot => ({
    game: { findUnique: async () => ({ id: 'game', versions: snapshot() }) },
    async $queryRaw(parts) {
      if (parts.join('?').includes('"GameRating"')) return [{ average: null, count: null }];
      versions = reordered;
      return snapshot();
    },
  });
  const handle = await publicGameHandler(read(() => versions), (callback) => {
    const snapshot = versions;
    return callback(read(() => snapshot));
  });
  for (const expected of [
    [['delta', '11'], ['small', '10'], ['large', '100']],
    [['delta', '101'], ['large', '100'], ['small', '10']],
  ]) {
    assert.deepEqual((await handle({})).sizes.map(row => [row.versionId, row.installSize]), expected);
  }
});

test('depot upload persists the manifest from raw JSON even when H3 validation sees a rounded number', async () => {
  const manifest = (await readFile(new URL('fixtures/depot-manifest.json', import.meta.url), 'utf8')).trim();
  const body = '{"gameId":"game","versionName":"Version","fileList":["game"],"manifest":' + manifest + '}';
  const schema = { array: () => schema, configure: () => schema };
  const handle = await isolatedHandler(depotHandler, {
    type: () => schema,
    throwingArktype: undefined,
    defineEventHandler: callback => callback,
    aclManager: { allowSystemACL: async () => true },
    readDropValidatedBody: async () => {
      const parsed = JSON.parse(body);
      assert.equal(parsed.manifest.size, 9007199254740992);
      assert.equal(parsed.manifest.chunks.length.files[0].length, 9007199254740992);
      return parsed;
    },
    readRawBody: async () => body,
    prisma: {
      async $queryRaw(parts, rawBody) {
        assert.match(parts.join('?'), /SELECT \(\?::jsonb -> 'manifest'\)::text AS manifest/);
        assert.equal(rawBody, body);
        return [{ manifest }];
      },
      unimportedGameVersion: {
        async create({ data }) {
          assert.deepEqual(data, {
            game: { connect: { id: 'game' } }, versionName: 'Version', manifest, fileList: ['game'],
          });
          return { id: 'version' };
        },
      },
    },
  });
  assert.deepEqual(await handle({}), { id: 'version' });
});
