import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { closeSync, cpSync, mkdirSync, openSync, readFileSync, readdirSync, renameSync, rmSync, symlinkSync,
  writeFileSync } from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkRelease, generateRelease } from '../../release/delivery.mjs';
import { temporary } from './helpers.mjs';

const payloadFiles = {
  'server-image': 'server-image.tar',
  'client-linux-deb': 'client_1.2.3~rc.1_amd64.deb',
  'client-linux-rpm': 'client-1.2.3~rc.1-1.x86_64.rpm',
  'client-linux-appimage': 'client_1.2.3-rc.1_amd64.AppImage',
  'third-party-licenses': 'licenses.tar.gz',
  'debug-symbols': 'symbols.tar.gz',
};
const metadataFiles = { 'release-manifest': 'release-manifest.json', sha256sums: 'SHA256SUMS' };
const encode = value => JSON.stringify(value, null, 2) + '\n';
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const planned = 'product-sources: planned, not yet delivered';

function fixture(t, version = '1.2.3-rc.1') {
  const root = temporary(t);
  const artifacts = path.join(root, 'artifacts');
  const output = path.join(root, 'output');
  const runFile = path.join(root, 'run.json');
  const pinFile = path.join(root, 'tools/ci/versions.env');
  const origin = 'https://192.0.2.1/archive';
  const pins = `NODE_VERSION=24\nPNPM_PACKAGE_MANAGER=pnpm@10.0.0+sha512.${'b'.repeat(128)}\n` +
    'RUST_STABLE_VERSION=1.99.1\nRUST_NIGHTLY_VERSION=nightly-2026-10-10\n' +
    `BUILD_IMAGE=image:1@sha256:${'c'.repeat(64)}\nCHECKOUT_ACTION=actions/checkout@${'d'.repeat(40)}\n` +
    `TOOL_URL=${origin}\nTOOL_VERSION=v1.2.3\nTOOL_SHA256=${'e'.repeat(64)}\n`;
  mkdirSync(path.dirname(pinFile), { recursive: true });
  writeFileSync(pinFile, pins);
  writeFileSync(path.join(root, 'Cargo.toml'), `[workspace.package]\nversion = "${version}"\n`);
  const run = { run_id: '9007199254740993', run_attempt: 2, git_sha: 'ab'.repeat(20), tag: null, conclusion: null, artifacts: [] };
  const identity = { run_id: run.run_id, run_attempt: run.run_attempt };
  const evidence = name => ({ name, ...identity });
  const artifactPath = name => path.join(artifacts, name, (payloadFiles[name] ?? metadataFiles[name]));
  const record = (name, file) => {
    const bytes = readFileSync(path.join(artifacts, name, file));
    return { ...evidence(name), file, size: bytes.length, sha256: digest(bytes) };
  };
  for (const [name, file] of Object.entries(payloadFiles)) {
    mkdirSync(path.join(artifacts, name), { recursive: true });
    writeFileSync(artifactPath(name), name + '\0payload\xff\n', 'latin1');
    run.artifacts.push(record(name, file));
  }
  const saveRun = () => writeFileSync(runFile, encode(run));
  saveRun();
  const argumentsForTools = { root, artifacts, runFile, output };
  const generate = overrides => generateRelease({ ...argumentsForTools, ...overrides });
  const check = overrides => checkRelease({ ...argumentsForTools, ...overrides });
  const complete = () => {
    for (const [name, file] of Object.entries(metadataFiles)) {
      cpSync(path.join(output, name), path.join(artifacts, name), { recursive: true });
      run.artifacts.push(record(name, file));
    }
    run.conclusion = 'success';
    saveRun();
  };
  const refresh = name => {
    Object.assign(run.artifacts.find(entry => entry.name === name), record(name, metadataFiles[name]));
    saveRun();
  };
  const manifestPath = artifactPath('release-manifest');
  const sumsPath = artifactPath('sha256sums');
  const manifest = () => JSON.parse(readFileSync(manifestPath));
  const editManifest = edit => {
    const value = manifest();
    edit(value);
    writeFileSync(manifestPath, encode(value));
    refresh('release-manifest');
  };
  const deliver = async () => {
    await generate();
    complete();
  };
  return { root, artifacts, output, runFile, run, origin, pinFile, pins, saveRun, evidence, artifactPath,
    generate, complete, check, deliver, refresh, manifestPath, sumsPath, manifest, editManifest };
}

