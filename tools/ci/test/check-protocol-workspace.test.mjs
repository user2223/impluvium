import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { evidence } from './protocol-fixture.mjs';
import { attest } from './protocol-source-fixture.mjs';
import { gitObject } from '../protocol-source.mjs';
import { hash } from '../protocol-contract.mjs';
import { workspacePaths } from '../protocol-workspace.mjs';
import { workspaceRequirements } from '../protocol-requirements.mjs';
import { check, legacyIssues } from '../check-protocol-graph.mjs';
import { writeContract } from '../write-protocol-contract.mjs';

function fixture(t, configure = () => {}) {
  const value = evidence(t), manifest = path.join(value.root, 'legacy/Cargo.toml');
  mkdirSync(path.dirname(manifest)); writeFileSync(manifest, '[package]\nname = "legacy"\nversion = "1.0.0"\n');
  value.metadata.packages.push({ id: 'legacy', name: 'legacy', version: '1.0.0', source: null, manifest_path: manifest,
    features: { transport: ['blake3/std'] }, dependencies: [
      { name: 'blake3', rename: null, kind: null, target: null, optional: false, uses_default_features: false, features: ['std'] },
    ] });
  value.metadata.workspace_members.push('legacy');
  value.metadata.resolve.nodes.push({ id: 'legacy', features: [], dependencies: ['blake'], deps: [
    { name: 'blake3', pkg: 'blake', dep_kinds: [{ kind: null, target: null }] },
  ] });
  configure(value);
  const source = attest(value.root), raw = path.join(value.input, 'all.json'), workspace = path.join(value.input, 'workspace.json');
  const requirements = workspaceRequirements(value.metadata, value.root);
  const report = { version: 3, scope: 'all-targets-conservative', root: value.root, source, sourceSha: source.commit, baseSha: source.commit,
    lockSha256: hash(readFileSync(path.join(value.root, 'Cargo.lock'))), requirements,
    paths: workspacePaths(value.metadata, 'all', value.root, value.data, source), metadata: {} };
  value.data.legacy = { baseSha: source.commit, exceptions: report.paths, requirements };
  writeFileSync(value.contractFile, JSON.stringify(value.data));
  const save = () => {
    const bytes = JSON.stringify(value.metadata); writeFileSync(raw, bytes);
    report.metadata.all = { file: raw, sha256: hash(Buffer.from(bytes)), arguments: ['metadata', '--locked', '--offline', '--all-features', '--format-version=1'] };
    writeFileSync(workspace, JSON.stringify(report));
  };
  save();
  return { ...value, report, workspace, save, options: { root: value.root, contract: value.contractFile, workspace, 'source-sha': source.commit } };
}
test('complete workspace proof replays paths and declared requirements', t => assert.deepEqual(check(fixture(t).options), []));
test('complete workspace proof checks the classified engine product source', t => {
  const value = fixture(t, ({ root, data, metadata }) => {
    const name = 'impluvium-engine';
    const manifest = path.join(root, data.enginePackages[name].manifest);
    const source = path.join(path.dirname(manifest), 'src/lib.rs');
    mkdirSync(path.dirname(source), { recursive: true });
    writeFileSync(manifest, '[package]\nname = "impluvium-engine"\nversion = "1.0.0"\nlicense = "0BSD"\n');
    writeFileSync(source, 'fn probe() { panic!(); }\n');
    metadata.packages.push({ id: name, name, version: '1.0.0', source: null, manifest_path: manifest, features: {}, dependencies: [] });
    metadata.workspace_members.push(name);
    metadata.resolve.nodes.push({ id: name, features: [], dependencies: [], deps: [] });
  });
  assert.match(check(value.options).join('\n'), /engine\/crates\/engine\/src\/lib.rs:1: forbidden panic/);
});
test('complete workspace proof rejects a target-specific logging alias in a tools member', t => {
  const value = fixture(t, ({ root, metadata }) => {
    const name = 'tool', manifest = path.join(root, 'tools/tool/Cargo.toml');
    mkdirSync(path.dirname(manifest), { recursive: true });
    writeFileSync(manifest, '[package]\nname = "tool"\nversion = "1.0.0"\n' +
      '[target."cfg(windows)".dependencies]\nlegacy.workspace = true\n');
    metadata.packages.push({ id: name, name, version: '1.0.0', source: null, manifest_path: manifest, features: {},
      dependencies: [{ name: 'env_logger', rename: 'legacy', target: 'cfg(windows)', kind: null,
        optional: false, uses_default_features: true, features: [] }] });
    metadata.workspace_members.push(name);
    metadata.resolve.nodes.push({ id: name, features: [], dependencies: [], deps: [] });
  });
  assert.match(check(value.options).join('\n'), /tools\/tool\/Cargo.toml:5: forbidden logging dependency legacy \(package env_logger\).*cfg\(windows\)/);
});
test('same tree with another expected commit rejects workspace evidence and contract writing', t => {
  const value = fixture(t), raw = Buffer.from(value.report.source.commitObject, 'base64');
  const other = gitObject('commit', Buffer.concat([raw, Buffer.from('Different commit message\n')]));
  assert.throws(() => check({ ...value.options, 'source-sha': other }), /source commit differs from expected/);
  for (const expected of [{ 'source-sha': other, 'base-sha': value.report.baseSha }, { 'source-sha': value.report.sourceSha, 'base-sha': other }]) {
    assert.throws(() => writeContract({ root: value.root, contract: value.contractFile, captures: '/unused', base: value.workspace,
      current: value.workspace, out: path.join(value.input, 'review.json'), ...expected }), /review a real base/);
  }
});
test('workspace requirements are replayed from raw metadata before checking the frozen requests', t => {
  const value = fixture(t);
  value.metadata.packages.at(-1).features.transport.push('blake3/new'); value.save();
  assert.throws(() => check(value.options), /requirements differ from raw declarations/);
  value.report.requirements = workspaceRequirements(value.metadata, value.root); value.save();
  assert.match(check(value.options).join('\n'), /legacy requirement added or expanded/);
});
test('a missing requirements baseline explicitly requires recapture', t => {
  const value = fixture(t); value.data.legacy.requirements = null;
  writeFileSync(value.contractFile, JSON.stringify(value.data));
  assert.throws(() => check(value.options), /requirements need recapture/);
});

