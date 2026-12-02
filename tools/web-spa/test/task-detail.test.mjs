// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { parseTaskLog } from '../../../server/utils/parseTaskLog.ts';
import { parseTaskActions, readTaskError } from '../../../server/utils/task-presentation.ts';

const require = createRequire(new URL('../../../server/package.json', import.meta.url));
const { compile, computed, createSSRApp, ref } = require('vue');
const { parse } = require('vue/compiler-sfc');
const { renderToString } = require('vue/server-renderer');
const file = new URL('../../../server/pages/admin/task/[id]/index.vue', import.meta.url);
const fallback = 'Unknown task error';

test('the task detail renders structured and partial errors and hides malformed JSON fields', async () => {
  const { descriptor, errors } = parse(await readFile(file, 'utf8'));
  assert.deepEqual(errors, []);
  const template = descriptor.template.content;
  const render = compile(template, { onError: (error) => { throw error; } });
  const script = stripTypeScriptTypes(descriptor.scriptSetup.content)
    .replace(/^import .* from "@heroicons\/.*";\s*$/gm, '');

  async function renderError(error) {
    const bindings = {
      computed, parseTaskActions, parseTaskLog, readTaskError,
      useRoute: () => ({ params: { id: 'import' } }),
      useTask: () => ref({ id: 'import', name: 'Import', success: false, progress: 20, actions: [], log: [], error }),
      useTaskConnection: () => ref('connected'),
      definePageMeta: () => {},
      useHead: () => {},
    };
    const setup = new Function(...Object.keys(bindings),
      `${script}\nreturn { task, taskStatus, hasError, taskError, actions, parseTaskLog };`);
    const app = createSSRApp({
      render,
      setup: () => setup(...Object.values(bindings)),
    });
    app.config.globalProperties.$t = (key) => key === 'errors.unknown' ? fallback : key;
    for (const [, component] of template.matchAll(/<([A-Z][A-Za-z0-9]*|i18n-t)\b/g)) {
      if (!app.component(component)) app.component(component, { render: () => null });
    }
    return renderToString(app);
  }

  const structured = await renderError({ title: 'Import failed', description: 'Could not read the manifest' });
  assert.match(structured, /<h3[^>]*>Import failed<\/h3>/);
  assert.match(structured, />Could not read the manifest<\/div>/);
  assert.ok(!structured.includes(fallback));

  const titleOnly = await renderError({ title: 'Permission denied' });
  assert.match(titleOnly, /<h3[^>]*>Permission denied<\/h3>/);
  assert.ok(!titleOnly.includes(fallback));
  assert.ok(!titleOnly.includes('text-red-200/80'));

  const descriptionOnly = await renderError({ description: 'Missing game manifest' });
  assert.match(descriptionOnly, />Missing game manifest<\/div>/);
  assert.ok(descriptionOnly.includes(fallback));

  const malformed = await renderError({ title: ['Invalid title'], description: { bad: 'Invalid description' } });
  assert.ok(malformed.includes(fallback));
  assert.doesNotMatch(malformed, /Invalid title|Invalid description|text-red-200\/80/);
  assert.ok(!(await renderError(null)).includes(fallback));
});