async function invoke(tool, f, ...args) {
  const script = fileURLToPath(new URL(`../../release/${tool}.mjs`, import.meta.url));
  const log = path.join(f.root, `${tool}.log`);
  const fd = openSync(log, 'w');
  try {
    const child = spawn(process.execPath, [script, '--root', f.root, '--artifacts', f.artifacts, '--run', f.runFile, ...args],
      { stdio: ['ignore', fd, fd], timeout: 15_000 });
    const [status, signal] = await once(child, 'close');
    assert.equal(signal, null);
    return { status, log: readFileSync(log, 'utf8') };
  } finally {
    closeSync(fd);
  }
}

test('CLI generates and checks the exact untagged Linux delivery without changing inputs', async t => {
  const f = fixture(t);
  for (const name of ['protocol-schema-evidence', 'protocol-product-evidence', 'server-image-evidence']) {
    f.run.artifacts.push(f.evidence(name));
  }
  f.saveRun();
  const snapshot = files => Object.fromEntries(files.map(file => [file, readFileSync(file)]));
  const payloads = Object.keys(payloadFiles).map(f.artifactPath);
  const generationInputs = [f.runFile, f.pinFile, ...payloads];
  const beforeGeneration = snapshot(generationInputs);
  const generated = await invoke('generate', f, '--output', f.output);
  assert.equal(generated.status, 0, generated.log);
  assert.deepEqual(snapshot(generationInputs), beforeGeneration);
  assert.deepEqual(readdirSync(f.artifacts).sort(), Object.keys(payloadFiles).sort());
  assert.deepEqual(readdirSync(f.output).sort(), Object.keys(metadataFiles).sort());
  for (const [name, file] of Object.entries(metadataFiles)) assert.deepEqual(readdirSync(path.join(f.output, name)), [file]);
  f.complete();
  const checkInputs = [...generationInputs, f.manifestPath, f.sumsPath];
  const beforeCheck = snapshot(checkInputs);
  const checked = await invoke('check', f);
  assert.equal(checked.status, 0, checked.log);
  assert.equal(checked.log, planned + '\n');
  assert.deepEqual(snapshot(checkInputs), beforeCheck);
  assert.deepEqual(readdirSync(f.artifacts).sort(), [...Object.keys(payloadFiles), ...Object.keys(metadataFiles)].sort());

  const manifest = f.manifest();
  assert.equal(manifest.schema, 1);
  assert.equal(manifest.version, '1.2.3-rc.1');
  assert.equal(manifest.tag, null);
  assert.equal(manifest.git_sha, f.run.git_sha);
  assert.deepEqual(manifest.ci, { run_id: f.run.run_id, run_attempt: f.run.run_attempt });
  assert.deepEqual(manifest.toolchains, { node: '24', pnpm: '10.0.0', rust_stable: '1.99.1', rust_nightly: 'nightly-2026-10-10' });
  assert.deepEqual(manifest.image_digests, { BUILD_IMAGE: `sha256:${'c'.repeat(64)}` });
  assert.equal(manifest.input_pins.CHECKOUT_ACTION, 'd'.repeat(40));
  assert.equal(manifest.input_pins.TOOL_VERSION, 'v1.2.3');
  assert.equal(manifest.input_pins.TOOL_SHA256, 'e'.repeat(64));
  assert.deepEqual(manifest.planned_artifacts, ['product-sources']);
  assert.deepEqual(manifest.test_inputs, []);
  assert.equal(manifest.artifacts.length, 6);
  const kinds = ['oci-archive', 'deb', 'rpm', 'appimage', 'license-archive', 'debug-archive'];
  for (const [index, [name, file]] of Object.entries(payloadFiles).entries()) {
    const bytes = readFileSync(f.artifactPath(name));
    assert.deepEqual(manifest.artifacts[index], { name, kind: kinds[index], os: 'linux', arch: 'x86_64',
      file, size: bytes.length, sha256: digest(bytes) });
  }
  const json = readFileSync(f.manifestPath, 'utf8');
  assert.equal(json, encode(manifest));
  for (const privateValue of [f.root, f.origin, 'actions/checkout', 'image:1', 'TOOL_URL']) assert.ok(!json.includes(privateValue));
  const expectedRows = Object.entries({ ...payloadFiles, 'release-manifest': metadataFiles['release-manifest'] })
    .map(([name, file]) => `${digest(readFileSync(f.artifactPath(name)))}  ${name}/${file}`);
  assert.equal(readFileSync(f.sumsPath, 'utf8'), expectedRows.join('\n') + '\n');
});