test('the legacy path comparison allows product version changes at the root and along the path', t => {
  const { data, report } = fixture(t);
  const productPath = {
    root: 'desktop/src-tauri/Cargo.toml',
    path: [{ name: 'impluvium', version: '0.4.0', source: null }, { name: 'remote', version: '0.1.0', source: null },
      { name: 'ring', version: '0.17.14', source: 'registry' }],
    edges: [{ alias: 'remote', kind: 'normal', target: null }, { alias: 'ring', kind: 'normal', target: null }],
    target: 'all', reason: 'package:ring', removalOwner: 'desktop client migration',
  };
  data.legacy.exceptions = [productPath, { ...productPath, root: 'desktop/src-tauri/remote/Cargo.toml',
    path: productPath.path.slice(1), edges: productPath.edges.slice(1) }];
  report.paths = structuredClone(data.legacy.exceptions);
  for (const item of report.paths) {
    for (const pkg of item.path.slice(0, -1)) pkg.version = '0.1.0-dev.1';
  }
  assert.deepEqual(legacyIssues(data, report), []);
  report.paths[0].path.at(-1).version = '0.17.15';
  assert.match(legacyIssues(data, report).join('\n'), /workspace legacy paths differ/);
});

test('the legacy path comparison still checks other local versions and same-name registry versions', t => {
  const { data, report } = fixture(t);
  for (const pkg of [{ name: 'games', version: '0.1.0', source: null },
    { name: 'remote', version: '0.1.0', source: 'registry+https://github.com/rust-lang/crates.io-index' }]) {
    data.legacy.exceptions = [{
      root: 'desktop/src-tauri/Cargo.toml',
      path: [{ name: 'impluvium', version: '0.4.0', source: null }, pkg,
        { name: 'ring', version: '0.17.14', source: 'registry' }],
      edges: [{ alias: pkg.name, kind: 'normal', target: null }, { alias: 'ring', kind: 'normal', target: null }],
      target: 'all', reason: 'package:ring', removalOwner: 'desktop client migration',
    }];
    report.paths = structuredClone(data.legacy.exceptions);
    report.paths[0].path[1].version = '0.1.1';
    assert.match(legacyIssues(data, report).join('\n'), /workspace legacy paths differ/);
  }
});
