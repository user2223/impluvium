import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { isInput, protocolScope, serverOnly } from '../protocol-scope.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const script = path.join(root, 'tools/ci/protocol-scope.mjs');
const available = { status: 'available', sha: 'a'.repeat(40) };

test('the engine, the dependencies, the toolchain and the tools of the CI are inputs', () => {
  for (const file of ['engine/protocol/buf.yaml', 'engine/crates/client/src/http.rs', 'Cargo.toml', 'Cargo.lock',
    'server/crates/server-http/Cargo.toml', 'desktop/src-tauri/Cargo.lock', 'rust-toolchain.toml', 'desktop/src-tauri/rust-toolchain.toml',
    '.cargo/config.toml', 'server/.cargo/config.toml', '.gitea/workflows/ci.yml', 'package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml',
    '.npmrc', 'deny.toml', 'clippy.toml', '.clippy.toml', 'tools/ci/protocol-scope.mjs', 'tools/ci/versions.env', 'tools/ci/a-new-file', 'tools/ci/testing/x', 'tools/ci/test/fixtures/logging-clippy/Cargo.toml']) {
    assert.ok(isInput(file), file);
  }
  for (const file of ['server/crates/server-http/src/lib.rs', 'server/pages/store/index.vue', 'server/package.json', 'server/migrations/0001_baseline.sql',
    'docs/admin/library.md', 'tools/web-api/nitro-inventory.mjs', 'tools/ci/test/server-tests.test.mjs', 'tools/engine/x', 'README.md', ...serverOnly]) {
    assert.ok(!isInput(file), file);
  }
});

test('the files that only the server uses exist, and no protocol tool names them', () => {
  const directory = path.join(root, 'tools/ci');
  const tools = readdirSync(directory).filter(name => /protocol|reference|engine|hashchunk|capture|clippy|count-tests/.test(name) && name.endsWith('.mjs') &&
    name !== 'protocol-scope.mjs');
  assert.ok(tools.length > 20);
  for (const file of serverOnly) {
    assert.ok(existsSync(path.join(root, file)), file);
    for (const tool of tools) assert.ok(!readFileSync(path.join(directory, tool), 'utf8').includes(path.basename(file)), `${tool} names ${file}`);
  }
});

test('only a pull request without a changed input leaves the checks out', () => {
  const web = ['server/pages/store/index.vue', 'tools/ci/server-tests.json'];
  assert.equal(protocolScope('pull_request', available, web).protocol, false);
  assert.equal(protocolScope('pull_request', available, [...web, 'engine/x']).protocol, true);
  assert.equal(protocolScope('pull_request', available, []).protocol, true);
  assert.equal(protocolScope('pull_request', { status: 'unavailable' }, web).protocol, true);
  assert.equal(protocolScope('pull_request', undefined, web).protocol, true);
  for (const event of ['push', 'schedule', 'workflow_dispatch', '', undefined]) assert.equal(protocolScope(event, available, web).protocol, true, event);
});

function repository(t) {
  const directory = mkdtempSync(path.join(tmpdir(), 'protocol-scope-'));
  t.after(() => rmSync(directory, { recursive: true }));
  const git = (...args) => {
    const result = spawnSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.test', '-c', 'commit.gpgsign=false', ...args], { cwd: directory, encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git('init', '-q');
  git('remote', 'add', 'origin', directory);
  git('config', 'uploadpack.allowAnySHA1InWant', 'true');
  const commit = files => {
    for (const [name, text] of Object.entries(files)) {
      const file = path.join(directory, name);
      if (text === null) rmSync(file);
      else { mkdirSync(path.dirname(file), { recursive: true }); writeFileSync(file, text); }
    }
    git('add', '-A');
    git('commit', '-q', '-m', 'change');
    return git('rev-parse', 'HEAD');
  };
  const decide = (...args) => spawnSync(process.execPath, [script, '--root', directory, '--ref', 'refs/pull/1/head', ...args], { encoding: 'utf8' });
  return { commit, decide };
}

test('the decision comes from the files that differ from the base', t => {
  const { commit, decide } = repository(t);
  const base = commit({ 'server/a.rs': 'one', 'engine/b.rs': 'the text of a file that moves' });
  const server = commit({ 'server/a.rs': 'two', 'server/with "quotes" and \u00e4.rs': 'x' });
  let result = decide('--event', 'pull_request', '--pr-base', base, '--before', '', '--current-sha', server);
  assert.deepEqual([result.status, result.stdout], [0, 'protocol=false\n'], result.stderr);
  result = decide('--event', 'workflow_dispatch', '--pr-base', '', '--before', '', '--current-sha', server);
  assert.deepEqual([result.status, result.stdout], [0, 'protocol=true\n'], result.stderr);
  // A file that leaves the engine is a change of the engine.
  const moved = commit({ 'engine/b.rs': null, 'server/b.rs': 'the text of a file that moves' });
  result = decide('--event', 'pull_request', '--pr-base', server, '--current-sha', moved);
  assert.deepEqual([result.status, result.stdout], [0, 'protocol=true\n'], result.stderr);
});

test('without a usable base or checkout the step fails instead of deciding', t => {
  const { commit, decide } = repository(t);
  const base = commit({ a: 'one' }), head = commit({ a: 'two' });
  for (const args of [
    ['--pr-base', 'b'.repeat(40), '--current-sha', head],
    ['--pr-base', 'main', '--current-sha', head],
    ['--pr-base', base, '--current-sha', base],
    ['--pr-base', base, '--current-sha', 'HEAD'],
    ['--pr-base', base],
  ]) {
    const result = decide('--event', 'pull_request', ...args);
    assert.equal(result.status, 2, args.join(' '));
    assert.equal(result.stdout, '', args.join(' '));
  }
  const unknown = decide('--event', 'pull_request', '--pr-base', '', '--current-sha', head);
  assert.deepEqual([unknown.status, unknown.stdout], [0, 'protocol=true\n']);
});