test('a matching release tag is recorded and verifies', async t => {
  const f = fixture(t);
  f.run.tag = 'v1.2.3-rc.1';
  f.saveRun();
  await f.deliver();
  assert.equal(f.manifest().tag, f.run.tag);
  assert.equal(await f.check(), planned);
});

test('a development version works for an ordinary run but cannot be tagged', async t => {
  const f = fixture(t, '1.2.3-dev.1');
  f.run.tag = 'v1.2.3-dev.1';
  f.saveRun();
  await assert.rejects(f.generate(), /development tag/);
  f.run.tag = null;
  f.saveRun();
  await f.deliver();
  assert.equal(await f.check(), planned);
});

test('the generator rejects a wrong tag, a failed run and an existing output directory', async t => {
  const f = fixture(t);
  f.run.tag = 'v1.2.3';
  f.saveRun();
  await assert.rejects(f.generate(), /tag does not match/);
  f.run.tag = null;
  f.run.conclusion = 'failure';
  f.run.artifacts.push(f.evidence('rust-image-smoke'));
  f.saveRun();
  await assert.rejects(f.generate(), /generation requires a running or successful run/);
  assert.ok(!readdirSync(f.root).includes('output'));
  f.run.conclusion = 'success';
  f.run.artifacts.pop();
  f.saveRun();
  await f.generate();
  const before = readFileSync(path.join(f.output, 'release-manifest', 'release-manifest.json'));
  await assert.rejects(f.generate(), { code: 'EEXIST' });
  assert.deepEqual(readFileSync(path.join(f.output, 'release-manifest', 'release-manifest.json')), before);
});

test('the generator checks payload bytes against its independent inventory', async t => {
  const f = fixture(t);
  const file = f.artifactPath('server-image');
  const bytes = readFileSync(file);
  bytes[0] ^= 1;
  writeFileSync(file, bytes);
  await assert.rejects(f.generate(), /server-image:1:.*SHA-256/);
  assert.ok(!readdirSync(f.root).includes('output'));
});

test('the generator refuses an output directory within the input directory', async t => {
  const f = fixture(t);
  const generated = await invoke('generate', f, '--output', path.join(f.artifacts, 'nested'));
  assert.equal(generated.status, 2);
  assert.match(generated.log, /outside the downloaded artifacts/);
  assert.deepEqual(readdirSync(f.artifacts).sort(), Object.keys(payloadFiles).sort());
});

