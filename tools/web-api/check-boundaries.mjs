// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { readFile, readdir, stat } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const shared = 'server/shared/api/';
const neutral = new Set(['error.ts', 'error-codes.ts', 'dec64.ts'].map((name) => shared + name));
// Adapter points retain the existing fetch API and transport during migration.
const adapters = new Set(['server/composables/transition-request.ts', 'server/composables/browser-transport.ts']);

export async function sourceFiles(directory) {
  const entries = await readdir(directory, { withFileTypes: true }).catch((error) => {
    if (error.code === 'ENOENT') return [];
    throw error;
  });
  return (await Promise.all(entries.map((entry) => entry.isDirectory()
    ? sourceFiles(join(directory, entry.name)) : [join(directory, entry.name)]))).flat().sort();
}

export function moduleImports(source) {
  const code = source.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
  return [...code.matchAll(/\b(?:from\s*|import\s*(?:\(\s*)?|export\s*\*\s*from\s*)["']([^"']+)["']/g)].map((match) => match[1]);
}

function namespace(file) {
  if (neutral.has(file)) return 'neutral';
  if (file.startsWith(`${shared}transition/`) || adapters.has(file)) return 'transition';
  if (file.startsWith(shared) || file === 'server/composables/request.ts') return 'final';
  return 'neutral';
}

export function checkImportBoundary(file, target) {
  const from = namespace(file);
  const to = namespace(target);
  if (from === 'final' && to === 'transition' || from === 'transition' && to === 'final' ||
      neutral.has(file) && to !== 'neutral') {
    throw new Error(`API namespace crossing: ${file} -> ${target}`);
  }
}

async function localModule(root, file, specifier) {
  const base = specifier.startsWith('~/') || specifier.startsWith('@/')
    ? join(root, 'server', specifier.slice(2)) : resolve(dirname(file), specifier);
  for (const candidate of [base, `${base}.ts`, `${base}.mjs`, join(base, 'index.ts')]) {
    if (await stat(candidate).then((entry) => entry.isFile()).catch(() => false)) return candidate;
  }
  throw new Error(`Missing imported module in ${relative(root, file)}: ${specifier}`);
}

export async function checkBoundaries(rootDirectory = root) {
  const entries = new Set([...adapters, 'server/composables/request.ts']);
  const files = [...await sourceFiles(join(rootDirectory, shared)), ...[...entries].map((file) => join(rootDirectory, file))];
  for (const file of files.filter((file) => /\.(?:ts|mjs)$/.test(file))) {
    const source = await readFile(file, 'utf8').catch((error) => {
      if (error.code === 'ENOENT' && entries.has(relative(rootDirectory, file))) return '';
      throw error;
    });
    for (const specifier of moduleImports(source)) {
      if (!specifier.startsWith('.') && !/^[~@]\//.test(specifier)) continue;
      const target = await localModule(rootDirectory, file, specifier);
      checkImportBoundary(relative(rootDirectory, file), relative(rootDirectory, target));
    }
  }
  return files.length;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  checkBoundaries().then((count) => console.log(`API import boundaries checked across ${count} files.`))
    .catch((error) => { console.error(error.message); process.exitCode = 1; });
}
