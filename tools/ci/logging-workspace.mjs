import path from 'node:path';
import { plainObject } from './common.mjs';
import { toml } from './toml.mjs';

const bridge = 'engine/crates/impl-log/Cargo.toml';
const legacyBackends = new Map([
  ['log4rs', { name: 'impluvium', file: 'desktop/src-tauri/Cargo.toml', until: 'desktop logging migration' }],
  ['simple_logger', { name: 'torrential', file: 'torrential/Cargo.toml', until: 'depot logging migration' }],
]);

// Exceptions identify exactly one member and its existing unconditional edge.
// Remove the desktop entries with the desktop logging migration and the depot
// entry with the depot logging migration.
const legacyLog = new Map([
  ['desktop/src-tauri/Cargo.toml', 'impluvium'],
  ['desktop/src-tauri/client/Cargo.toml', 'client'],
  ['desktop/src-tauri/database/Cargo.toml', 'database'],
  ['desktop/src-tauri/download_manager/Cargo.toml', 'download_manager'],
  ['desktop/src-tauri/games/Cargo.toml', 'games'],
  ['desktop/src-tauri/process/Cargo.toml', 'process'],
  ['desktop/src-tauri/remote/Cargo.toml', 'remote'],
  ['desktop/src-tauri/utils/Cargo.toml', 'utils'],
  ['torrential/Cargo.toml', 'torrential'],
]);

const backends = new Set([
  'env_logger', 'femme', 'fern', 'flexi_logger', 'log4rs', 'logforth', 'pretty_env_logger',
  'simple_logger', 'slog', 'slog-async', 'slog-term', 'stderrlog', 'tracing-appender',
]);
const bridgePackages = new Set(['tracing-log', 'tracing-subscriber']);
const unconditional = dep => dep.rename === null && (dep.kind === null || dep.kind === 'normal') &&
  dep.target === null && dep.optional === false;

function memberFile(root, pkg) {
  return path.relative(root, pkg.manifest_path).split(path.sep).join('/');
}

// Cargo serializes cfg expressions with normalized whitespace in metadata.
const targetKey = target => target.startsWith('cfg(')
  ? target.replace(/"(?:[^"\\]|\\.)*"|\s+/g, token => token.trim())
  : target;

function declarationKeys(manifest, target, table, alias) {
  if (target === null) return [[table, alias]];
  const expected = targetKey(target);
  const keys = Object.keys(manifest.data.target ?? {}).filter(key => targetKey(key) === expected &&
    Object.hasOwn(manifest.data.target[key]?.[table] ?? {}, alias));
  return (keys.length ? keys : [target]).map(key => ['target', key, table, alias]);
}

function allowedDependency(pkg, file, dep) {
  if (bridgePackages.has(dep.name)) return pkg.name === 'impl-log' && file === bridge && unconditional(dep);
  if (!backends.has(dep.name) && dep.name !== 'log') return true;
  if (dep.name === 'log' && dep.kind === 'dev') return dep.rename === null && dep.target === null;
  if (!unconditional(dep)) return false;
  if (dep.name === 'log') return legacyLog.get(file) === pkg.name;
  const legacy = legacyBackends.get(dep.name);
  return legacy?.file === file && legacy.name === pkg.name;
}

function legacyBackendIssues(metadata, root, members) {
  const parents = new Map();
  for (const node of metadata.resolve.nodes) for (const edge of node.deps) {
    if (!parents.has(edge.pkg)) parents.set(edge.pkg, new Set());
    parents.get(edge.pkg).add(node.id);
  }
  const issues = [];
  for (const pkg of metadata.packages) {
    const legacy = legacyBackends.get(pkg.name);
    if (!legacy) continue;
    const direct = parents.get(pkg.id) ?? new Set();
    const indirect = new Set();
    for (const parent of direct) {
      for (const ancestor of parents.get(parent) ?? []) indirect.add(ancestor);
    }
    for (const parent of indirect) {
      for (const ancestor of parents.get(parent) ?? []) indirect.add(ancestor);
    }
    for (const parent of new Set([...direct, ...indirect])) {
      const member = members.get(parent);
      if (!member) continue;
      const file = memberFile(root, member);
      if (member.name === legacy.name && file === legacy.file && !indirect.has(parent)) continue;
      issues.push({ code: 'logging-dependency', file, line: 1,
        message: `legacy ${pkg.name} is confined to its existing path until the ${legacy.until}` });
    }
  }
  return issues;
}

export function loggingIssues(metadata, root) {
  const memberIds = new Set(metadata.workspace_members);
  const members = new Map(metadata.packages.filter(pkg => memberIds.has(pkg.id)).map(pkg => [pkg.id, pkg]));
  const issues = [];
  for (const pkg of members.values()) {
    const file = memberFile(root, pkg);
    const seen = new Set();
    let manifest;
    for (const dep of pkg.dependencies) {
      const alias = dep.rename ?? dep.name;
      if (dep.name !== 'tracing' && alias !== 'tracing' && allowedDependency(pkg, file, dep)) continue;
      manifest ??= toml(pkg.manifest_path);
      const table = dep.kind === 'dev' ? 'dev-dependencies' : dep.kind === 'build' ? 'build-dependencies' : 'dependencies';
      const location = `${table}${dep.target === null ? '' : ' for ' + dep.target}`;
      for (const keys of declarationKeys(manifest, dep.target, table, alias)) {
        const declaration = JSON.stringify([dep.name, ...keys]);
        if (seen.has(declaration)) continue;
        seen.add(declaration);
        const line = manifest.entries.find(entry => keys.every((key, index) => entry.keys[index] === key))?.line ?? 1;
        let message;
        if (alias === 'tracing' && dep.name !== 'tracing') {
          message = `dependency tracing in ${location} resolves to ${dep.name}, expected package tracing`;
        } else if (alias === 'tracing') {
          const tracing = keys.reduce((entry, key) => entry?.[key], manifest.data);
          if (plainObject(tracing) && tracing.workspace === true) continue;
          message = `declare tracing.workspace = true in ${location}`;
        } else {
          const name = alias === dep.name ? dep.name : `${alias} (package ${dep.name})`;
          message = `forbidden logging dependency ${name} in ${location}`;
        }
        issues.push({ code: 'logging-dependency', file, line, message });
      }
    }
  }
  return [...issues, ...legacyBackendIssues(metadata, root, members)];
}
