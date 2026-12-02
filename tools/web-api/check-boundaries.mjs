// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

// This checker catches accidental imports and re-export chains, not deliberate
// evasion. Tricks involving typeof aliases, shadowing or regex literals inside
// template expressions are out of scope; TypeScript and code review remain the
// guard against those cases.

import { readFile, readdir, realpath, stat } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { filesBelow, rootDirectory as root } from './files.mjs';
import { literal, specifier, tokenize } from './source-syntax.mjs';

const shared = 'server/shared/api/';
const neutral = new Set(['error.ts', 'error-codes.ts', 'dec64.ts', 'numbers.ts'].map((name) => shared + name));
neutral.add('server/composables/browser-transport.ts');
const adapters = new Set(['server/composables/browser-transport.ts', 'server/composables/request.ts']);
export const consumerManifestDirectory = 'tools/web-api/consumers';
export const sourceDirectories = ['components', 'composables', 'layouts', 'pages', 'plugins', 'middleware', 'server', 'shared', 'utils'];
const virtualModules = new Set(['#app', '#components', '#imports']);
const sourceExtension = /\.(?:vue|[cm]?[jt]sx?)$/;
const pathSegment = /^(?:[A-Za-z0-9_.-]+|\[(?:\.\.\.)?[A-Za-z0-9_]+\]|\[\[(?:\.\.\.)?[A-Za-z0-9_]+\]\])$/;

function isConsumerPath(file) {
  if (typeof file !== 'string' || file.startsWith(shared)) return false;
  if (/^server\/(?:app|error)\.vue$/.test(file)) return true;
  if (!/^server\/(?:components|composables|layouts|pages|plugins|middleware|shared|utils)\//.test(file) ||
      !sourceExtension.test(file)) return false;
  // Validate a page such as [id].vue by its route segment and source extension separately.
  return file.replace(sourceExtension, '').split('/').every((part) =>
    part !== '.' && part !== '..' && pathSegment.test(part));
}

/** Each area owns one manifest; every entry names an existing UI source exactly once. */
export async function readConsumerManifests(rootDirectory) {
  const directory = join(rootDirectory, consumerManifestDirectory);
  const entries = await readdir(directory, { withFileTypes: true });
  if (!entries.length) throw new Error('Missing final consumer manifests');
  const consumers = new Set();
  const canonicalRoot = await realpath(rootDirectory);
  for (const entry of entries.sort((a, b) => a.name.localeCompare(b.name))) {
    if (!entry.isFile() || !/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*\.json$/.test(entry.name)) {
      throw new Error(`Invalid final consumer manifest: ${entry.name}`);
    }
    const manifest = JSON.parse(await readFile(join(directory, entry.name), 'utf8'));
    if (!manifest || typeof manifest !== 'object' || Array.isArray(manifest) ||
        Object.keys(manifest).sort().join(',') !== 'area,consumers' ||
        manifest.area !== entry.name.slice(0, -5) || !Array.isArray(manifest.consumers)) {
      throw new Error(`Invalid final consumer manifest: ${entry.name}`);
    }
    for (const file of manifest.consumers) {
      if (!isConsumerPath(file)) {
        throw new Error(`Invalid final consumer path in ${entry.name}: ${String(file)}`);
      }
      if (consumers.has(file)) throw new Error(`Duplicate final consumer: ${file}`);
      const path = join(rootDirectory, file);
      if (!await stat(path).then((entry) => entry.isFile()).catch(() => false)) {
        throw new Error(`Missing final consumer: ${file}`);
      }
      const canonical = await realpath(path);
      if (!canonical.startsWith(`${canonicalRoot}/`)) throw new Error(`Final consumer escapes root: ${file}`);
      if (canonical !== join(canonicalRoot, file)) throw new Error(`Final consumer path uses a symlink: ${file}`);
      consumers.add(file);
    }
  }
  return consumers;
}

export const finalConsumers = await readConsumerManifests(root);

// A binding itself may be named `from`. Only a top-level `from` followed by a
// literal introduces the module specifier, outside named import/export braces.
function moduleFrom(tokens, start) {
  let braces = 0;
  for (let index = start; index < tokens.length; index++) {
    const token = tokens[index];
    if (!braces && (token === ';' || token === 'import' || token === 'export')) break;
    if (!braces && token === 'from' && literal(tokens[index + 1])) return index;
    if (token === '{') braces++;
    if (token === '}') {
      if (!braces) break;
      braces--;
    }
  }
  return -1;
}

