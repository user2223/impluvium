import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { engineDependencyIssues, engineSourceIssues } from '../engine-boundaries.mjs';
import { temporary } from './helpers.mjs';

const { enginePackages } = JSON.parse(readFileSync(new URL('../protocol-graph.json', import.meta.url), 'utf8'));

function sourceIssues(t, name, rust, target = 'src/lib.rs', kind = 'lib') {
  const root = temporary(t);
  const manifest = enginePackages[name].manifest;
  const file = path.posix.join(path.posix.dirname(manifest), target);
  mkdirSync(path.join(root, path.posix.dirname(file)), { recursive: true });
  writeFileSync(path.join(root, file), rust);
  const metadata = { packages: [{ name, source: null, manifest_path: path.join(root, manifest),
    targets: [{ kind: [kind], src_path: path.join(root, file) }] }] };
  return engineSourceIssues(metadata, root, enginePackages, { files: [{ path: file }] });
}

for (const rust of [
  'fn open() { let _ = std::fs::read("file"); }',
  'async fn publish() { let _ = std::fs::write("state.json", b"state"); }',
  'use std::{io, os::{unix::fs::FileExt}};',
  'use tokio::{fs as files, io};',
  'use std as system; fn open() { let _ = system::fs::read("file"); }',
  'fn open() { let _ = std::path::Path::exists(std::path::Path::new("file")); }',
]) test('engine file system boundary rejects ' + rust, t => {
  const issues = sourceIssues(t, 'impluvium-engine', '// Fixture\n' + rust);
  assert.equal(issues.length, 1);
  assert.equal(issues[0].line, 2);
  assert.match(issues[0].message, /direct file system access/);
});

for (const name of ['impluvium-engine', 'impluvium-protocol', 'impluvium-client']) {
  test('unsafe product code is rejected in ' + name, t => {
    const issues = sourceIssues(t, name, 'pub unsafe fn probe() {}', 'custom.rs', 'bin');
    assert.equal(issues.length, 1);
    assert.match(issues[0].message, /unsafe Rust/);
  });
}

test('platform can use unsafe and access the file system, and product test targets can use fixtures', t => {
  const rust = 'pub unsafe fn probe() { let _ = std::fs::read("file"); }';
  assert.deepEqual(sourceIssues(t, 'impluvium-platform', rust), []);
  assert.deepEqual(sourceIssues(t, 'impluvium-engine', rust, 'tests/files.rs', 'test'), []);
  assert.deepEqual(sourceIssues(t, 'impluvium-testkit', rust), []);
});

for (const call of ['panic!()', 'value.unwrap()', 'value.expect("item")', 'Option::unwrap(value)',
  'unreachable!()', 'todo!()', 'unimplemented!()', 'dbg!(value)']) test('forbidden engine site ' + call, t => {
  const issues = sourceIssues(t, 'impluvium-engine', 'fn probe() { ' + call + '; }');
  assert.equal(issues.length, 1);
  assert.match(issues[0].message, /forbidden panic or debug site/);
});

test('comments, strings and inline unit tests can contain rule examples', t => {
  const rust = '// unsafe { std::fs::read("fixture"); }\n' +
    'const NOTE: &str = r#"std::fs, unsafe, .unwrap(), panic!()"#;\n' +
    '#[cfg(test)]\nmod tests {\n  #[test]\n  fn probe() { std::fs::read("fixture").unwrap(); }\n}\n';
  assert.deepEqual(sourceIssues(t, 'impluvium-engine', rust), []);
  const issues = sourceIssues(t, 'impluvium-engine', rust + 'fn outside() { panic!(); }\n');
  assert.equal(issues.length, 1);
  assert.equal(issues[0].line, 8);
});

function dependencyIssues(t, declarations, features = {}) {
  const root = temporary(t);
  const names = new Set(declarations.flatMap(([from, to]) => [from, to]));
  const dependencies = name => declarations.filter(([from]) => from === name);
  const packages = [...names].map(name => ({ name, id: name, source: enginePackages[name] ? null : 'registry',
    manifest_path: path.join(root, enginePackages[name]?.manifest ?? 'registry/' + name + '/Cargo.toml'),
    features: features[name],
    dependencies: dependencies(name).map(([, name, kind = null, features = []]) => ({ name, kind, rename: null, features })),
  }));
  const nodes = packages.map(({ id }) => ({ id, deps: dependencies(id).map(([, pkg, kind = null]) =>
    ({ name: pkg.replaceAll('-', '_'), pkg, dep_kinds: [{ kind }] })) }));
  return engineDependencyIssues({ packages, resolve: { nodes } }, root, enginePackages);
}

test('the engine core cannot reach a transport through another dependency', t => {
  const issues = dependencyIssues(t, [['impluvium-engine', 'helper'], ['helper', 'hyper-util']]);
  assert.equal(issues.length, 1);
  assert.match(issues[0].message, /HTTP dependencies.*impluvium-engine -> helper -> hyper-util/);
});

test('engine core can use protocol types when workspace metadata also includes protocol transport', t => {
  const protocol = 'impluvium-protocol', core = 'impluvium-engine';
  const allFeatures = [[protocol, 'connectrpc']];
  assert.deepEqual(dependencyIssues(t, [[core, protocol], ...allFeatures]), []);
  const direct = dependencyIssues(t, [[core, protocol, null, ['server']], ...allFeatures]);
  assert.match(direct[0].message, /protocol transport features are forbidden/);
  const forwarded = dependencyIssues(t, [[core, protocol], ...allFeatures], { [core]: { transport: [protocol + '?/client'] } });
  assert.match(forwarded[0].message, /protocol transport features are forbidden/);
});

for (const name of ['impluvium-engine', 'impl-log']) test('platform is independent of ' + name, t => {
  const issues = dependencyIssues(t, [['impluvium-platform', name]]);
  assert.equal(issues.length, 1);
  assert.match(issues[0].message, /platform must be independent/);
});

test('the client may use the core and the logger may use the platform', t => {
  assert.deepEqual(dependencyIssues(t, [['impluvium-client', 'impluvium-engine'], ['impl-log', 'impluvium-platform']]), []);
});

test('product code can reach the test kit only through dev-dependencies', t => {
  const from = 'impluvium-engine', to = 'impluvium-testkit';
  for (const kind of [null, 'build']) {
    const issues = dependencyIssues(t, [[from, to, kind]]);
    assert.equal(issues.length, 1);
    assert.match(issues[0].message, /only as a dev-dependency/);
  }
  assert.deepEqual(dependencyIssues(t, [[from, to, 'dev'], [to, 'hyper']]), []);
});
