import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { mkdirSync, writeFileSync } from 'node:fs';
import { loggingIssues } from '../logging-workspace.mjs';
import { requirementIssues, workspaceRequirements } from '../protocol-requirements.mjs';
import { temporary } from './helpers.mjs';

const inheritedTracing = '[dependencies]\ntracing.workspace = true\n';
const tracingDep = () => ({
  name: 'tracing', rename: null, target: null, kind: null,
  optional: false, uses_default_features: false, features: ['std'],
});
const logger = (name, overrides = {}) => ({ ...tracingDep(), name, features: [], ...overrides });

function fixture(t) {
  const root = temporary(t);
  const metadata = { workspace_members: [], packages: [], resolve: { nodes: [] } };
  const manifest = (file, source) => {
    const absolute = path.join(root, file);
    mkdirSync(path.dirname(absolute), { recursive: true });
    writeFileSync(absolute, source);
    return absolute;
  };
  manifest('Cargo.toml', '[workspace.dependencies]\n' +
    'tracing = { version = "=0.1.44", default-features = false, features = ["std"] }\n' +
    'trace = { package = "tracing", version = "=0.1.44" }\n' +
    'legacy = { package = "env_logger", version = "0.11" }\n');
  const packageNode = (id, name, file, source, dependencies = []) => {
    const pkg = { id, name, source, manifest_path: file, dependencies, features: {} };
    metadata.packages.push(pkg);
    metadata.resolve.nodes.push({ id, deps: [] });
    return pkg;
  };
  const member = (file, name, source = inheritedTracing, dependencies = [tracingDep()]) => {
    metadata.workspace_members.push(file);
    return packageNode(file, name, manifest(file, `[package]\nname = "${name}"\n${source}`), null, dependencies);
  };
  const external = name => packageNode(name, name, path.join(root, 'registry', name, 'Cargo.toml'), 'registry');
  const edge = (parent, child) => metadata.resolve.nodes.find(node => node.id === parent.id).deps.push({ pkg: child.id });
  return { root, metadata, member, external, edge, check: () => loggingIssues(metadata, root) };
}

test('a workspace member without tracing passes the logging check', t => {
  const { member, check } = fixture(t);
  member('tools/no-tracing/Cargo.toml', 'no-tracing', '[dependencies]\nexample = "1"\n', [logger('example')]);
  assert.deepEqual(check(), []);
});

test('tracing can be inherited in normal, dev, build, and target dependency tables', t => {
  const { member, check } = fixture(t);
  member('tools/good/Cargo.toml', 'good', inheritedTracing +
    '[dev-dependencies]\ntracing = { workspace = true, features = ["attributes"] }\n' +
    '[build-dependencies.tracing]\nworkspace = true\n' +
    '[target."cfg( windows )".dependencies]\ntracing.workspace = true\n', [
    tracingDep(), { ...tracingDep(), kind: 'dev', features: ['std', 'attributes'] },
    { ...tracingDep(), kind: 'build' }, { ...tracingDep(), target: 'cfg(windows)' },
  ]);
  assert.deepEqual(check(), []);
});

test('tracing without inheritance is rejected in each dependency table', t => {
  const { member, check } = fixture(t);
  member('apps/pinned/Cargo.toml', 'pinned', '[dependencies]\ntracing = "=0.1.44"\n');
  member('apps/dev/Cargo.toml', 'dev', '[dev-dependencies]\ntracing = "=0.1.44"\n',
    [{ ...tracingDep(), kind: 'dev' }]);
  member('tools/build/Cargo.toml', 'build', '[build-dependencies.tracing]\nversion = "=0.1.44"\n',
    [{ ...tracingDep(), kind: 'build' }]);
  member('tools/target/Cargo.toml', 'target', inheritedTracing +
    '[target."cfg(windows)".build-dependencies]\ntracing.workspace = true\n' +
    '[target."cfg( windows )".build-dependencies]\ntracing = "=0.1.44"\n',
    [tracingDep(), { ...tracingDep(), kind: 'build', target: 'cfg(windows)' }]);
  assert.deepEqual(check().map(({ file, line, message }) => [file, line, message]), [
    ['apps/pinned/Cargo.toml', 4, 'declare tracing.workspace = true in dependencies'],
    ['apps/dev/Cargo.toml', 4, 'declare tracing.workspace = true in dev-dependencies'],
    ['tools/build/Cargo.toml', 4, 'declare tracing.workspace = true in build-dependencies'],
    ['tools/target/Cargo.toml', 8, 'declare tracing.workspace = true in build-dependencies for cfg(windows)'],
  ]);
});

