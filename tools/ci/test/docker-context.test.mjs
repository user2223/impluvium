import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { posix } from 'node:path';
import { toml } from '../toml.mjs';

const root = new URL('../../../', import.meta.url);

// The server image builds one package, but Cargo loads the manifest of every
// workspace member. Members under engine/, server/crates/ and tools/ need their
// manifests and target roots, even though the image builds only torrential.
test('the image build context contains every engine and server workspace member', () => {
  const members = toml(new URL('Cargo.toml', root).pathname).data.workspace.members;
  const allowed = new Set(ignoreSource().split('\n'));
  const selected = members.filter(member => member.startsWith('engine/') || member.startsWith('server/crates/') || member.startsWith('tools/'));
  assert.ok(selected.length >= 9);
  for (const member of selected) {
    assert.ok(allowed.has(`!${member}/Cargo.toml`), `.dockerignore lacks !${member}/Cargo.toml`);
    assert.ok(allowed.has(`!${member}/src/`), `.dockerignore lacks !${member}/src/`);
    assert.ok(readFileSync(new URL(`${member}/Cargo.toml`, root), 'utf8'));
    assert.ok(['lib.rs', 'main.rs'].some(file => existsSync(new URL(`${member}/src/${file}`, root))), `${member}: missing target root`);
  }
  for (const exclusion of ['**/target', '**/node_modules', '**/.env*']) assert.ok(allowed.has(exclusion));
});

// Evaluate the root-relative rules used by this context. Docker applies a rule
// to a path and its descendants, and the last matching rule decides inclusion.
function contextRules(source) {
  return source.split(/\r?\n/).map(line => line.trim())
    .filter(line => line && !line.startsWith('#')).map(line => {
      const include = line.startsWith('!');
      const pattern = posix.normalize(line.slice(Number(include)).trim()).replace(/^\/|\/$/g, '');
      // Fail if the context adopts a pattern outside the glob syntax handled here.
      assert.ok(!/[\[\]\\]/.test(pattern), 'unsupported context glob: ' + line);
      const expression = pattern.match(/\*\*\/|\*\*|\*|\?|./g).map(part => {
        if (part === '**/') return '(?:.*/)?';
        if (part === '**') return '.*';
        if (part === '*') return '[^/]*';
        if (part === '?') return '[^/]';
        return part.replace(/[.+^$(){}|]/g, '\\$&');
      }).join('');
      return { include, match: new RegExp('^' + expression + '(?:/|$)') };
    });
}

function assertQueriesIncluded(source, queries) {
  const rules = contextRules(source);
  for (const query of queries) {
    const file = '.sqlx/' + query;
    const rule = rules.findLast(rule => rule.match.test(file));
    assert.ok(rule?.include ?? true, file + ' is excluded from the build context');
  }
}

test('the image build context includes the version reader and pinned download inputs', () => {
  const rules = contextRules(ignoreSource());
  for (const file of ['Cargo.toml', 'tools/packaging/version.mjs', 'tools/packaging/product-version.mjs',
    'tools/packaging/product-version.d.mts', 'tools/ci/common.mjs', 'tools/ci/toml.mjs',
    'tools/ci/versions.env', 'tools/ci/fetch-tool.sh']) {
    assert.ok(rules.findLast(rule => rule.match.test(file))?.include, `${file} is excluded from the build context`);
    assert.ok(existsSync(new URL(file, root)));
  }
});

const queryFiles = () => readdirSync(new URL('.sqlx/', root)).filter(name => /^query-[a-f0-9]{64}\.json$/.test(name));

function ignoreSource(read = file => readFileSync(new URL(file, root), 'utf8')) {
  try {
    return read('Dockerfile.dockerignore');
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    return read('.dockerignore');
  }
}

test('offline SQLx metadata is allowed by the effective context rules', () => {
  const source = ignoreSource();
  const rules = source.split('\n');
  const metadata = rules.indexOf('!.sqlx/');
  assert.ok(metadata > rules.indexOf('*'), 'root .sqlx metadata must be allowed');
  const queries = queryFiles();
  assert.ok(queries.length > 0, 'offline SQLx query metadata is missing');
  assertQueriesIncluded(source, queries);
  for (const query of queries) {
    assert.ok(JSON.parse(readFileSync(new URL(`.sqlx/${query}`, root), 'utf8')).query);
  }
  // The context-audit target and its deliberate failure control rely on **/.env*.
  // These trailing exclusions must still override all directory allow-list entries.
  for (const exclusion of [
    '**/target', '**/node_modules', '**/.env*', '**/.nuxt*', '**/.output*', '**/.spa-server', '**/.data',
    'engine/protocol/conformance/reference/', 'engine/protocol/testdata/',
  ]) assert.ok(rules.indexOf(exclusion) > metadata, `.dockerignore lost or reordered ${exclusion}`);
});

test('later directory and file exclusions override the SQLx allow rule', () => {
  for (const exclusion of ['.sqlx/', '.sqlx/query-*.json']) {
    const source = ignoreSource() + '\n' + exclusion + '\n';
    assert.throws(() => assertQueriesIncluded(source, queryFiles()), /excluded from the build context/);
  }
});

test('Dockerfile-specific ignore rules replace the root rules', () => {
  const base = readFileSync(new URL('.dockerignore', root), 'utf8');
  const queries = queryFiles();
  assertQueriesIncluded(base, queries);
  const specific = '.sqlx/\n';
  const source = ignoreSource(file => file === 'Dockerfile.dockerignore' ? specific : base);
  assert.equal(source, specific);
  assert.throws(() => assertQueriesIncluded(source, queries), /excluded from the build context/);
});
