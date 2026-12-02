import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { lookup } from 'node:dns/promises';
import { appendFile, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { gzipSync } from 'node:zlib';
import { applyLayer, archiveSha256, assertRustImage, extractArchive, inspectLayout, rustScanMarker, selectForBundle, withArchive } from '../oci-inventory.mjs';

const oci = 'application/vnd.oci.image.';
const token = 'fixture-canary-must-not-leak';
const digest = bytes => 'sha256:' + createHash('sha256').update(bytes).digest('hex');

function tar(entries) {
  const chunks = [];
  for (const [path, content, type = '0'] of entries) {
    const bytes = Buffer.from(content);
    const header = Buffer.alloc(512);
    header.write(path);
    header.write('0000755\0', 100);
    header.write(bytes.length.toString(8).padStart(11, '0') + '\0', 124);
    header.fill(32, 148, 156);
    header.write(type, 156);
    header.write('ustar\0', 257);
    const sum = header.reduce((a, b) => a + b, 0);
    header.write(sum.toString(8).padStart(6, '0') + '\0 ', 148);
    chunks.push(header, bytes, Buffer.alloc((512 - bytes.length % 512) % 512));
  }
  return Buffer.concat([...chunks, Buffer.alloc(1024)]);
}

function fixture({ layerEntry = 'no leaked values', badDiff = false, duplicatePlatform = false } = {}) {
  const entries = [];
  function blob(mediaType, bytes, platform) {
    const id = digest(bytes);
    const path = 'blobs/sha256/' + id.slice(7);
    if (!entries.some(entry => entry[0] === path)) entries.push([path, bytes]);
    return { mediaType: oci + mediaType, digest: id, size: bytes.length, ...(platform && { platform }) };
  }
  const json = (type, value, platform) => blob(type, Buffer.from(JSON.stringify(value)), platform);
  const layerTar = tar([
    ['app/spa/index.html', layerEntry],
    ['usr/local/bin/impluvium-server', rustScanMarker],
  ]);
  const layer = blob('layer.v1.tar+gzip', gzipSync(layerTar));
  function image(architecture) {
    const platform = { os: 'linux', architecture };
    const config = json('config.v1+json', {
      ...platform, config: { User: '10001:10001' },
      rootfs: { type: 'layers', diff_ids: [badDiff ? digest('wrong') : digest(layerTar)] },
    });
    return json('manifest.v1+json', { schemaVersion: 2, config, layers: [layer] }, platform);
  }
  const amd64 = image('amd64');
  const nested = json('index.v1+json', { schemaVersion: 2, manifests: [image('arm64'), amd64] });
  entries.push(['index.json', JSON.stringify({ schemaVersion: 2, manifests: [nested, ...(duplicatePlatform ? [amd64] : [])] })]);
  entries.push(['oci-layout', '{"imageLayoutVersion":"1.0.0"}']);
  return { entries, amd64, nested, layer, diffId: digest(layerTar) };
}

async function archive(t, bytes) {
  const dir = await mkdtemp(join(tmpdir(), 'oci-inventory-test-'));
  t.after(() => rm(dir, { force: true, recursive: true }));
  const file = join(dir, 'image.tar');
  await writeFile(file, bytes);
  return { dir, file, layout: join(dir, 'layout') };
}

test('binds the archive, nested platform manifest, layer and binary digests', async t => {
  const { entries, amd64, layer, diffId } = fixture();
  const bytes = tar(entries);
  const { dir, file, layout } = await archive(t, bytes);
  assert.equal(await extractArchive(file, layout), digest(bytes));
  const result = await inspectLayout(layout, { canary: token });
  assert.equal(result.digests.manifest, amd64.digest);
  assert.deepEqual(result.digests.layers, [{ digest: layer.digest, diffId }]);
  assert.equal(result.digests.binary, digest(rustScanMarker));
  const selected = join(dir, 'selected');
  await selectForBundle(layout, selected, result.descriptor);
  const index = JSON.parse(await readFile(join(selected, 'index.json'), 'utf8'));
  assert.equal(index.manifests[0].digest, amd64.digest);
  assert.equal(index.manifests[0].annotations['org.opencontainers.image.ref.name'], 'smoke');
  assert.equal(digest(await readFile(join(selected, 'blobs', 'sha256', amd64.digest.slice(7)))), amd64.digest);
});

test('rejects corrupted tar headers and truncated archives', async t => {
  const { entries } = fixture();
  const truncated = tar(entries).subarray(0, -512);
  const corrupt = tar(entries);
  corrupt[0] ^= 1;
  for (const [bytes, error] of [[truncated, /truncated/], [corrupt, /header checksum/]]) {
    const { file, layout } = await archive(t, bytes);
    await assert.rejects(extractArchive(file, layout), error);
  }
});

test('rejects archive traversal and duplicate blobs before unpacking', async t => {
  for (const [entries, error] of [
    [[['../outside', 'payload']], /unsafe tar path/],
    [[['/', '', '5']], /unsafe tar path/],
    [[['index.json', '{}'], ['index.json', '{}']], /EEXIST/],
    [[['blobs/sha256/' + 'a'.repeat(64), '', '2']], /unexpected OCI archive entry/],
  ]) {
    const { file, layout } = await archive(t, tar(entries));
    await assert.rejects(extractArchive(file, layout), error);
  }
});

test('reads only a bounded extent from a regular archive and rejects symlink inputs', async t => {
  const bytes = tar(fixture().entries);
  const { dir, file, layout } = await archive(t, bytes);
  const alias = join(dir, 'alias.tar');
  await symlink(file, alias);
  await assert.rejects(extractArchive(alias, layout), /ELOOP/);
  await assert.rejects(archiveSha256(alias), /ELOOP/);
  await withArchive(file, undefined, async stream => {
    await appendFile(file, 'different trailing data');
    const chunks = [];
    for await (const chunk of stream) chunks.push(chunk);
    assert.deepEqual(Buffer.concat(chunks), bytes);
  });
  assert.notEqual(await archiveSha256(file), digest(bytes));
});

test('checks paths supplied by PAX metadata', async t => {
  const { entries } = fixture();
  const prefix = [['PaxHeaders/index.json', '19 path=index.json\n', 'x'], ['placeholder', entries.at(-2)[1]]];
  const validBytes = tar([...entries.slice(0, -2), ...prefix, entries.at(-1)]);
  const valid = await archive(t, validBytes);
  await extractArchive(valid.file, valid.layout);
  assert.ok((await inspectLayout(valid.layout, { canary: token })).digests.binary);
  const unsafe = await archive(t, tar([['PaxHeaders/file', '19 path=../outside\n', 'x'], ['placeholder', 'payload']]));
  await assert.rejects(extractArchive(unsafe.file, unsafe.layout), /unsafe tar path/);
});

test('rejects corruption of nested descriptors, size mismatches and unreferenced blobs', async t => {
  for (const [mutation, error] of [
    [({ entries, nested }) => {
      const record = entries.find(([path]) => path.endsWith(nested.digest.slice(7)));
      record[1][0] ^= 1;
    }, /descriptor digest mismatch/],
    [({ entries, layer }) => {
      const record = entries.find(([path]) => path.endsWith(layer.digest.slice(7)));
      record[1] = record[1].subarray(0, -1);
    }, /descriptor size mismatch/],
    [({ entries }) => entries.push(['blobs/sha256/' + 'a'.repeat(64), 'extra']), /unreferenced OCI blobs/],
  ]) {
    const input = fixture();
    mutation(input);
    const { file, layout } = await archive(t, tar(input.entries));
    await extractArchive(file, layout);
    await assert.rejects(inspectLayout(layout, { canary: token }), error);
  }
});

test('rejects invalid diff IDs and ambiguous platform selection', async t => {
  for (const [options, error] of [
    [{ badDiff: true }, /layer diff ID mismatch/],
    [{ duplicatePlatform: true }, /expected one OCI image/],
  ]) {
    const { file, layout } = await archive(t, tar(fixture(options).entries));
    await extractArchive(file, layout);
    await assert.rejects(inspectLayout(layout, { canary: token }), error);
  }
});

test('finds the canary inside a compressed layer across input chunks', async t => {
  const text = 'x'.repeat(16 * 1024 - 512 - 7) + token + 'x'.repeat(16 * 1024);
  const { file, layout } = await archive(t, tar(fixture({ layerEntry: text }).entries));
  await extractArchive(file, layout);
  await assert.rejects(inspectLayout(layout, { canary: token }), /canary found in an OCI layer/);
});

test('whiteouts hide lower-layer directories and preserve same-layer entries', () => {
  const files = new Map();
  const entries = paths => paths.map(path => ({ path, type: '0' }));
  applyLayer(files, entries(['gone/child', 'gone/deeper/file', 'opaque/old', 'other', 'replace/child']));
  applyLayer(files, entries(['opaque/new', 'opaque/.wh..wh..opq', '.wh.gone', '.wh.other', 'gone/new', 'replace']));
  assert.deepEqual([...files.keys()].sort(), ['gone/new', 'opaque/new', 'replace']);
});

test('runtime inventory gates the exec-form healthcheck and non-root user', () => {
  const config = { Entrypoint: ['/usr/bin/tini', '--', '/usr/local/bin/impluvium-server'], Cmd: ['start'], User: '0:0' };
  assert.throws(() => assertRustImage({ config }), /10001:10001/);
  config.User = '10001:10001';
  config.Healthcheck = { Test: ['CMD-SHELL', 'impluvium-server healthcheck'] };
  assert.throws(() => assertRustImage({ config }), /CMD-SHELL/);
});

function rustRuntimeFixture() {
  const binary = 'usr/local/bin/impluvium-server';
  const config = {
    Entrypoint: ['/usr/bin/tini', '--', '/' + binary], Cmd: ['start'], User: '10001:10001', WorkingDir: '/app',
    Healthcheck: { Test: ['CMD', '/' + binary, 'healthcheck'] }, ExposedPorts: { '8080/tcp': {} },
    Env: ['IMPLUVIUM_DATA_DIR=/data', 'IMPLUVIUM_LIBRARY_DIR=/library', 'IMPLUVIUM_SPA_DIR=/app/spa',
      'IMPLUVIUM_LISTEN=' + [0, 0, 0, 0].join('.') + ':8080'],
    Labels: {
      'org.opencontainers.image.version': 'test',
      'org.opencontainers.image.revision': 'revision',
      'org.opencontainers.image.source': 'https://github.com/user2223/impluvium',
    },
  };
  const root = { uid: 0, gid: 0 };
  const files = new Map([
    [binary, { ...root, binary: { marker: true }, mode: 0o755 }],
    ['data', { type: '5', uid: 10001, gid: 10001, mode: 0o700 }],
    ...['usr/bin/tini', 'etc/ssl/certs/ca-certificates.crt', 'library',
      'usr/lib/postgresql/18/bin/pg_dump', 'usr/lib/postgresql/18/bin/pg_restore',
      'app/spa/index.html', 'app/spa/loading.css', 'app/spa/csp-hashes.json', 'app/spa/flags/example.svg']
      .map(path => [path, root]),
  ]);
  return { files, config };
}

test('runtime inventory checks the packaged tools, static assets and DATA mode', () => {
  const image = rustRuntimeFixture();
  const { files } = image;
  const verify = () => assertRustImage(image, 'test', 'revision');
  assert.doesNotThrow(verify);
  files.get('data').mode = 0o755;
  assert.throws(verify);
  files.get('data').mode = 0o700;
  files.set('usr/bin/node', { uid: 0, gid: 0 });
  assert.throws(verify, /unexpected runtime tool/);
});

test('runtime inventory rejects inherited image configuration and files', () => {
  const image = rustRuntimeFixture();
  const verify = () => assertRustImage(image, 'test', 'revision');
  for (const name of ['DATA', 'LIBRARY', 'EXTERNAL_URL', 'NGINX_CONFIG', 'PORT', 'NODE_ENV', 'NUXT_TELEMETRY_DISABLED']) {
    image.config.Env.push(`${name}=legacy`);
    assert.throws(verify, { message: `unexpected baked-in environment variable ${name}` });
    image.config.Env.pop();
  }
  for (const path of ['nginx.conf', 'startup/launch.sh', 'prisma.config.ts']) {
    image.files.set(path, { uid: 0, gid: 0 });
    assert.throws(verify, { message: `unexpected runtime path /${path}` });
    image.files.delete(path);
  }
  assert.doesNotThrow(verify);
});

test('runtime inventory rejects a loopback-only, specific or duplicated baked listener', async () => {
  const { address: loopback } = await lookup('localhost', { family: 4 });
  const image = rustRuntimeFixture();
  const defaults = image.config.Env.slice(0, -1);
  for (const address of [loopback, '192.0.2.1']) {
    image.config.Env = [...defaults, `IMPLUVIUM_LISTEN=${address}:8080`];
    assert.throws(() => assertRustImage(image, 'test', 'revision'), /IMPLUVIUM_LISTEN/);
    image.config.Env.push('IMPLUVIUM_LISTEN=' + [0, 0, 0, 0].join('.') + ':8080');
    assert.throws(() => assertRustImage(image, 'test', 'revision'), /duplicate OCI environment name/);
  }
});
