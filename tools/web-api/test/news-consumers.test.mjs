// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { fetchNews, fetchOlderNews } from '../../../server/composables/news.ts';
import { advanceSessionContext, sessionContext } from '../../../server/composables/session-context.ts';
import { failureStatus, failureText } from '../../../server/shared/api/error.ts';
import { isTooLarge } from '../../../server/shared/api/upload.ts';
import { checkRegistryTypes } from '../check-registry-types.mjs';
import { loadRegistryWrapper } from './wrapper.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const articleButton = 'server/components/NewsArticleCreateButton.vue';
const deleteNews = 'server/components/Modal/DeleteNews.vue';
const newsComposable = 'server/composables/news.ts';
const load = (file) => readFile(join(root, file), 'utf8');

async function consumerFunction(file, name) {
  const source = await load(file);
  const fn = source.match(new RegExp(`^async function ${name}\\([\\s\\S]*?^}`, 'm'))?.[0];
  assert.ok(fn, `Missing ${name} in ${file}`);
  return fn;
}

function installGlobals(t, globals) {
  for (const [name, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, value });
    t.after(() => {
      if (original) Object.defineProperty(globalThis, name, original);
      else delete globalThis[name];
    });
  }
}

test('a new article names its uploaded cover and stands above the others', async (t) => {
  const older = { id: 'older' };
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    const request = new Request(new URL(url, 'https://example.invalid'), options);
    sent.push([options.method, url, request.headers.get('content-type')]);
    if (url.endsWith('/image')) {
      assert.deepEqual(new Uint8Array(await request.arrayBuffer()), new Uint8Array([0, 255, 128]));
      return Response.json({ id: 'cover' });
    }
    return Response.json({ id: 'new', ...await request.json() });
  });
  const { $registryFetch } = await loadRegistryWrapper();
  const create = await consumerFunction(articleButton, 'createArticle');
  const initial = { title: 'Sample', description: 'Summary', content: 'Content', tags: ['one', 'two,three'] };
  const coverFile = new File([new Uint8Array([0, 255, 128])], 'cover.png', { type: 'image/png' });
  for (const [cover, rotateSession] of [[undefined, false], [coverFile, false], [coverFile, true]]) {
    const state = {
      user: { value: { id: 'sample-user' } },
      loading: { value: false },
      isValidArticle: { value: true },
      file: { value: cover && [cover] },
      currentFile: { value: cover },
      newArticle: { value: { ...initial } },
      news: { value: [older] },
      modalOpen: { value: true },
      error: { value: 'an earlier failure' },
    };
    const nextArticle = { id: 'next-session' };
    const scope = {
      ...state, sessionContext, failureText, isTooLarge, t: (key) => key,
      $registryFetch: async (key, options) => {
        const answer = await $registryFetch(key, options);
        if (rotateSession && key === 'POST /api/v1/admin/news') {
          advanceSessionContext();
          state.news.value = [nextArticle];
        }
        return answer;
      },
    };
    const run = new Function(...Object.keys(scope), `${create}\nreturn createArticle();`);
    await run(...Object.values(scope));
    assert.equal(state.error.value, undefined);
    assert.equal(state.loading.value, false);
    assert.equal(state.modalOpen.value, rotateSession);
    assert.deepEqual(state.newArticle.value, rotateSession ? initial : { title: '', description: '', content: '', tags: [] });
    if (!rotateSession) assert.equal(state.file.value, undefined, 'The next article starts without this cover');
    const published = { id: 'new', ...initial, imageObjectId: cover ? 'cover' : null };
    assert.deepEqual(state.news.value, rotateSession ? [nextArticle] : [published, older]);
    assert.deepEqual(sent.splice(0), [
      ...(cover ? [['POST', '/api/v1/admin/news/image', 'image/png']] : []),
      ['POST', '/api/v1/admin/news', 'application/json'],
    ]);
  }
});

/** The states of Nuxt by their key. */
function installStates(t, $registryFetch) {
  const states = {};
  installGlobals(t, { $registryFetch, useState: (key, initial) => (states[key] ??= { value: initial() }) });
  return states;
}