test('generation and verification reject an artifact path with a symlink before a parent component', async t => {
  const f = fixture(t);
  const alternate = path.join(f.root, 'alternate');
  const target = path.join(alternate, 'target');
  const link = path.join(f.root, 'link');
  mkdirSync(target, { recursive: true });
  symlinkSync(target, link);
  const artifacts = `${link}/../artifacts`;
  const alternateArtifacts = path.join(alternate, 'artifacts');
  for (const name of Object.keys(payloadFiles)) mkdirSync(path.join(alternateArtifacts, name), { recursive: true });
  mkdirSync(path.join(f.artifacts, 'extra'));
  const rejected = await invoke('generate', { ...f, artifacts }, '--output', f.output);
  assert.equal(rejected.status, 2, rejected.log);
  assert.match(rejected.log, /<artifacts>:1: symlink components/);
  assert.ok(!readdirSync(f.root).includes('output'));
  rmSync(path.join(f.artifacts, 'extra'), { recursive: true });
  await f.deliver();
  mkdirSync(path.join(f.artifacts, 'extra'));
  for (const name of Object.keys(metadataFiles)) mkdirSync(path.join(alternateArtifacts, name));
  const checked = await invoke('check', { ...f, artifacts });
  assert.equal(checked.status, 2, checked.log);
  assert.match(checked.log, /<artifacts>:1: symlink components/);
});

test('generation and verification reject a trailing slash on an artifact root symlink', async t => {
  const f = fixture(t);
  const link = path.join(f.root, 'link');
  symlinkSync(f.artifacts, link);
  const artifacts = `${link}/`;
  await assert.rejects(f.generate({ artifacts }), /<artifacts>:1: symlink components/);
  await f.deliver();
  await assert.rejects(f.check({ artifacts }), /<artifacts>:1: symlink components/);
});

test('generation rejects symlinks in the output path before resolving parent components', async t => {
  const f = fixture(t);
  const link = path.join(f.root, 'link');
  symlinkSync(f.artifacts, link);
  for (const output of [`${link}/generated`, `${link}/../generated`, `${link}/`]) {
    await assert.rejects(f.generate({ output }), /<output>:1: symlink components/);
  }
  assert.ok(!readdirSync(f.root).includes('generated'));
  assert.ok(!readdirSync(f.artifacts).includes('generated'));
});

test('real parent components and trailing slashes resolve to the delivery and output directories', async t => {
  const f = fixture(t);
  const artifacts = `${path.relative(process.cwd(), f.artifacts)}/server-image/../`;
  await f.generate({ artifacts, output: `${f.artifacts}/../output/` });
  f.complete();
  assert.equal(await f.check({ artifacts }), planned);
});

for (const [mode, useSymlink] of [['generate', true], ['check', false]]) {
  const replacement = useSymlink ? 'a symlink' : 'another directory';
  test(`${mode} rejects an artifact directory replaced with ${replacement} before hashing`, async t => {
    const f = fixture(t);
    if (mode === 'check') await f.deliver();
    const artifact = 'client-linux-deb';
    const directory = path.join(f.artifacts, artifact);
    const moved = path.join(f.root, 'moved');
    const copy = path.join(f.root, 'copy');
    cpSync(directory, copy, { recursive: true });
    await assert.rejects(f[mode]({ beforeHash(name) {
      if (name !== artifact) return;
      renameSync(directory, moved);
      if (useSymlink) symlinkSync(copy, directory);
      else renameSync(copy, directory);
    } }), /client-linux-deb:1: artifact directory changed while reading/);
  });
}