function namedBindings(tokens) {
  const names = [];
  for (let index = 0; index < tokens.length;) {
    const end = tokens.indexOf(',', index);
    const binding = tokens.slice(index, end === -1 ? tokens.length : end);
    if (binding[0] === 'type' && binding.length > 1 && binding[1] !== 'as') binding.shift();
    if (binding.length) names.push({ imported: binding[0], local: binding.at(-1) });
    if (end === -1) break;
    index = end + 1;
  }
  return names;
}

function identityBinding(tokens, index) {
  const name = tokens[index];
  const next = tokens[index + 1];
  return /^[A-Za-z_$][\w$]*$/.test(name ?? '') &&
    (next === undefined || next === ';' || next === ',') ? name : undefined;
}

function moduleSyntax(source) {
  const imports = [];
  const reexports = new Set();
  function scan({ tokens, expressions }) {
    const bindings = new Map();
    const exported = new Set();
    const aliases = new Map();
    for (let index = 0; index < tokens.length; index++) {
      const token = tokens[index];
      if (token === 'import' && tokens[index - 1] !== '.' &&
          tokens[index + 1] !== '(' && tokens[index + 1] !== '.' && !literal(tokens[index + 1])) {
        const from = moduleFrom(tokens, index + 1);
        if (from === -1) continue;
        const target = specifier(tokens[from + 1]);
        imports.push(target);
        const clause = tokens.slice(index + 1, from);
        if (clause[0] === 'type' && clause.length > 1 && clause[1] !== ',') clause.shift();
        if (clause[0] !== '{' && clause[0] !== '*') bindings.set(clause[0], target);
        const star = clause.indexOf('*');
        if (star !== -1 && clause[star + 1] === 'as') bindings.set(clause[star + 2], target);
        const open = clause.indexOf('{');
        if (open !== -1) {
          for (const { local } of namedBindings(clause.slice(open + 1, clause.lastIndexOf('}')))) bindings.set(local, target);
        }
      } else if (['import', 'require'].includes(token) && tokens[index - 1] !== '.') {
        const next = index + (tokens[index + 1] === '(' ? 2 : 1);
        if (literal(tokens[next])) imports.push(specifier(tokens[next]));
      } else if (token === 'export') {
        let next = index + 1;
        if (tokens[next] === 'type') next++;
        if (['{', '*'].includes(tokens[next])) {
          const from = moduleFrom(tokens, next);
          if (from !== -1) {
            const target = specifier(tokens[from + 1]);
            imports.push(target);
            reexports.add(target);
          } else if (tokens[next] === '{') {
            const close = tokens.indexOf('}', next);
            for (const { imported } of namedBindings(tokens.slice(next + 1, close))) exported.add(imported);
          }
        } else if (tokens[next] === 'default') {
          const binding = identityBinding(tokens, next + 1);
          if (binding) exported.add(binding);
        } else if (tokens[index + 1] === 'type') exported.add(tokens[next]);
        else if (['const', 'let', 'var'].includes(tokens[next])) exported.add(tokens[next + 1]);
      }
      // Only plain identity aliases forward bindings. Calls and other
      // expressions produce values rather than re-exporting their inputs.
      if (['const', 'let', 'var', 'type'].includes(token) && tokens[index + 2] === '=') {
        const binding = identityBinding(tokens, index + 3);
        if (binding) aliases.set(tokens[index + 1], binding);
      }
    }
    for (const name of exported) {
      const seen = new Set();
      let binding = name;
      while (!bindings.has(binding) && aliases.has(binding) && !seen.has(binding)) {
        seen.add(binding);
        binding = aliases.get(binding);
      }
      if (bindings.has(binding)) reexports.add(bindings.get(binding));
    }
    for (const expression of expressions) scan(expression);
  }
  scan(tokenize(source));
  return { imports, reexports };
}

export function moduleImports(source) {
  return moduleSyntax(source).imports;
}

function namespace(file) {
  if (neutral.has(file)) return 'neutral';
  if (file.startsWith('server/server/')) return 'backend';
  if (file.startsWith(shared) || file === 'server/composables/request.ts') return 'final';
  return 'consumer';
}

