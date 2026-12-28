// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { dirname, join, relative } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkRegistryTypes } from '../check-registry-types.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const fixture = join(root, 'tools/web-api/test/fixtures/store-types.ts');
const collection = join(root, 'server/composables/collection.ts');
const context = join(root, 'tools/web-api/test/fixtures/store-context.d.ts');
const components = [
  'app.vue',
  'components/Modal/CreateCollection.vue',
  'components/GameBrowser.vue',
  'pages/store/index.vue',
  'pages/store/[id]/index.vue',
].map(file => join(root, 'server', file));
const scriptPath = file => file.replace(/\.vue$/, '.api-contract.ts');
const roots = [fixture, collection, context, ...components.map(scriptPath)];

async function sources() {
  // Compile the real request calls and state flow with a small UI context.
  const scripts = await Promise.all(components.map(async (file) => {
    const source = await readFile(file, 'utf8');
    const script = source.match(/<script setup lang="ts">([\s\S]*?)<\/script>/)?.[1];
    assert.ok(script, `Missing TypeScript setup in ${file}`);
    const alias = relative(dirname(file), join(root, 'server'));
    return [scriptPath(file), script
      .replace(/^import (?:\{[^}]*\}|\w+) from "(?:vue|@headlessui\/vue|@heroicons\/vue\/[^"]+)";\r?\n/gm, '')
      .replaceAll('from "~/', `from "${alias}/`)];
  }));
  return new Map([
    ...scripts,
    [context, `
      declare function useState<T>(key: string): { value: T };
      declare function ref<T>(value: T): { value: T };
      declare function ref<T>(): { value: T | undefined };
      declare function computed<T>(getter: () => T): { readonly value: T };
      declare function shallowRef<T>(): { value: T | undefined };
      declare function watch<T>(source: { readonly value: T }, callback: (value: T) => void): void;
      declare function useI18n(): { t: (key: string) => string };
      declare function useRoute(): {
        path: string; params: { id: string | string[] };
        query: Record<string, string | null | Array<string | null>>;
      };
      declare function useRouter(): Record<"push" | "replace", (to: { query: Record<string, string> }) => Promise<unknown>>
        & { currentRoute: { value: { path: string } } };
      declare const usePagedList: typeof import("../../../../server/composables/paged-list").usePagedList;
      declare const $registryFetch: typeof import("../../../../server/composables/request").$registryFetch;
      declare function onUnmounted(callback: () => void): void;
      declare function useUser(): { value: { admin: boolean } | null | undefined };
      declare function isClientRequest(): boolean;
      declare function initializeUser(): Promise<void>;
      declare function onMounted(callback: () => void): void;
      declare function onScopeDispose(callback: () => void): void;
      declare function useNuxtApp(): { runWithContext<T>(callback: () => T): T };
      declare function clearNuxtState(keys: string[]): void;
      declare function startSessionWatch(): () => void;
      declare function createError(error: { statusCode: number; fatal: boolean; statusMessage?: string; cause: unknown }): Error;
      declare function useHead(head: { title: string }): void;
      declare function defineProps<T>(): Readonly<T>;
      declare function defineEmits<T>(): <K extends keyof T>(
        event: K, ...args: T[K] extends unknown[] ? T[K] : never
      ) => void;
      declare function defineModel<T>(options: { required: true }): { value: T };
      declare const useCollections: typeof import("../../../../server/composables/collection").useCollections;
      declare const ModalType: { Notification: "notification" };
      declare function createModal(
        type: "notification", options: { title: string; description: string },
        callback: (value: unknown, close: () => void) => void
      ): void;
    `],
  ]);
}

test('store, collection and shell type fixtures accept the registry contracts', async () => {
  assert.match(await checkRegistryTypes(roots, await sources()), /Strict registry check passed/);
});

const shape = (name) => `server/shared/api/shapes/${name}.ts`;
const contract = /store-types\.ts/;
const detail = /pages\/store\/\[id\]\/index\.api-contract\.ts/;
const browser = /GameBrowser\.api-contract\.ts/;
const create = /CreateCollection\.api-contract\.ts/;
for (const [file, before, after, ...consumers] of [
  [shape('ServerInfo'), 'external: string', 'external: number', /server\/app\.api-contract\.ts/],
  [shape('GameListQuery'), 'limit?: string', 'limit?: number', browser, contract],
  [shape('GameOrder'), '"newest"', '"latest"', browser, contract],
  [shape('GameCard'), 'name: string', 'title: string', detail, contract],
  [shape('CollectionCreate'), 'name: string', 'title: string', create],
  [shape('CollectionGameId'), 'id: string', 'gameId: string', create],
  [
    'server/shared/api/generated/routes.ts',
    '"GET /api/v1/collection/{id}": Route<"GET", "/api/v1/collection/{id}", { "id": string }',
    '"GET /api/v1/collection/{id}": Route<"GET", "/api/v1/collection/{id}", { "collectionId": string }',
    /composables\/collection\.ts/,
  ],
]) test(`changing ${before} breaks the store contract consumers and restoration passes`, async () => {
  const path = join(root, file);
  const source = await readFile(path, 'utf8');
  assert.ok(source.includes(before));
  const virtual = await sources();
  virtual.set(path, source.replace(before, after));
  await assert.rejects(checkRegistryTypes(roots, virtual), (error) => {
    for (const consumer of consumers) assert.match(error.message, consumer);
    return true;
  });
  virtual.delete(path);
  assert.match(await checkRegistryTypes(roots, virtual), /Strict registry check passed/);
});