const articles = (from, count) => Array.from({ length: count }, (_, index) => ({ id: String(from - index) }));

test('older articles are added below, and none twice', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const states = installStates(t, $registryFetch);
  let stored = articles(24, 24);
  const urls = [];
  t.mock.method(globalThis, 'fetch', async (url) => {
    urls.push(url);
    const query = new URL(url, 'https://example.invalid').searchParams;
    const skip = Number(query.get('skip') ?? 0);
    return Response.json(stored.slice(skip, skip + Number(query.get('limit'))));
  });
  await fetchNews();
  assert.deepEqual(states.news.value, articles(24, 10));
  assert.equal(states['older-news'].value, true);
  // Somebody else publishes one, which moves the parts by one.
  stored = articles(25, 25);
  await fetchOlderNews();
  assert.deepEqual(states.news.value, articles(24, 19));
  assert.equal(states['older-news'].value, true);
  await fetchOlderNews();
  assert.deepEqual(states.news.value, articles(24, 24));
  assert.equal(states['older-news'].value, false);
  assert.deepEqual(urls, ['', '&skip=10', '&skip=19'].map((skip) => `/api/v1/news?limit=10${skip}`));
  await fetchNews();
  assert.deepEqual(states.news.value, articles(25, 10));
});

test('news retries a transient GET once in the same session', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const states = installStates(t, $registryFetch);
  const first = '/api/v1/news?limit=10';
  const urls = [];
  let replies = [503, 200];
  t.mock.method(globalThis, 'fetch', async (url) => {
    urls.push(url);
    const status = replies.shift();
    if (status === 'session changed') {
      advanceSessionContext();
      return new Response(null, { status: 503 });
    }
    assert.ok(status, 'Unexpected extra request');
    return status === 200 ? Response.json([{ id: 'sample' }]) : new Response(null, { status });
  });
  await fetchNews();
  assert.deepEqual(states.news.value, [{ id: 'sample' }]);
  assert.deepEqual(urls.splice(0), [first, first]);

  for (const status of [403, 503]) {
    replies = status === 503 ? [503, 503] : [403];
    const count = replies.length;
    await assert.rejects(fetchNews(), (error) => failureStatus(error) === status);
    assert.deepEqual(urls.splice(0), Array(count).fill(first));
  }
  replies = ['session changed'];
  await assert.rejects(fetchNews(), { name: 'AbortError' });
  assert.deepEqual(urls, [first]);
  assert.deepEqual(states.news.value, [{ id: 'sample' }]);
});

test('news discards a settled response when the session changes before it can be used', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const state = { value: undefined };
  const attempts = [];
  const urls = [];
  let replyStatus;
  let settledStatus;
  const changeSession = (status) => {
    settledStatus = status;
    advanceSessionContext();
    state.value = undefined;
  };
  installGlobals(t, {
    useState: () => state,
    $registryFetch: (key, options) => {
      attempts.push(options.signal);
      // Settle the real transport before changing sessions. The transport
      // itself can no longer cancel this answer.
      return $registryFetch(key, options).then(
        (answer) => { changeSession(answer.status); return answer; },
        (error) => { changeSession(failureStatus(error)); throw error; },
      );
    },
  });
  t.mock.method(globalThis, 'fetch', async (url) => {
    urls.push(url);
    assert.equal(urls.length, 1, 'A result from the old session must not trigger a second dispatch');
    return replyStatus === 200
      ? Response.json([{ id: 'stale' }])
      : new Response(null, { status: replyStatus });
  });
  for (replyStatus of [503, 200]) {
    settledStatus = undefined;
    state.value = [{ id: 'old-cache' }];
    const { signal } = sessionContext();
    const expected = replyStatus === 200
      ? { name: 'AbortError' }
      : (error) => failureStatus(error) === 503;
    await assert.rejects(fetchNews(), expected);
    assert.equal(settledStatus, replyStatus);
    assert.equal(signal.aborted, true);
    assert.equal(attempts.length, 1);
    assert.strictEqual(attempts.pop(), signal);
    assert.deepEqual(urls.splice(0), ['/api/v1/news?limit=10']);
    assert.equal(state.value, undefined);
  }
  for (const file of [
    'server/components/Directory/News.vue',
    articleButton,
    deleteNews,
    'server/pages/news.vue',
  ]) {
    const initialize = (await load(file)).match(/^if \(!news\.value\) \{[\s\S]*?^}/m)?.[0];
    assert.ok(initialize, `Missing news initialization in ${file}`);
    const run = new Function('news', 'fetchNews', 'throwAccountLoadError', `return (async () => { ${initialize} })();`);
    const news = { value: undefined };
    let called = false;
    await run(news, async () => {
      called = true;
      const previous = [{ id: 'previous-session' }];
      news.value = previous;
      advanceSessionContext();
      news.value = undefined;
      return previous;
    });
    assert.equal(called, true);
    assert.equal(news.value, undefined, `${file} must leave cache writes to fetchNews`);
  }
});

