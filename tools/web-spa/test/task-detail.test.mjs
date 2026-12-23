// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { failureText } from '../../../server/shared/api/error.ts';

const require = createRequire(new URL('../../../server/package.json', import.meta.url));
const { compile, computed, createSSRApp, h, ref } = require('vue');
const { parse } = require('vue/compiler-sfc');
const { renderToString } = require('vue/server-renderer');
const file = new URL('../../../server/pages/admin/task/[id]/index.vue', import.meta.url);

const line = (number, message) => ({ line: number, time: '2026-01-02T03:04:05.678Z', level: 'info', message });
const heldBack = { code: 'cleanup_held_back', title: 'Needs a confirmation', description: '60 objects are unused.' };

async function page({ task, refused, answer }) {
  const { descriptor, errors } = parse(await readFile(file, 'utf8'));
  assert.deepEqual(errors, []);
  const template = descriptor.template.content;
  const render = compile(template, { onError: (error) => { throw error; } });
  const script = stripTypeScriptTypes(descriptor.scriptSetup.content).replace(/^import .* from "[^"]+";\s*$/gm, '');
  const requests = [];
  const visited = [];
  const bindings = {
    computed, failureText, ref,
    useI18n: () => ({ t: (key) => key }),
    useRoute: () => ({ params: { id: 'sample' } }),
    useRouter: () => ({ push: async (path) => { visited.push(path); } }),
    useTask: (id) => { assert.equal(id, 'sample'); return { task: ref(task), refused: ref(refused) }; },
    $registryFetch: async (key, options) => { requests.push([key, options.body]); return answer(); },
    definePageMeta: () => {},
    useHead: () => {},
  };
  const setup = new Function(...Object.keys(bindings),
    `${script}\nreturn { task, refused, latestFirst, starting, failure, cleanUpAnyway, failureText };`);
  const state = setup(...Object.values(bindings));
  const app = createSSRApp({ render, setup: () => state });
  app.config.globalProperties.$t = (key) => key;
  for (const [, component] of template.matchAll(/<([A-Z][A-Za-z0-9]*|i18n-t)\b/g)) {
    if (app.component(component)) continue;
    app.component(component, component === 'LogLine'
      ? { props: ['line'], render() { return h('i', this.line.message); } }
      : { render() { return this.$slots.default?.(); } });
  }
  return { html: await renderToString(app), state, requests, visited };
}

test('the task page shows the newest line first, and an error only when there is one', async () => {
  const task = { id: 'sample', name: 'Clean up', state: 'running', progress: 0, error: null, log: [line(1, 'first'), line(2, 'second')] };
  const running = await page({ task });
  assert.match(running.html, /second[\s\S]*first/);
  assert.doesNotMatch(running.html, /text-red-200|cleanUpAnyway/);
  const failed = await page({ task: { ...task, state: 'failed', error: { code: 'objects_missing', title: 'Files are missing', description: 'Restore them.' } } });
  assert.match(failed.html, />\s*Files are missing\s*<\/h3>/);
  assert.match(failed.html, />\s*Restore them\.\s*<\/div>/);
  assert.doesNotMatch(failed.html, /cleanUpAnyway/);
});

test('a cleanup that was held back can be confirmed and leads to the new task', async () => {
  const task = { id: 'sample', name: 'Clean up', state: 'failed', progress: 0, error: heldBack, log: [] };
  const confirmed = await page({ task, answer: () => ({ body: { id: 'next' } }) });
  assert.match(confirmed.html, /tasks\.admin\.cleanUpAnyway/);
  await confirmed.state.cleanUpAnyway();
  assert.deepEqual(confirmed.requests, [['POST /api/v1/admin/task', { taskGroup: 'cleanup:objects', ignoreLimit: true }]]);
  assert.deepEqual(confirmed.visited, ['/admin/task/next']);

  const refused = await page({ task, answer: () => { throw new TypeError('Failed to fetch'); } });
  await refused.state.cleanUpAnyway();
  assert.equal(refused.state.failure.value, 'errors.unknown');
  assert.equal(refused.state.starting.value, false);
  assert.deepEqual(refused.visited, []);
});

test('a task that does not exist is said to be missing', async () => {
  const { html } = await page({ refused: { response: { status: 404 }, data: { code: 'not_found', message: 'No such task.', request_id: 'request' } } });
  assert.match(html, /role="alert"[^>]*>\s*No such task\.\s*</);
});
