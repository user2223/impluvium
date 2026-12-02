import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { checkProductVersion, compareVersions, isProductVersion, linuxPackageVersion,
  cratesReportingProductVersion, readProductVersion, releaseTags } from '../../packaging/product-version.mjs';
import { temporary } from './helpers.mjs';

function fixture(t, version = '0.1.0-rc.2') {
  const root = temporary(t);
  const config = 'desktop/src-tauri/tauri.conf.json';
  const write = (file, content) => {
    const target = path.join(root, file);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, content);
  };
  write('Cargo.toml', `[workspace.package]\nversion = "${version}"\n`);
  write('Cargo.lock', '# Lockfile fixture\n');
  for (const [file, name] of Object.entries(cratesReportingProductVersion)) {
    write(file, `[package]\nname = "${name}"\nversion.workspace = true\n`);
  }
  write(config, '{}\n');
  return { root, write, config };
}

test('product versions accept only bounded final, dev and rc forms', () => {
  for (const value of ['0.0.0', '65535.65535.65535', '0.1.0-dev.1', '0.1.0-dev.65535', '1.2.3-rc.65535']) {
    assert.ok(isProductVersion(value), value);
  }
  for (const value of ['0.1.0+meta', '0.1.0-rc.2+meta', '65536.0.0', '0.65536.0', '0.1.65536', '0.1.0-dev.65536',
    '0.1.0-rc.65536', '0.1.0-rc.0', '0.1.0-dev.0', '00.1.0', '0.01.0', '0.1.00', '0.1.0-rc.01', '0.1.0-dev.01',
    '0.1.0-beta.1', '0.1.0-rc', '0.1.0-dev', '0.1.0-rc.2.more', '0.1', 'v0.1.0', '0.1.0\n']) {
    assert.equal(isProductVersion(value), false, JSON.stringify(value));
  }
});

test('product versions order the core, prerelease stage and sequence numerically', () => {
  const versions = ['0.1.0-dev.2', '0.1.0-dev.10', '0.1.0-rc.1', '0.1.0-rc.2', '0.1.0-rc.10', '0.1.0', '0.10.0-dev.1'];
  for (const [index, left] of versions.entries()) {
    assert.equal(compareVersions(left, left), 0);
    for (const right of versions.slice(index + 1)) {
      assert.ok(compareVersions(left, right) < 0, `${left} < ${right}`);
      assert.ok(compareVersions(right, left) > 0, `${right} > ${left}`);
    }
  }
  assert.throws(() => compareVersions('0.1.0+meta', '0.1.0'), /invalid product version/);
});

test('Debian and RPM use a tilde for prereleases, epoch zero and release one', () => {
  for (const [input, version] of [['0.1.0-dev.1', '0.1.0~dev.1'], ['0.1.0-rc.2', '0.1.0~rc.2'], ['0.1.0', '0.1.0']]) {
    assert.deepEqual(linuxPackageVersion(input), { version, epoch: 0, release: '1' });
  }
  assert.throws(() => linuxPackageVersion('0.1.0-rc.0'), /invalid product version/);
});

test('the checker and version reader leave the fixture inputs byte-for-byte intact', t => {
  const { root, config } = fixture(t);
  const files = ['Cargo.toml', 'Cargo.lock', ...Object.keys(cratesReportingProductVersion), config];
  const snapshot = () => files.map(file => readFileSync(path.join(root, file)));
  const before = snapshot();
  assert.deepEqual(checkProductVersion(root, 'v0.1.0-rc.2'), { version: '0.1.0-rc.2', issues: [] });
  assert.equal(readProductVersion(root), '0.1.0-rc.2');
  assert.deepEqual(snapshot(), before);
});

test('the checker rejects a hardcoded version in each crate reporting the product version', t => {
  const { root, write } = fixture(t);
  assert.equal(cratesReportingProductVersion['desktop/src-tauri/remote/Cargo.toml'], 'remote');
  for (const [file, name] of Object.entries(cratesReportingProductVersion)) {
    write(file, `[package]\nname = "${name}"\nversion = "0.1.0-rc.2"\n`);
    assert.match(checkProductVersion(root).issues.join('\n'), new RegExp(`${name} must set package\\.version\\.workspace = true`));
    write(file, `[package]\nname = "${name}"\nversion = { workspace = true }\n`);
  }
  assert.deepEqual(checkProductVersion(root).issues, []);
});

test('the checker rejects a Tauri version field even when it is null', t => {
  const { root, write, config } = fixture(t);
  write(config, '{"version":null}\n');
  assert.match(checkProductVersion(root).issues.join('\n'), /tauri\.conf\.json:1:.*without a version field/);
});

test('the checker rejects an invalid workspace version', t => {
  const { root } = fixture(t, '0.1.0+meta');
  assert.throws(() => checkProductVersion(root), /Cargo\.toml:2: workspace\.package\.version/);
});

test('the checker rejects wrong, development and malformed release tags', t => {
  const { root } = fixture(t);
  assert.match(checkProductVersion(root, 'v0.1.0-rc.10').issues.join('\n'), /does not match product version/);
  for (const tag of ['v0.1.0-dev.1', '0.1.0-rc.2', 'v0.1.0-rc.2\n', 'v0.1.0-rc.2+meta', '']) {
    assert.match(checkProductVersion(root, tag).issues.join('\n'), /invalid release tag/);
  }
});

test('CI compares pushed tags and manual probe tags and permits ordinary builds', t => {
  const { root } = fixture(t, '0.1.0');
  assert.deepEqual(releaseTags('push', 'refs/tags/v0.1.0'), ['v0.1.0']);
  assert.deepEqual(releaseTags('workflow_dispatch', 'refs/heads/main', 'v0.1.0'), ['v0.1.0']);
  assert.deepEqual(releaseTags('push', 'refs/heads/main'), []);
  assert.deepEqual(releaseTags('workflow_dispatch', 'refs/heads/main', ''), []);
  for (const tags of [releaseTags('push', 'refs/tags/v0.1.1'), releaseTags('workflow_dispatch', 'refs/heads/main', 'v0.1.1')]) {
    assert.match(checkProductVersion(root, ...tags).issues.join('\n'), /does not match product version/);
  }
});

test('a tag dispatch validates the Git tag and any probe tag independently', t => {
  const { root } = fixture(t, '0.1.0');
  const cases = [
    ['v0.1.0', '', []],
    ['v0.1.0', 'v0.1.0', []],
    ['v0.1.1', '', ['v0.1.1']],
    ['v0.1.1', 'v0.1.0', ['v0.1.1']],
    ['v0.1.0', 'v0.1.2', ['v0.1.2']],
    ['v0.1.1', 'v0.1.2', ['v0.1.1', 'v0.1.2']],
  ];
  for (const [tag, probe, wrongTags] of cases) {
    const tags = releaseTags('workflow_dispatch', `refs/tags/${tag}`, probe);
    const { issues } = checkProductVersion(root, ...tags);
    assert.deepEqual(issues, wrongTags.map(wrong => `<tag>:1: release tag "${wrong}" does not match product version 0.1.0`));
  }
});
