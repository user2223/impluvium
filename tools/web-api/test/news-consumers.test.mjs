// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { fetchNews } from '../../../server/composables/news.ts';
import { advanceSessionContext, sessionContext } from '../../../server/composables/session-context.ts';
import { failureMessage, failureStatus, failureText, readFailure } from '../../../server/shared/api/error.ts';
import { registryMultipart } from '../../../server/shared/api/multipart.ts';
import { checkRegistryTypes } from '../check-registry-types.mjs';
import { loadRegistryWrapper } from './wrapper.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const articleButton = 'server/components/NewsArticleCreateButton.vue';
const deleteNews = 'server/components/Modal/DeleteNews.vue';
const notificationItem = 'server/components/NotificationItem.vue';
const notificationPage = 'server/pages/account/notifications.vue';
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

test('news creation sends optional cover bytes and JSON tags through the registry', async (t) => {
  const article = {
    id: 'sample', title: 'Sample', description: 'Summary', content: 'Content',
    imageObjectId: null, publishedAt: '2026-01-01T00:00:00.000Z',
    author: null, authorId: null, tags: [],
  };
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/v1/admin/news');
    assert.equal(options.method, 'POST');
    const request = new Request(new URL(url, 'https://example.invalid'), options);
    const form = await request.formData();
    sent.push(form);
    return Response.json({ ...article, imageObjectId: form.has('image') ? 'cover' : null });
  });
  const { $registryFetch } = await loadRegistryWrapper();
  const create = await consumerFunction(articleButton, 'createArticle');
  const initial = { title: 'Sample', description: 'Summary', content: 'Content', tags: ['one', 'two,three'] };
  const bytes = new Uint8Array([0, 255, 128]);
  const coverFile = new File([bytes], 'cover.png', { type: 'image/png' });
  for (const [cover, rotateSession] of [[undefined, false], [coverFile, false], [coverFile, true]]) {
    const state = {
      user: { value: { id: 'sample-user' } },
      loading: { value: false },
      currentFile: { value: cover },
      newArticle: { value: { ...initial } },
      news: { value: [] },
      modalOpen: { value: true },
      error: { value: undefined },
    };
    const nextArticle = { ...article, id: 'next-session' };
    const scope = {
      ...state, registryMultipart, sessionContext, failureText, t: (key) => key,
      $registryFetch: async (...args) => {
        const answer = await $registryFetch(...args);
        if (rotateSession) {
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
    assert.deepEqual(state.news.value, rotateSession ? [nextArticle] : [{ ...article, imageObjectId: cover ? 'cover' : null }]);
    const form = sent.at(-1);
    assert.deepEqual([...form.keys()], [...(cover ? ['image'] : []), 'title', 'description', 'content', 'tags']);
    for (const key of ['title', 'description', 'content']) assert.equal(form.get(key), initial[key]);
    assert.equal(form.get('tags'), '["one","two,three"]');
    if (cover) {
      const image = form.get('image');
      assert.equal(image.name, 'cover.png');
      assert.equal(image.type, 'image/png');
      assert.deepEqual(new Uint8Array(await image.arrayBuffer()), bytes);
    }
  }
});

test('news retries a transient GET once with the original query and session', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const state = { value: undefined };
  installGlobals(t, { $registryFetch, useState: () => state });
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
  const query = '/api/v1/news?limit=5&skip=2&tags=one';
  assert.deepEqual(await fetchNews({ limit: 5, skip: 2, tags: ['one'] }), [{ id: 'sample' }]);
  assert.deepEqual(state.value, [{ id: 'sample' }]);
  assert.deepEqual(urls.splice(0), [query, query]);

  for (const status of [403, 503]) {
    replies = status === 503 ? [503, 503] : [403];
    const count = replies.length;
    await assert.rejects(fetchNews(), (error) => failureStatus(error) === status);
    assert.deepEqual(urls.splice(0), Array(count).fill('/api/v1/news'));
  }
  replies = ['session changed'];
  await assert.rejects(fetchNews(), { name: 'AbortError' });
  assert.deepEqual(urls, ['/api/v1/news']);
  assert.deepEqual(state.value, [{ id: 'sample' }]);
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
    assert.deepEqual(urls.splice(0), ['/api/v1/news']);
    assert.equal(state.value, undefined);
  }
  for (const file of [
    'server/components/Directory/News.vue',
    articleButton,
    deleteNews,
    'server/pages/news/[id]/index.vue',
  ]) {
    const initialize = (await load(file)).match(/^if \(!news\.value\) \{[\s\S]*?^}/m)?.[0];
    assert.ok(initialize, `Missing news initialization in ${file}`);
    const run = new Function('news', 'fetchNews', `return (async () => { ${initialize} })();`);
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

test('notification updates apply only to the session that sent the request', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const notifications = { value: [] };
  let rotateSession = false;
  const paths = [];
  const nextSession = { id: 'target', read: false, title: 'New session' };
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    paths.push([options.method, url]);
    if (options.method === 'DELETE') return Response.json({});
    if (url.endsWith('/read')) return Response.json({ id: 'target', read: true });
    return new Response(null, { status: 204 });
  });
  const names = ['markAsRead', 'bulkMutation', 'markAllAsRead', 'clearNotifications', 'deleteNotification'];
  const source = await Promise.all(
    names.map((name) => consumerFunction(notificationPage, name)),
  );
  const scope = {
    notifications, sessionContext, failureMessage, readFailure,
    $registryFetch: async (...args) => {
      const answer = await $registryFetch(...args);
      if (rotateSession) {
        advanceSessionContext();
        notifications.value = [{ ...nextSession }];
      }
      return answer;
    },
  };
  const setup = new Function(...Object.keys(scope), stripTypeScriptTypes(source.join('\n'))
    + '\nreturn { markAsRead, markAllAsRead, clearNotifications, deleteNotification };');
  const actions = setup(...Object.values(scope));
  const marked = [{ id: 'target', read: true }];
  for (const [name, method, path, expected] of [
    ['markAsRead', 'POST', '/api/v1/notifications/target/read', marked],
    ['markAllAsRead', 'POST', '/api/v1/notifications/readall', marked],
    ['clearNotifications', 'POST', '/api/v1/notifications/clear', []],
    ['deleteNotification', 'DELETE', '/api/v1/notifications/target', []],
  ]) {
    for (rotateSession of [false, true]) {
      notifications.value = [{ id: 'target', read: false }];
      await actions[name]('target');
      assert.deepEqual(notifications.value, rotateSession ? [nextSession] : expected);
      assert.deepEqual(paths.splice(0), [[method, path]]);
    }
  }
});