export const removedApi = /\$(?:apiFetch|dropFetch)\b|\b(?:api\/transition\b|transition-request\b|web-api\/transition\b)/;
const removedPaths = ['server/shared/api/transition', 'server/composables/transition-request.ts', 'tools/web-api/transition'];

function removedPathReference(rootDirectory, file, value) {
  return removedApi.test(value) ||
    (value.startsWith('.') && removedApi.test(relative(rootDirectory, resolve(dirname(file), value))));
}

function removedFileReference(rootDirectory, file, { tokens, expressions }) {
  for (const token of tokens) {
    if (!literal(token)) continue;
    const value = specifier(token);
    if (/^(?:\.\.?\/|[/#@~]|(?:server|tools)\/)[^\s"'\x60]+$/.test(value) &&
        removedPathReference(rootDirectory, file, value)) return value;
  }
  for (const expression of expressions) {
    const value = removedFileReference(rootDirectory, file, expression);
    if (value) return value;
  }
}

async function checkTooling(rootDirectory) {
  const files = (await Promise.all(['.gitea/workflows', 'tools'].map((dir) => filesBelow(join(rootDirectory, dir))))).flat();
  for (const file of files.filter((path) => sourceExtension.test(path) || /\.ya?ml$/.test(path))) {
    const name = relative(rootDirectory, file);
    if (name === 'tools/web-api/check-boundaries.mjs') continue;
    const source = await readFile(file, 'utf8');
    if (!name.includes('/test/') && removedApi.test(source)) {
      throw new Error(`Removed API reference: ${name}`);
    }
    if (!sourceExtension.test(file)) continue;
    for (const target of moduleImports(source)) {
      if (removedPathReference(rootDirectory, file, target)) {
        throw new Error(`Removed API import in ${name}: ${target}`);
      }
    }
    // These marked lines pass deleted paths as data to the rejection fixtures.
    // Scan executable imports above even on marked lines.
    const checked = name === 'tools/web-api/test/boundaries.test.mjs'
      ? source.replace(/^.*\/\/ Removed API fixture input\.$/gm, '')
      : source;
    const reference = removedFileReference(rootDirectory, file, tokenize(checked));
    if (reference) throw new Error(`Removed API file reference in ${name}: ${reference}`);
  }
}

export function checkImportBoundary(file, target, consumers = finalConsumers) {
  if (removedApi.test(file) || removedApi.test(target)) {
    throw new Error(`Removed API reference: ${file} -> ${target}`);
  }
  const from = namespace(file);
  const to = namespace(target);
  if (to === 'backend' && from !== 'backend') {
    throw new Error(`Backend import in ${file}: ${target}`);
  }
  if (from === 'neutral' && to === 'final') {
    throw new Error(`API namespace crossing: ${file} -> ${target}`);
  }
  if (from === 'consumer' && to === 'final' && !consumers.has(file)) {
    throw new Error(`Final API consumer is not allowlisted: ${file} -> ${target}`);
  }
}

export function resolveLocalImport(rootDirectory, file, specifier) {
  for (const alias of ['~~/', '@@/', '~/', '@/']) {
    if (specifier.startsWith(alias)) return resolve(rootDirectory, 'server', specifier.slice(alias.length));
  }
  if (specifier.startsWith('#shared/')) return resolve(rootDirectory, 'server/shared', specifier.slice(8));
  if (specifier.startsWith('.')) return resolve(dirname(file), specifier);
  // Known virtual UI modules cannot name either API. Scoped npm packages are
  // ordinary imports, but an unrecognised alias must never hide an API path.
  if (/^[~$]|^@@/.test(specifier) || specifier.startsWith('#') && !virtualModules.has(specifier) ||
      /(?:^|[\/@#$~])(?:shared\/api|composables\/(?:transition-)?request)(?:[/.]|$)/.test(specifier) ||
      /^@(?:api|registry|transition|shared|composables)(?:\/|$)/.test(specifier) ||
      specifier.startsWith('@') && !/^@[^/]+\/[^/]+/.test(specifier)) {
    throw new Error(`Unsupported API alias in ${relative(rootDirectory, file)}: ${specifier}`);
  }
  return undefined;
}

function moduleCandidates(base) {
  const substitutions = {
    '.js': ['.ts', '.tsx', '.vue'],
    '.mjs': ['.mts', '.ts', '.tsx', '.vue'],
    '.cjs': ['.cts', '.ts', '.tsx', '.vue'],
    '.jsx': ['.tsx', '.ts', '.vue'],
  };
  const extension = /\.[^/.]+$/.exec(base)?.[0];
  if (substitutions[extension]) {
    const stem = base.slice(0, -extension.length);
    return [...substitutions[extension].map((suffix) => stem + suffix), base];
  }
  const extensions = ['.ts', '.tsx', '.mts', '.cts', '.vue', '.js', '.mjs', '.cjs'];
  return [base, ...extensions.map((suffix) => base + suffix), ...extensions.map((suffix) => join(base, `index${suffix}`))];
}

async function localModule(base) {
  for (const candidate of moduleCandidates(base)) {
    if (await stat(candidate).then((entry) => entry.isFile()).catch(() => false)) return candidate;
  }
  return undefined;
}

export async function checkBoundaries(rootDirectory = root) {
  for (const name of removedPaths) {
    if (await stat(join(rootDirectory, name)).then(() => true, (error) => {
      if (error.code === 'ENOENT') return false;
      throw error;
    })) throw new Error(`Removed API path: ${name}`);
  }
  await checkTooling(rootDirectory);
  // Missing adapters are a broken boundary, even when no import references them.
  for (const file of adapters) await readFile(join(rootDirectory, file), 'utf8');
  const consumers = await readConsumerManifests(rootDirectory);
  const files = new Set((await Promise.all(sourceDirectories.map((directory) => filesBelow(join(rootDirectory, 'server', directory))))).flat());
  for (const name of ['app.vue', 'error.vue']) {
    const file = join(rootDirectory, 'server', name);
    if (await stat(file).then((entry) => entry.isFile()).catch(() => false)) files.add(file);
  }
  const modules = new Map();
  const resolutions = new Map();
  async function loadModule(file) {
    if (modules.has(file)) return modules.get(file);
    const loading = (async () => {
      const name = relative(rootDirectory, file);
      const source = await readFile(file, 'utf8');
      if (removedApi.test(name) || removedApi.test(source)) {
        throw new Error(`Removed API reference: ${name}`);
      }
      // Nuxt auto-imports must obey the same allowlist as explicit imports.
      if (/\$registryFetch\b/.test(source) && !['final', 'backend'].includes(namespace(name)) && !consumers.has(name)) {
        throw new Error(`Final API consumer is not allowlisted: ${name}`);
      }
      const syntax = moduleSyntax(source);
      const imports = [];
      const reexports = [];
      for (const specifier of syntax.imports) {
        const base = resolveLocalImport(rootDirectory, file, specifier);
        if (!base) continue;
        if (!resolutions.has(base)) resolutions.set(base, localModule(base));
        const target = await resolutions.get(base);
        if (!target) {
          const candidates = moduleCandidates(base);
          const lexical = /\.[cm]?[jt]sx?$/.test(base) ? candidates[0] : `${base}.ts`;
          checkImportBoundary(name, relative(rootDirectory, lexical), consumers);
          if (name.startsWith(shared) || base.startsWith(join(rootDirectory, shared)) || adapters.has(name)) {
            throw new Error(`Missing imported module in ${name}: ${specifier}`);
          }
          continue;
        }
        checkImportBoundary(name, relative(rootDirectory, target), consumers);
        imports.push(target);
        if (syntax.reexports.has(specifier)) reexports.push(target);
      }
      return { imports, reexports };
    })();
    modules.set(file, loading);
    return loading;
  }
  for (const file of [...files].filter((file) => /\.(?:vue|[cm]?[jt]sx?)$/.test(file))) {
    const name = relative(rootDirectory, file);
    const { imports } = await loadModule(file);
    const seen = new Set();
    async function checkReexports(target) {
      if (seen.has(target)) return;
      seen.add(target);
      checkImportBoundary(name, relative(rootDirectory, target), consumers);
      if (!/\.(?:vue|[cm]?[jt]sx?)$/.test(target)) return;
      const { reexports } = await loadModule(target);
      for (const forwarded of reexports) await checkReexports(forwarded);
    }
    for (const target of imports) await checkReexports(target);
  }
  return files.size;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  checkBoundaries().then((count) => console.log(`API import boundaries checked across ${count} files.`))
    .catch((error) => { console.error(error.message); process.exitCode = 1; });
}
