import { readFile } from 'node:fs/promises';
import { extname, join, relative } from 'node:path';
import { filesBelow } from './files.mjs';
import { literal, specifier, tokenize } from './source-syntax.mjs';

export const nitroInventoryFile = 'server/server/route-inventory.json';
export const registryInventoryFile = 'server/shared/api/generated/inventory.json';

export function normalizeHandler(file) {
  const match = /^server\/server\/(api|routes)\/(.+)\.ts$/.exec(file);
  if (!match) throw new Error(`Invalid handler path: ${file}`);
  const [, directory, name] = match;
  const suffix = /\.(get|head|post|put|patch|delete|options|connect|trace)$/.exec(name);
  const method = suffix ? suffix[1].toUpperCase() : '*';
  const segments = (suffix ? name.slice(0, -suffix[0].length) : name).split('/');
  if (segments.at(-1) === 'index') segments.pop();
  const path = `${directory === 'api' ? '/api' : ''}/${segments.map((segment) => {
    if (/^\[\w+\]$/.test(segment)) return `{${segment.slice(1, -1)}}`;
    if (/[\[\]{}]/.test(segment)) throw new Error(`Unsupported route segment: ${file}`);
    return segment;
  }).join('/')}`;
  return { file, method, path };
}

export function validateHandlers(handlers, actual) {
  const files = new Set();
  const keys = new Set();
  for (const { file, method, path, kind } of handlers) {
    if (files.has(file)) throw new Error(`Duplicate handler: ${file}`);
    const key = `${method} ${path}`;
    if (keys.has(key)) throw new Error(`Duplicate method/path: ${key}`);
    files.add(file);
    keys.add(key);
    const expected = normalizeHandler(file);
    if (expected.method !== method || expected.path !== path) throw new Error(`Incorrect handler mapping: ${file}`);
    if (kind !== undefined && (kind !== 'websocket' || method !== 'GET')) {
      throw new Error(`Invalid handler transport: ${key}`);
    }
  }
  for (const file of actual) {
    if (!files.delete(file)) throw new Error(`Unmapped handler: ${file}`);
  }
  if (files.size) throw new Error(`Missing handler: ${[...files].join(', ')}`);
}

function routeRuleTokens(tokens) {
  const config = tokens.findIndex((token, i) => token === 'export' &&
    tokens[i + 1] === 'default' && tokens[i + 2] === 'defineNuxtConfig' &&
    tokens[i + 3] === '(' && tokens[i + 4] === '{');
  if (config === -1) return;
  let depth = 1;
  let first;
  let rules;
  for (let i = config + 5; i < tokens.length && depth > 0; i++) {
    const token = tokens[i];
    if (depth === 1 && (token === 'routeRules' || (literal(token) && specifier(token) === 'routeRules')) &&
        tokens[i + 1] === ':') {
      if (first !== undefined || tokens[i + 2] !== '{') return;
      first = i + 3;
    }
    if (token === '{') depth++;
    if (token === '}' && --depth === 1 && first !== undefined && !rules) rules = tokens.slice(first, i);
  }
  return rules;
}

export function validateRedirectRules(config, rules) {
  const tokens = routeRuleTokens(tokenize(config).tokens);
  const matches = [];
  const invalid = () => new Error('Missing, additional or changed redirect rule. Update the Nitro route inventory.');
  if (!tokens) throw invalid();
  for (let i = 0; i < tokens.length; i++) {
    if (tokens[i + 1] !== ':' || (tokens[i] !== 'redirect' &&
        !(literal(tokens[i]) && specifier(tokens[i]) === 'redirect'))) continue;
    const path = tokens[i - 3];
    const target = tokens[i + 2];
    if (tokens[i - 1] !== '{' || tokens[i - 2] !== ':' || !literal(path) ||
        !specifier(path).startsWith('/') || !literal(target) || ![',', '}'].includes(tokens[i + 3])) {
      throw invalid();
    }
    matches.push({ kind: 'redirect', path: specifier(path), target: specifier(target) });
  }
  if (matches.length !== rules.length || matches.some((rule, i) =>
    rule.kind !== rules[i].kind || rule.path !== rules[i].path || rule.target !== rules[i].target)) {
    throw invalid();
  }
}

