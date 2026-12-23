import assert from 'node:assert/strict';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { checkedSockets } from '../../web-api/check-nitro.mjs';
import {
  nitroInventoryFile, nitroOnlyRoutes, normalizeHandler, readNitroInventory, registryHandlers,
  validateHandlers, validateRedirectRules,
} from '../../web-api/nitro-inventory.mjs';

const handler = 'server/server/api/v1/things/[id]/index.get.ts';
const route = { file: handler, method: 'GET', path: '/api/v1/things/{id}' };
const rule = { kind: 'redirect', path: '/auth/callback/oidc', target: '/api/v1/auth/oidc/callback' };
const ruleSource = '"/auth/callback/oidc": { redirect: "/api/v1/auth/oidc/callback" }';
const defineConfig = (source) => `export default defineNuxtConfig({ routeRules: {\n${source}\n} });`;
const config = defineConfig(ruleSource);

test('route inventory rejects missing, additional, duplicate and incorrectly normalized mappings', () => {
  assert.deepEqual(normalizeHandler(handler), route);
  assert.throws(() => validateHandlers([route], []), /Missing handler/);
  assert.throws(() => validateHandlers([], [handler]), /Unmapped handler/);
  assert.throws(() => validateHandlers([route, route], [handler]), /Duplicate handler/);
  assert.throws(() => validateHandlers([route, { ...route, file: 'another.ts' }], [handler]), /Duplicate method\/path/);
  assert.throws(() => validateHandlers([{ ...route, path: '/api/v1/things/:id' }], [handler]), /Incorrect handler mapping/);
  assert.doesNotThrow(() => validateHandlers([route], [handler]));
});

test('route normalization preserves methodless routes and separate auth handlers', () => {
  assert.equal(normalizeHandler('server/server/api/v1/user/superlevel.ts').method, '*');
  assert.equal(normalizeHandler('server/server/routes/auth/oidc.get.ts').path, '/auth/oidc');
  assert.throws(() => normalizeHandler('server/server/api/v1/[...rest].get.ts'), /Unsupported route/);
});

test('the filesystem scan rejects unmapped handlers and every unsupported extension in both Nitro trees', async () => {
  const root = await mkdtemp(join(tmpdir(), 'http-inventory-'));
  try {
    await mkdir(join(root, 'server/server/api/v1/things/[id]'), { recursive: true });
    await mkdir(join(root, 'server/server/routes'));
    await writeFile(join(root, handler), 'export default () => null;\n');
    await writeFile(join(root, nitroInventoryFile), JSON.stringify({ handlers: [route], redirectRules: [rule] }));
    await writeFile(join(root, 'server/nuxt.config.ts'), config);
    assert.deepEqual((await readNitroInventory(root)).handlers, [route]);
    for (const directory of ['server/server/api/v1', 'server/server/routes']) {
      for (const extension of ['ts', 'js', 'mjs', 'cjs', 'mts', 'cts', 'tsx', 'jsx']) {
        const file = `${directory}/sample.get.${extension}`;
        const target = join(root, file);
        await writeFile(target, 'export default () => null;\n');
        await assert.rejects(readNitroInventory(root), (error) => {
          assert.match(error.message, extension === 'ts' ? /Unmapped handler/ : /Unsupported Nitro handler extensions/);
          assert.ok(error.message.includes(file), error.message);
          return true;
        });
        await rm(target);
      }
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test('redirect inventory rejects missing, changed and additional rules', () => {
  assert.doesNotThrow(() => validateRedirectRules(config, [rule]));
  for (const source of ['', config.replace('/api/v1/auth/oidc/callback', '/different'),
    defineConfig(`${ruleSource}, "/extra": { redirect: "/target" }`),
    defineConfig(`${ruleSource}, "/dynamic": { redirect: target }`)]) {
    assert.throws(() => validateRedirectRules(source, [rule]), /redirect rule/);
  }
});

test('redirect inventory inspects active tokens and ignores comments and example strings', () => {
  assert.throws(() => validateRedirectRules(defineConfig(`// ${ruleSource}`), [rule]), /redirect rule/);
  assert.throws(() => validateRedirectRules(defineConfig(`/* ${ruleSource} */`), [rule]), /redirect rule/);
  assert.throws(() => validateRedirectRules(`const example = ${JSON.stringify(ruleSource)}; ${defineConfig('')}`, [rule]), /redirect rule/);
  assert.throws(() => validateRedirectRules(`const inactive = { ${ruleSource} }; ${defineConfig('')}`, [rule]), /redirect rule/);
  assert.doesNotThrow(() => validateRedirectRules(defineConfig(`/* ${ruleSource} */\n${ruleSource}\n// "/ignored": { redirect: "/target" }`), [rule]));
  assert.throws(() => validateRedirectRules(config.replace('"/api/v1/auth/oidc/callback"', '"/api/v1/auth/oidc" + "/callback"'), [rule]), /redirect rule/);
});

test('registry HTTP routes and sockets require Nitro handlers of the right transport', () => {
  const wildcard = { ...route, method: '*' };
  const socket = { method: 'GET', path: '/api/v1/stream', kind: 'websocket' };
  const registry = { routes: { ['GET ' + route.path]: route }, websockets: { [socket.path]: socket } };
  assert.deepEqual(registryHandlers({ handlers: [wildcard, socket] }, registry), [
    ['GET ' + route.path, wildcard], ['GET ' + socket.path, socket],
  ]);
  assert.throws(() => registryHandlers({ handlers: [wildcard, { ...socket, kind: undefined }] }, registry), /socket has no Nitro handler/);
  assert.throws(() => registryHandlers({ handlers: [{ ...route, kind: 'websocket' }, socket] }, registry), /route has no Nitro handler/);
});

test('matching the registered GET leaves the inherited wildcard methods classified', () => {
  const wildcard = normalizeHandler('server/server/api/v1/user/superlevel.ts');
  const inventory = { handlers: [wildcard], redirectRules: [] };
  const key = 'GET /api/v1/user/superlevel';
  const matched = registryHandlers(inventory, { routes: { [key]: { path: wildcard.path } }, websockets: {} });
  assert.deepEqual(matched, [[key, wildcard]]);
  assert.deepEqual(nitroOnlyRoutes(inventory, matched).map(([route]) => route), ['* /api/v1/user/superlevel']);
  assert.match(nitroOnlyRoutes(inventory, matched)[0][1], /Inherited methods other than GET are classified/);
});

test('promoting a classified socket requires a Nitro payload check for that socket', () => {
  const paths = ['/api/v1/notifications/ws', '/api/v1/admin/system-data/ws'];
  const registry = { websockets: Object.fromEntries(paths.map(path => [path, { method: 'GET' }])) };
  assert.deepEqual(checkedSockets(registry).map(([path]) => path), paths);
  registry.websockets['/api/v1/client/auth/code/ws'] = { method: 'GET' };
  assert.throws(() => checkedSockets(registry), /no Nitro payload check: \/api\/v1\/client\/auth\/code\/ws/);
  delete registry.websockets['/api/v1/client/auth/code/ws'];
  delete registry.websockets['/api/v1/notifications/ws'];
  assert.throws(() => checkedSockets(registry), /Stale Nitro socket payload check: \/api\/v1\/notifications\/ws/);
});