test('resolved package names expose inherited aliases and target-dependent loggers outside crates', t => {
  const { member, check } = fixture(t);
  member('tools/alias/Cargo.toml', 'alias', inheritedTracing + 'legacy.workspace = true\n',
    [tracingDep(), logger('env_logger', { rename: 'legacy' })]);
  member('apps/target/Cargo.toml', 'target', inheritedTracing +
    '[target."cfg(windows)".build-dependencies]\nhelper = { package = "slog", version = "2" }\n',
    [tracingDep(), logger('slog', { rename: 'helper', target: 'cfg(windows)', kind: 'build' })]);
  member('tools/direct/Cargo.toml', 'direct', inheritedTracing + 'old = { package = "log", version = "0.4" }\n',
    [tracingDep(), logger('log', { rename: 'old' })]);
  member('apps/dev/Cargo.toml', 'dev', inheritedTracing + '[dev-dependencies]\nlog = "0.4"\n',
    [tracingDep(), logger('log', { kind: 'dev' })]);
  member('apps/dev-target/Cargo.toml', 'dev-target', inheritedTracing +
    '[target."cfg(windows)".dev-dependencies]\nlog = "0.4"\n',
    [tracingDep(), logger('log', { kind: 'dev', target: 'cfg(windows)' })]);
  member('apps/registry/Cargo.toml', 'registry', inheritedTracing + 'tracing-subscriber = "0.3"\n',
    [tracingDep(), logger('tracing-subscriber')]);
  member('tools/tracing-alias/Cargo.toml', 'tracing-alias', '[dependencies]\ntrace.workspace = true\n',
    [{ ...tracingDep(), rename: 'trace' }]);
  member('tools/tracing-shim/Cargo.toml', 'tracing-shim',
    '[dependencies]\ntracing = { package = "shim", path = "../shim" }\n',
    [logger('shim', { rename: 'tracing' })]);
  const issues = check();
  assert.deepEqual(issues.map(({ line }) => line), [5, 6, 5, 6, 5, 4, 4]);
  assert.match(issues[0].message, /legacy \(package env_logger\)/);
  assert.match(issues[1].message, /helper \(package slog\) in build-dependencies for cfg\(windows\)/);
  assert.match(issues[2].message, /old \(package log\)/);
  assert.match(issues[3].message, /forbidden logging dependency log in dev-dependencies for cfg\(windows\)/);
  assert.match(issues[4].message, /forbidden logging dependency tracing-subscriber/);
  assert.match(issues[5].message, /forbidden logging dependency trace \(package tracing\)/);
  assert.match(issues[6].message, /dependency tracing in dependencies resolves to shim/);
});

test('legacy logger exceptions are confined to the existing root and dependency edge', t => {
  const { member, external, edge, check } = fixture(t);
  const desktop = member('desktop/src-tauri/Cargo.toml', 'impluvium',
    inheritedTracing + 'log4rs = "1"\nlog = "0.4"\n', [tracingDep(), logger('log4rs'), logger('log')]);
  edge(desktop, external('log4rs'));
  assert.deepEqual(check(), []);
  member('apps/renamed/Cargo.toml', 'impluvium', inheritedTracing + 'log = "0.4"\n',
    [tracingDep(), logger('log')]);
  const tool = member('tools/wrapper/Cargo.toml', 'wrapper');
  edge(tool, desktop);
  desktop.dependencies.push(logger('log4rs', { target: 'cfg(unix)' }));
  const issues = check();
  assert.equal(issues.length, 3);
  assert.match(issues[0].message, /forbidden logging dependency log4rs.*cfg\(unix\)/);
  assert.equal(issues[1].file, 'apps/renamed/Cargo.toml');
  assert.match(issues[2].message, /confined to its existing path until the desktop logging migration/);
  assert.equal(issues[2].file, 'tools/wrapper/Cargo.toml');
});

test('an approved direct logger edge leaves a second route from the same root forbidden', t => {
  const { member, external, edge, check } = fixture(t);
  const desktop = member('desktop/src-tauri/Cargo.toml', 'impluvium', '[dependencies]\nlog4rs = "1"\n',
    [logger('log4rs')]);
  const backend = external('log4rs');
  edge(desktop, backend);
  assert.deepEqual(check(), []);
  const helper = external('helper');
  edge(desktop, helper);
  edge(helper, backend);
  assert.deepEqual(check(), [{
    code: 'logging-dependency', file: 'desktop/src-tauri/Cargo.toml', line: 1,
    message: 'legacy log4rs is confined to its existing path until the desktop logging migration',
  }]);
});

test('declaring tracing does not exempt a legacy member from the dependency ratchet', t => {
  const { member, metadata, root } = fixture(t);
  const pkg = member('tools/ratchet/Cargo.toml', 'ratchet', '[dependencies]\nexample = "1"\n', [logger('example')]);
  const before = workspaceRequirements(metadata, root);
  pkg.dependencies.push(tracingDep());
  const declared = workspaceRequirements(metadata, root);
  assert.match(requirementIssues(before, declared).join('\n'), /new declaration.*std/);
  pkg.dependencies.at(-1).features.push('attributes');
  assert.match(requirementIssues(declared, workspaceRequirements(metadata, root)).join('\n'), /added features.*attributes/);
});