export async function readNitroInventory(root) {
  const inventory = JSON.parse(await readFile(join(root, nitroInventoryFile), 'utf8'));
  // Refuse extensions and route forms that this inventory cannot normalize.
  const extensions = new Set(['.js', '.mjs', '.cjs', '.ts', '.mts', '.cts', '.tsx', '.jsx']);
  const actual = (await Promise.all(['api', 'routes'].map((dir) => filesBelow(join(root, 'server/server', dir)))))
    .flat().filter((file) => extensions.has(extname(file))).map((file) => relative(root, file));
  const unsupported = actual.filter((file) => extname(file) !== '.ts');
  if (unsupported.length) throw new Error(`Unsupported Nitro handler extensions: ${unsupported.join(', ')}`);
  validateHandlers(inventory.handlers, actual);
  const config = await readFile(join(root, 'server/nuxt.config.ts'), 'utf8');
  validateRedirectRules(config, inventory.redirectRules);
  return inventory;
}

/** Routes of the Rust server that the inherited server never had. */
const newRoutes = new Set(['POST /api/v1/auth/signout', 'POST /api/v1/user/password', 'GET /api/v1/admin/task/{id}', 'GET /api/v1/events',
  'POST /api/v1/auth/link', 'POST /api/v1/auth/link/account', 'POST /api/v1/auth/link/password', 'POST /api/v1/admin/users/{id}/password-link',
  'POST /api/v1/admin/users/{id}/disable', 'POST /api/v1/admin/users/{id}/enable', 'GET /api/v1/admin/users/{id}/purge-impact',
  'POST /api/v1/admin/users/{id}/purge', 'POST /api/v1/admin/news/image',
  'POST /api/v1/admin/library/sources/{id}/archive', 'GET /api/v1/admin/library/sources/{id}/folders',
  'POST /api/v1/admin/library/sources/{id}/games', 'POST /api/v1/admin/game/{id}/archive']);

/** Routes that the Rust server answers in another form than the inherited handler. */
const changedRoutes = new Set(['GET /api/v1/admin/auth/invitation', 'POST /api/v1/admin/auth/invitation',
  'POST /api/v1/admin/settings/logo', 'POST /api/v1/admin/news', 'GET /api/v1/admin/home', 'GET /api/v1/admin/library/sources',
  'POST /api/v1/admin/library/sources', 'PATCH /api/v1/admin/library/sources', 'GET /api/v1/admin/library',
  'GET /api/v1/admin/game/{id}', 'PATCH /api/v1/admin/game/{id}',
  'POST /api/v1/admin/game/image', 'GET /api/v1/store', 'GET /api/v1/store/featured', 'GET /api/v1/games/{id}',
  'GET /api/v1/collection', 'POST /api/v1/collection', 'GET /api/v1/collection/default',
  'POST /api/v1/collection/default/entry', 'DELETE /api/v1/collection/default/entry', 'GET /api/v1/collection/{id}',
  'DELETE /api/v1/collection/{id}', 'POST /api/v1/collection/{id}/entry', 'DELETE /api/v1/collection/{id}/entry']);

/** Exact matches, or a methodless Nitro handler serving a registry method. */
export function registryHandlers(inventory, registry) {
  const http = new Map(inventory.handlers.filter(({ kind }) => kind !== 'websocket')
    .map((route) => [`${route.method} ${route.path}`, route]));
  return Object.entries(registry.routes).filter(([key]) => !newRoutes.has(key) && !changedRoutes.has(key)).map(([key, { path }]) => {
    const route = http.get(key) ?? http.get(`* ${path}`);
    if (!route) throw new Error(`Registry route has no Nitro handler: ${key}`);
    return [key, route];
  });
}