test('deleting an article keeps the others when it is not in the list', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const target = { id: 'target' };
  const other = { id: 'other' };
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(options.method, 'DELETE');
    calls.push(url);
    return Response.json({ success: true });
  });
  const news = { value: [other] };
  const article = { value: target };
  const deleteLoading = { value: false };
  const newsDelete = await consumerFunction(deleteNews, 'deleteArticle');
  const paths = [];
  const newsScope = {
    article, news, deleteLoading, sessionContext, $registryFetch, failureText,
    router: { push: (path) => paths.push(path) },
  };
  await new Function(...Object.keys(newsScope), newsDelete + '\nreturn deleteArticle();')(...Object.values(newsScope));
  assert.deepEqual(news.value, [other]);
  assert.equal(article.value, undefined);
  assert.equal(deleteLoading.value, false);
  assert.deepEqual(paths, ['/news']);
  assert.deepEqual(calls, ['/api/v1/admin/news/target']);
});

async function consumerTypes() {
  const files = new Map([
    [newsComposable, (await load(newsComposable)).replaceAll('"~/shared/', '"../shared/')],
    [`${articleButton}.api-contract.ts`, `
import { sessionContext } from "../composables/session-context";
import { failureText } from "../shared/api/error";
import { isTooLarge } from "../shared/api/upload";
import type { NewsArticle } from "../shared/api/shapes/NewsArticle";
type Ref<T> = { value: T };
declare const user: Ref<object | undefined>, loading: Ref<boolean>, isValidArticle: Ref<boolean>;
declare const file: Ref<FileList | undefined>, currentFile: Ref<File | null | undefined>;
declare const newArticle: Ref<{ title: string; description: string; content: string; tags: string[] }>;
declare const news: Ref<NewsArticle[] | undefined>, modalOpen: Ref<boolean>, error: Ref<string | undefined>;
declare function t(key: string): string;
${await consumerFunction(articleButton, 'createArticle')}
`],
  ].map(([file, source]) => [join(root, file), source]));
  const roots = [join(root, 'tools/web-api/test/fixtures/news-types.ts'), ...files.keys()];
  return { roots, files };
}

test('news types accept the consumers and reject invalid calls', async () => {
  const { roots, files } = await consumerTypes();
  assert.match(await checkRegistryTypes(roots, files), /Strict registry check passed/);
});

for (const [name, file, before, after, consumer] of [
  ['list DTO', 'shapes/NewsList.ts', 'Array<NewsArticle>', '{ results: Array<NewsArticle> }', /composables\/news\.ts/],
  ['article body', 'shapes/NewsCreate.ts', 'title: string,', 'headline: string,', /NewsArticleCreateButton\.vue\.api-contract\.ts/],
]) {
  test(`the ${name} mutation fails its consumer and the clean contract passes again`, async () => {
    const { roots, files } = await consumerTypes();
    const path = `server/shared/api/${file}`;
    const source = await load(path);
    assert.ok(source.includes(before));
    await assert.rejects(checkRegistryTypes(roots, new Map([...files, [join(root, path), source.replace(before, after)]])), consumer);
    assert.match(await checkRegistryTypes(roots, files), /Strict registry check passed/);
  });
}