for (const [label, edit, error] of [
  ['missing artifact directory', f => rmSync(path.join(f.artifacts, 'server-image'), { recursive: true }), /missing artifact directory/],
  ['missing artifact file', f => rmSync(f.artifactPath('server-image')), /exactly one regular file/],
  ['extra artifact directory', f => mkdirSync(path.join(f.artifacts, 'extra')), /unexpected entry/],
  ['extra file at the artifact root', f => writeFileSync(path.join(f.artifacts, 'extra'), 'extra'), /unexpected entry/],
  ['a second file in a delivery directory', f => cpSync(f.artifactPath('server-image'), path.join(f.artifacts, 'server-image', 'copy')), /exactly one regular file/],
  ['the wrong filename', f => renameSync(f.artifactPath('debug-symbols'), path.join(f.artifacts, 'debug-symbols', 'wrong.tar.gz')), /file name does not match/],
  ['an artifact directory symlink', f => {
    const directory = path.join(f.artifacts, 'server-image'), moved = path.join(f.root, 'moved');
    renameSync(directory, moved);
    symlinkSync(moved, directory);
  }, /expected an artifact subdirectory/],
  ['a delivery file symlink', f => {
    const file = f.artifactPath('server-image'), moved = path.join(f.root, 'moved.tar');
    renameSync(file, moved);
    symlinkSync(moved, file);
  }, /exactly one regular file/],
  ['a size mismatch', f => writeFileSync(f.artifactPath('server-image'), 'short'), /file size does not match/],
  ['a hash mismatch at the correct size', f => {
    const file = f.artifactPath('server-image'), bytes = readFileSync(file);
    bytes[0] ^= 1;
    writeFileSync(file, bytes);
  }, /file SHA-256 does not match/],
  ['a missing manifest', f => rmSync(f.manifestPath), /release-manifest:1:.*exactly one regular file/],
  ['a missing checksum list', f => rmSync(f.sumsPath), /sha256sums:1:.*exactly one regular file/],
  ['a tampered manifest', f => {
    const bytes = readFileSync(f.manifestPath);
    bytes[0] ^= 1;
    writeFileSync(f.manifestPath, bytes);
  }, /release-manifest:1:.*SHA-256/],
  ['a tampered checksum list', f => {
    const bytes = readFileSync(f.sumsPath);
    bytes[0] ^= 1;
    writeFileSync(f.sumsPath, bytes);
  }, /sha256sums:1:.*SHA-256/],
]) {
  test(`the checker rejects ${label}`, async t => {
    const f = fixture(t);
    await f.deliver();
    edit(f);
    await assert.rejects(f.check(), error);
  });
}

for (const [label, edit, error] of [
  ['an unknown top-level field', value => { value.extra = true; }, /schema 1 manifest must have fields/],
  ['a wrong schema type', value => { value.schema = '1'; }, /schema differs/],
  ['an unknown CI field', value => { value.ci.extra = true; }, /ci differs/],
  ['a foreign run attempt in the manifest', value => { value.ci.run_attempt++; }, /ci differs/],
  ['a different source revision', value => { value.git_sha = 'f'.repeat(40); }, /git_sha differs/],
  ['a wrong product version', value => { value.version = '1.2.4'; }, /version differs/],
  ['a tag that differs from the product version', value => { value.tag = 'v1.2.4'; }, /tag differs/],
  ['a different pin', value => { value.input_pins.TOOL_VERSION = 'v1.2.4'; }, /input_pins differs/],
  ['an unknown image digest', value => { value.image_digests.EXTRA = `sha256:${'f'.repeat(64)}`; }, /image_digests differs/],
  ['an invalid toolchain type', value => { value.toolchains.node = 24; }, /toolchains differs/],
  ['a missing payload', value => { value.artifacts.pop(); }, /missing payload artifacts/],
  ['a duplicate payload', value => { value.artifacts.push(value.artifacts[0]); }, /duplicate payload artifact/],
  ['an unknown payload name', value => { value.artifacts[0].name = 'unexpected'; }, /unknown payload artifact name/],
  ['a payload with an unknown field', value => { value.artifacts[0].extra = true; }, /payload entry must have fields/],
  ['a payload size mismatch', value => { value.artifacts[0].size++; }, /mismatched size/],
  ['a payload hash mismatch', value => { value.artifacts[0].sha256 = 'f'.repeat(64); }, /mismatched sha256/],
  ['a payload kind mismatch', value => { value.artifacts[0].kind = 'deb'; }, /mismatched kind/],
  ['a nonempty Linux test_inputs array', value => { value.test_inputs.push({ name: 'install' }); }, /test_inputs differs/],
  ['a missing source plan', value => { value.planned_artifacts = []; }, /planned_artifacts differs/],
]) {
  test(`schema validation rejects ${label} even with updated CI file metadata`, async t => {
    const f = fixture(t);
    await f.deliver();
    f.editManifest(edit);
    await assert.rejects(f.check(), error);
  });
}

