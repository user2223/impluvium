// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { publicGameSizes } from '../../../server/server/internal/gamesize/public.ts';
import { formatByteSize, formatCount } from '../../../server/shared/api/numbers.ts';
import { loadRegistryWrapper } from './wrapper.mjs';

const base = {
  versionId: 'base',
  versionIndex: 0,
  delta: false,
  fileList: ['kept', 'replaced', 'removed'],
  negativeFileList: [],
  manifest: '{"chunks":{"main":{"files":[{"filename":"kept","length":9007199254740993},{"filename":"replaced","length":11},{"filename":"removed","length":5}]}}}',
};
const game = {
  id: 'game', metadataSource: 'Manual', metadataId: 'game', type: 'Game',
  created: '2026-01-01T00:00:00.000Z', mReleased: '2026-01-01T00:00:00.000Z',
  mName: 'Sample', mShortDescription: '', mDescription: '', featured: false,
  mIconObjectId: '', mBannerObjectId: '', mCoverObjectId: '',
  mImageCarouselObjectIds: [], mImageLibraryObjectIds: [],
  libraryId: 'library', libraryPath: 'sample',
};

test('public sizes preserve manifest integer tokens and account for whole download chunks', () => {
  const delta = {
    versionId: 'delta',
    versionIndex: 1,
    delta: true,
    fileList: ['replaced'],
    negativeFileList: ['removed'],
    manifest: '{"chunks":{"update":{"files":[{"filename":"replaced","length":6},{"filename":"extra","length":7}]}}}',
  };
  assert.deepEqual([...publicGameSizes([delta, base]).values()], [
    { versionId: 'delta', installSize: '9007199254740999', downloadSize: '9007199254741022' },
    { versionId: 'base', installSize: '9007199254741009', downloadSize: '9007199254741009' },
  ]);
});

test('failed public size calculations are null and a valid empty install has zero sizes', () => {
  const greatest = { ...base, manifest: '{"chunks":{"main":{"files":[{"filename":"kept","length":18446744073709551615}]}}}' };
  const overflow = { ...base, manifest: '{"chunks":{"main":{"files":[{"filename":"kept","length":18446744073709551616}]}}}' };
  const empty = { ...base, fileList: [], manifest: null };
  assert.deepEqual(publicGameSizes([greatest]).get('base'), {
    versionId: 'base',
    installSize: '18446744073709551615',
    downloadSize: '18446744073709551615',
  });
  for (const version of [{ ...base, manifest: null }, { ...base, delta: true }, overflow]) {
    assert.equal(publicGameSizes([version]).get('base'), null);
  }
  assert.deepEqual(publicGameSizes([empty]).get('base'), {
    versionId: 'base', installSize: '0', downloadSize: '0',
  });
});

async function withRegistryFetch(dispatch, run) {
  const nativeFetch = globalThis.fetch;
  globalThis.fetch = (url, options) => dispatch(new Request(new URL(url, 'http://192.0.2.1'), options));
  try {
    const { $registryFetch } = await loadRegistryWrapper();
    await run($registryFetch);
  } finally {
    globalThis.fetch = nativeFetch;
  }
}

test('public game null sizes and review counts retain their presentation after registry decoding', async () => {
  const size = publicGameSizes([base]).get('base');
  for (const [count, expected] of [
    [null, '0'],
    ['9007199254740993', '9,007,199,254,740,993'],
    ['18446744073709551615', '18,446,744,073,709,551,615'],
  ]) {
    const gameDetail = {
      game: { ...game, developers: [], publishers: [], tags: [], ageRatings: [], playtime: [] },
      rating: { _avg: { mReviewRating: null }, _sum: { mReviewCount: count } },
      sizes: [null, size],
      platforms: [],
    };
    await withRegistryFetch((request) => {
      assert.equal(new URL(request.url).pathname, '/api/v1/games/game');
      return Response.json(gameDetail);
    }, async (fetch) => {
      const answer = await fetch('GET /api/v1/games/{id}', { params: { id: 'game' } });
      assert.equal(answer.status, 200);
      assert.deepEqual(answer.body, gameDetail);
      const available = answer.body.sizes.filter((entry) => entry !== null);
      assert.deepEqual(available.map((entry) => formatByteSize(entry.installSize)), ['8.00 PiB']);
      assert.equal(formatCount(answer.body.rating._sum.mReviewCount ?? '0', 'en-US'), expected);
    });
  }
});

test('collection mutations encode the collection path and game body independently and retain JSON objects', async () => {
  const collectionId = 'my collection/ü';
  const gameId = game.id;
  const observed = [];
  const collection = { id: collectionId, name: 'Sample', isDefault: false, userId: 'user', entries: [] };
  const entry = { collectionId, gameId, game };
  const replies = [collection, entry, {}, {}, {}, { success: true }];
  await withRegistryFetch(async (request) => {
    const body = request.body === null ? undefined : await request.json();
    observed.push([request.method, new URL(request.url).pathname, body]);
    assert.equal(request.headers.get('Content-Type'), body === undefined ? null : 'application/json');
    return Response.json(replies[observed.length - 1]);
  }, async (fetch) => {
    const params = { id: collectionId };
    const body = { id: gameId };
    const mutations = [
      ['POST /api/v1/collection', { body: { name: 'Sample' } }],
      ['POST /api/v1/collection/{id}/entry', { params, body }],
      ['DELETE /api/v1/collection/{id}/entry', { params, body }],
      ['POST /api/v1/collection/default/entry', { body }],
      ['DELETE /api/v1/collection/default/entry', { body }],
      ['DELETE /api/v1/collection/{id}', { params }],
    ];
    for (const [index, [key, options]] of mutations.entries()) {
      const answer = await fetch(key, options);
      assert.equal(answer.status, 200);
      assert.equal(answer.kind, 'json');
      assert.deepEqual(answer.body, replies[index]);
    }
  });
  assert.deepEqual(observed, [
    ['POST', '/api/v1/collection', { name: 'Sample' }],
    ['POST', '/api/v1/collection/my%20collection%2F%C3%BC/entry', { id: gameId }],
    ['DELETE', '/api/v1/collection/my%20collection%2F%C3%BC/entry', { id: gameId }],
    ['POST', '/api/v1/collection/default/entry', { id: gameId }],
    ['DELETE', '/api/v1/collection/default/entry', { id: gameId }],
    ['DELETE', '/api/v1/collection/my%20collection%2F%C3%BC', undefined],
  ]);
});

test('store paging retains string pagination, CSV fields and the results/count envelope', async () => {
  const query = {
    skip: '50', take: '50', tags: 'action,adventure & ü', platform: 'Windows,Linux',
    company: 'company', companyActions: 'published,developed', sort: 'recent', order: 'desc',
  };
  const page = { results: [], count: 42 };
  await withRegistryFetch((request) => {
    const url = new URL(request.url);
    assert.equal(request.method, 'GET');
    assert.equal(url.pathname, '/api/v1/store');
    assert.deepEqual([...url.searchParams.entries()].sort(), Object.entries(query).sort());
    return Response.json(page);
  }, async (fetch) => {
    const answer = await fetch('GET /api/v1/store', { query });
    assert.equal(answer.status, 200);
    assert.deepEqual(answer.body, page);
  });
});