test('delete controls keep unrelated entries when the target is absent from the current list', async (t) => {
  const { $registryFetch } = await loadRegistryWrapper();
  const target = { id: 'target' };
  const other = { id: 'other' };
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(options.method, 'DELETE');
    calls.push(url);
    return Response.json(url.includes('/news/') ? { success: true } : {});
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

  const notifications = { value: [other] };
  const itemDelete = await consumerFunction(notificationItem, 'deleteMe');
  const itemScope = { props: { notification: target }, notifications, sessionContext, $registryFetch };
  await new Function(...Object.keys(itemScope), itemDelete + '\nreturn deleteMe();')(...Object.values(itemScope));
  assert.deepEqual(notifications.value, [other]);
  assert.deepEqual(calls, ['/api/v1/admin/news/target', '/api/v1/notifications/target']);
});

async function consumerTypes() {
  const files = new Map([
    [newsComposable, (await load(newsComposable)).replaceAll('"~/shared/', '"../shared/')],
    [`${articleButton}.api-contract.ts`, `
import { sessionContext } from "../composables/session-context";
import { failureText } from "../shared/api/error";
import { registryMultipart } from "../shared/api/multipart";
import type { NewsArticle } from "../shared/api/shapes/NewsArticle";
type Ref<T> = { value: T };
declare const user: Ref<object | undefined>, loading: Ref<boolean>, currentFile: Ref<File | null | undefined>;
declare const newArticle: Ref<{ title: string; description: string; content: string; tags: string[] }>;
declare const news: Ref<NewsArticle[] | undefined>, modalOpen: Ref<boolean>, error: Ref<string | undefined>;
declare function t(key: string): string;
${await consumerFunction(articleButton, 'createArticle')}
`],
    [`${notificationItem}.api-contract.ts`, `
import { sessionContext } from "../composables/session-context";
import type { Notification } from "../shared/api/shapes/Notification";
declare const props: { notification: Notification };
declare const notifications: { value: Notification[] };
${await consumerFunction(notificationItem, 'deleteMe')}
`],
  ].map(([file, source]) => [join(root, file), source]));
  const roots = [join(root, 'tools/web-api/test/fixtures/news-types.ts'), ...files.keys()];
  return { roots, files };
}

test('news and notification types accept the migrated consumers and reject invalid calls', async () => {
  const { roots, files } = await consumerTypes();
  assert.match(await checkRegistryTypes(roots, files), /Strict registry check passed/);
});

for (const [name, file, before, after, consumer] of [
  ['list DTO', 'shapes/NewsList.ts', 'Array<NewsArticle>', '{ results: Array<NewsArticle> }', /composables\/news\.ts/],
  ['multipart body', 'shapes/NewsCreateForm.ts', 'title: string,', 'headline: string,', /NewsArticleCreateButton\.vue\.api-contract\.ts/],
  ['notification path params', 'generated/routes.ts',
    '"/api/v1/notifications/{id}", { "id": string }, never, RequestBody<"none", never>, Answer<200, "json", Exclude<S.EmptyObject, undefined>>>;',
    '"/api/v1/notifications/{id}", { "notificationId": string }, never, RequestBody<"none", never>, Answer<200, "json", Exclude<S.EmptyObject, undefined>>>;',
    /NotificationItem\.vue\.api-contract\.ts/],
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