test('the checker rejects duplicate JSON keys even with updated CI file metadata', async t => {
  const f = fixture(t);
  await f.deliver();
  writeFileSync(f.manifestPath, readFileSync(f.manifestPath, 'utf8').replace('"schema": 1,', '"schema": 1,\n  "schema": 1,'));
  f.refresh('release-manifest');
  await assert.rejects(f.check(), /duplicate JSON key "schema"/);
});

test('the checker rejects nested manifest keys that decode to the same name', async t => {
  const f = fixture(t);
  await f.deliver();
  const source = readFileSync(f.manifestPath, 'utf8');
  writeFileSync(f.manifestPath, source.replace('"run_attempt": 2', '"run_attempt": 1, "run_\\u0061ttempt": 2'));
  f.refresh('release-manifest');
  await assert.rejects(f.check(), /duplicate JSON key "run_attempt"/);
});

test('the checker rejects invalid JSON even with updated CI file metadata', async t => {
  const f = fixture(t);
  await f.deliver();
  writeFileSync(f.manifestPath, '{');
  f.refresh('release-manifest');
  await assert.rejects(f.check(), /invalid JSON/);
});

for (const [label, key, edit] of [
  ['artifact arrays hiding a foreign run', 'artifacts', (source, run) => {
    const foreign = { ...run.artifacts[0], run_id: '1' };
    return source.replace('"artifacts": [', `"artifacts": [${JSON.stringify(foreign)}],\n  "artifacts": [`);
  }],
  ['attempts within one artifact record', 'run_attempt', source =>
    source.replace('      "run_attempt": 2', '      "run_attempt": 1,\n      "run_attempt": 2')],
  ['tags hiding a version mismatch', 'tag', source =>
    source.replace('"tag": null', '"tag": "v1.2.4",\n  "tag": null')],
]) {
  test(`the checker rejects duplicate inventory ${label}`, async t => {
    const f = fixture(t);
    await f.deliver();
    const source = readFileSync(f.runFile, 'utf8');
    const changed = edit(source, f.run);
    assert.notEqual(changed, source);
    assert.deepEqual(JSON.parse(changed), f.run);
    writeFileSync(f.runFile, changed);
    await assert.rejects(f.check(), new RegExp(`duplicate JSON key "${key}"`));
  });
}

for (const [label, edit] of [
  ['a missing entry', rows => rows.pop()],
  ['an extra entry', rows => rows.push(`${'f'.repeat(64)}  extra`)],
  ['a duplicate entry', rows => rows.push(rows[0])],
  ['an entry for the checksum list itself', rows => rows.push(`${'f'.repeat(64)}  sha256sums/SHA256SUMS`)],
  ['a wrong manifest hash', rows => { rows[6] = 'f'.repeat(64) + rows[6].slice(64); }],
]) {
  test(`checksum verification rejects ${label} even with updated CI file metadata`, async t => {
    const f = fixture(t);
    await f.deliver();
    const rows = readFileSync(f.sumsPath, 'utf8').trimEnd().split('\n');
    edit(rows);
    writeFileSync(f.sumsPath, rows.join('\n') + '\n');
    f.refresh('sha256sums');
    await assert.rejects(f.check(), /checksum list differs/);
  });
}

