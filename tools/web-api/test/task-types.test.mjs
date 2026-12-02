// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { checkRegistryTypes } from '../check-registry-types.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const page = join(root, 'server/pages/admin/task/index.vue');
const consumer = page.replace(/\.vue$/, '.task-consumer.ts');
const fixture = fileURLToPath(new URL('./fixtures/task-types.ts', import.meta.url));
const roots = [consumer, fixture];
const pageDiagnostic = /server\/pages\/admin\/task\/index\.task-consumer\.ts/;
const socketDiagnostic = /server\/composables\/task\.ts/;

async function taskSources() {
  const vue = await readFile(page, 'utf8');
  const setup = vue.match(/<script\b[^>]*>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(setup, 'The task page must have a TypeScript setup script');
  const app = relative(dirname(consumer), join(root, 'server'));
  const script = setup
    .replace(/^import .* from "@heroicons\/.*";\n/gm, '')
    .replaceAll('"~/', `"${app}/`);
  return new Map([[consumer, script]]);
}

test('task type fixtures and the task page compile against the generated contracts', async () => {
  assert.match(await checkRegistryTypes(roots, await taskSources()), /Strict registry check passed/);
});

for (const [file, before, after, diagnostic] of [
  ['shapes/TaskGroup.ts', '"import:check-integrity";', '"import:check-integrity" | "cleanup:cache";', pageDiagnostic],
  ['shapes/AdminTasks.ts', 'historicalTasks:', 'completedTasks:', pageDiagnostic],
  ['shapes/AdminTaskStart.ts', 'taskGroup:', 'group:', pageDiagnostic],
  ['shapes/AdminTaskStarted.ts', 'id: string', 'id: number', pageDiagnostic],
  ['generated/sockets.ts', '/api/v1/task', '/api/v1/tasks', socketDiagnostic],
  ['shapes/TaskMessage.ts', 'log: Array<string>', 'entries: Array<string>', socketDiagnostic],
  ['shapes/TaskClientText.ts', 'connect/', 'subscribe/', socketDiagnostic],
  ['shapes/TaskServerText.ts', '"connect"', '"ready"', socketDiagnostic],
]) test(`task mutation in ${file} fails its consumer and restoration passes`, async () => {
  const sources = await taskSources();
  const path = join(root, 'server/shared/api', file);
  const source = await readFile(path, 'utf8');
  assert.ok(source.includes(before), `Missing mutation target in ${file}`);
  sources.set(path, source.replaceAll(before, after));
  await assert.rejects(checkRegistryTypes(roots, sources), diagnostic);
  sources.delete(path);
  assert.match(await checkRegistryTypes(roots, sources), /Strict registry check passed/);
});