export function nitroOnlyRoutes(inventory, registryMatches) {
  const covered = new Set(registryMatches.map(([key]) => key));
  const results = [];
  for (const route of inventory.handlers) {
    const key = `${route.method} ${route.path}`;
    if (covered.has(key)) continue;
    if (route.method === '*') {
      const methods = [...covered].map((key) => key.split(' '))
        .filter(([, path]) => path === route.path).map(([method]) => method);
      const reason = methods.length ? `Inherited methods other than ${methods.join(', ')} are classified without a fetch registry DTO.`
        : 'The classified wildcard handler has no fetch registry DTO.';
      results.push([key, reason]);
      continue;
    }
    const reason = route.path.startsWith('/auth/') ? 'Browser navigation outside the fetch registry.'
      : key === 'HEAD /api/v1/object/{id}' ? 'HEAD is covered by the object GET contract.'
        : route.path === '/api/v1/object/{id}' ? 'The registry has a route for each kind of picture, and unused objects are cleaned up.'
        : key === 'POST /api/v1/admin/settings/logo' ? 'The registry takes the picture as the whole body.'
        : route.path === '/api/v1/admin/settings/dummy-data' ? 'Only the page for the store settings used it, which comes back with the store.'
        : key === 'POST /api/v1/admin/news' ? 'The registry takes an article as JSON, after its picture.'
        : route.path === '/api/v1/admin/import/game' ? 'The registry lists the folders of each source and adds many games at once.'
        : route.path === '/api/v1/admin/library' ? 'The registry lists games without versions, dates of release and pictures.'
        : route.path === '/api/v1/admin/game/{id}/metadata' || key === 'DELETE /api/v1/admin/game/image' ? 'The registry changes every field and picture of a game with one PATCH.'
        : key === 'POST /api/v1/admin/game/image' ? 'The registry takes one picture as the whole body, and a change of the game then names it.'
        : route.path === '/api/v1/admin/game/{id}' ? 'The registry gives the page of a game what it edits, and keeps versions apart.'
        : route.path.startsWith('/api/v1/store') || route.path === '/api/v1/games/{id}' ? 'The registry leaves tags, companies, ratings and versions to the pages that enter them.'
        : /^\/api\/v1\/collection(\/|$)/.test(route.path) ? 'The registry lists the games of a collection in parts, and its changes have no answer.'
        : route.path === '/api/v1/admin/library/libraries' ? 'The registry lists the folders of each source.'
        : key === 'DELETE /api/v1/admin/library/sources' ? 'The registry hides a source and keeps its games.'
        : route.path === '/api/v1/admin/library/sources' || route.path === '/api/v1/admin/home' ? 'A source of the registry is a folder without other options.'
        : /^\/api\/v1\/notifications(\/|$)/.test(route.path) ? 'There are no notifications.'
        : route.path.startsWith('/api/v1/admin/news') ? 'The administration reads articles like everybody else.'
        : route.path === '/api/v1/admin/services' ? 'The server replaces both programs that this shows.'
        : route.path === '/api/v1/admin/system-data/ws' ? 'Watching the machine is up to the tools of its operator.'
        : route.path === '/api/v1/user/{id}' ? 'There is no page for the account of somebody else.'
        : route.path === '/api/v1/task' ? 'The registry follows tasks over HTTP.'
        : route.path === '/api/v1/admin/users/{id}' ? 'The registry disables an account first and deletes it after a preview.'
        : changedRoutes.has(key) || route.path === '/api/v1/auth/signup/simple' ? 'The registry keeps the secret of an invitation out of lists and addresses.'
        : route.kind === 'websocket' ? 'Desktop pairing socket has no registry socket contract.'
          : 'Classified desktop route with no fetch registry DTO.';
    results.push([key, reason]);
  }
  for (const rule of inventory.redirectRules) {
    results.push([`GET ${rule.path}`, 'Nuxt redirect rule for browser navigation outside the fetch registry.']);
  }
  return results;
}