for (const [label, edit, error] of [
  ['a missing CI delivery artifact', f => f.run.artifacts.shift(), /missing CI artifact server-image/],
  ['a duplicate CI delivery artifact', f => f.run.artifacts.push(f.run.artifacts[0]), /duplicate CI artifact server-image/],
  ['duplicate delivery filenames', f => { f.run.artifacts[4].file = f.run.artifacts[5].file; }, /duplicate delivery file name/],
  ['a non-basename delivery file', f => { f.run.artifacts[4].file = '../licenses.tar.gz'; }, /invalid file name/],
  ['a foreign CI run', f => { f.run.artifacts[0].run_id = '1'; }, /foreign run or attempt for server-image/],
  ['a foreign CI attempt', f => { f.run.artifacts[0].run_attempt = 1; }, /foreign run or attempt for server-image/],
  ['an unknown CI output', f => f.run.artifacts.push(f.evidence('unlisted-evidence')), /unknown CI artifact name/],
  ['duplicate CI evidence', f => f.run.artifacts.push(f.evidence('server-image-evidence'), f.evidence('server-image-evidence')), /duplicate CI artifact server-image-evidence/],
  ['CI evidence from a foreign run', f => f.run.artifacts.push({ ...f.evidence('protocol-schema-evidence'), run_id: '1' }), /foreign run or attempt for protocol-schema-evidence/],
  ['CI evidence from a previous attempt', f => f.run.artifacts.push({ ...f.evidence('protocol-product-evidence'), run_attempt: 1 }), /foreign run or attempt for protocol-product-evidence/],
  ['CI smoke diagnostics on a successful run', f => f.run.artifacts.push(f.evidence('rust-image-smoke')), /only allowed on a failed run/],
  ['a failed run with valid smoke diagnostics', f => { f.run.conclusion = 'failure'; f.run.artifacts.push(f.evidence('rust-image-smoke')); }, /verification requires a successful run/],
  ['a run in progress', f => { f.run.conclusion = null; }, /verification requires a successful run/],
  ['a foreign diagnostic on a failed run', f => {
    f.run.conclusion = 'failure';
    f.run.artifacts.push({ ...f.evidence('rust-image-smoke'), run_attempt: 1 });
  }, /foreign run or attempt for rust-image-smoke/],
  ['a wrong tag in the inventory', f => { f.run.tag = 'v1.2.4'; }, /tag does not match/],
  ['an abbreviated Git SHA', f => { f.run.git_sha = 'abcd'; }, /full lowercase Git SHA/],
  ['a numeric run ID', f => { f.run.run_id = 4; }, /positive decimal string/],
  ['a string run attempt', f => { f.run.run_attempt = '2'; }, /positive integer/],
]) {
  test(`the checker rejects ${label}`, async t => {
    const f = fixture(t);
    await f.deliver();
    edit(f);
    f.saveRun();
    await assert.rejects(f.check(), error);
  });
}

test('a downloaded product-sources stand-in cannot satisfy the planned requirement', async t => {
  const f = fixture(t);
  await f.deliver();
  const directory = path.join(f.artifacts, 'product-sources');
  const file = 'sources.tar';
  mkdirSync(directory);
  const archive = path.join(directory, file);
  writeFileSync(archive, '');
  await assert.rejects(f.check(), /unexpected entry/);
  for (const bytes of [Buffer.alloc(0), Buffer.alloc(1024)]) {
    writeFileSync(archive, bytes);
    f.run.artifacts.push({ ...f.evidence('product-sources'), file, size: bytes.length, sha256: digest(bytes) });
    f.saveRun();
    await assert.rejects(f.check(), /product-sources: planned, not yet delivered/);
    f.run.artifacts.pop();
  }
});

test('a changed pin list and a pin containing an origin path fail closed', async t => {
  const f = fixture(t);
  await f.deliver();
  writeFileSync(f.pinFile, f.pins.replace('TOOL_VERSION=v1.2.3', 'TOOL_VERSION=v1.2.4'));
  await assert.rejects(f.check(), /input_pins differs/);
  writeFileSync(f.pinFile, f.pins.replace('TOOL_VERSION=v1.2.3', `TOOL_VERSION=${f.origin}`));
  await assert.rejects(f.check(), /unsupported or invalid input pin TOOL_VERSION/);
});
