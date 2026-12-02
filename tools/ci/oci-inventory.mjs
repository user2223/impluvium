import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { constants, createReadStream, createWriteStream } from 'node:fs';
import { mkdir, open, readFile, readdir, stat, symlink, writeFile } from 'node:fs/promises';
import { posix, join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { createGunzip } from 'node:zlib';

const indexType = 'application/vnd.oci.image.index.v1+json';
const manifestType = 'application/vnd.oci.image.manifest.v1+json';
const configType = 'application/vnd.oci.image.config.v1+json';
const layerType = 'application/vnd.oci.image.layer.v1.tar';
const digestPattern = /^sha256:[a-f0-9]{64}$/;
const metadataLimit = 4 * 1024 * 1024;
const archiveLimit = 1024 ** 3;
const layerLimit = 2 * 1024 ** 3;
const tarEntryLimit = 250_000;
export const binaryPath = '/usr/local/bin/impluvium-server';
export const entrypoint = ['/usr/bin/tini', '--', binaryPath];
export const rustScanMarker = 'impluvium-server: unknown command';
export const imageUser = 10001;
export const imagePort = 8080;
const wildcardIpv4 = [0, 0, 0, 0].join('.');

const json = async path => {
  assert.ok((await stat(path)).size <= metadataLimit, 'OCI metadata is too large');
  return JSON.parse(await readFile(path, 'utf8'));
};

function tracker(needle) {
  const bytes = Buffer.from(needle);
  assert.ok(bytes.length > 1, 'empty or invalid scan token');
  let suffix = Buffer.alloc(0);
  return {
    found: false,
    scan(chunk) {
      if (this.found) return;
      this.found = chunk.includes(bytes) || Buffer.concat([suffix, chunk.subarray(0, bytes.length - 1)]).includes(bytes);
      suffix = chunk.length >= bytes.length - 1
        ? chunk.subarray(chunk.length - bytes.length + 1)
        : Buffer.concat([suffix, chunk]).subarray(-(bytes.length - 1));
    },
  };
}

export async function sha256(path, signal) {
  return hashStream(createReadStream(path, { signal }));
}

async function hashStream(stream) {
  const hash = createHash('sha256');
  for await (const chunk of stream) hash.update(chunk);
  return 'sha256:' + hash.digest('hex');
}

export async function withArchive(path, signal, use) {
  signal?.throwIfAborted();
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const info = await file.stat();
    assert.ok(info.isFile(), 'candidate archive must be a regular file');
    assert.ok(info.size > 0 && info.size <= archiveLimit, 'OCI archive is empty or exceeds its size limit');
    // Fix the read extent on the opened inode. A concurrent append cannot
    // extend the read or evade the digest of the bytes being consumed.
    return await use(file.createReadStream({ autoClose: false, end: info.size - 1, signal }));
  } finally {
    await file.close();
  }
}

export function archiveSha256(path, signal) {
  return withArchive(path, signal, hashStream);
}

function number(buffer) {
  if (buffer[0] === 0x80) {
    const value = Number(BigInt('0x' + buffer.subarray(1).toString('hex')));
    assert.ok(Number.isSafeInteger(value), 'tar number exceeds safe integer range');
    return value;
  }
  const raw = buffer.toString().replace(/\0.*$/s, '').trim();
  assert.match(raw, /^[0-7]*$/, 'invalid tar number');
  return Number.parseInt(raw || '0', 8);
}

function paxFields(bytes) {
  const fields = {};
  while (bytes.length) {
    const space = bytes.indexOf(32);
    assert.ok(space > 0 && space < 10, 'invalid tar PAX length');
    const length = Number(bytes.subarray(0, space).toString());
    assert.ok(Number.isSafeInteger(length) && length > space + 2 && length <= bytes.length && bytes[length - 1] === 10,
      'invalid tar PAX record');
    const field = bytes.subarray(space + 1, length - 1).toString();
    const separator = field.indexOf('=');
    assert.ok(separator > 0 && !field.startsWith('GNU.sparse.'), 'invalid or sparse tar PAX record');
    if (['path', 'size', 'uid', 'gid', 'linkpath'].includes(field.slice(0, separator))) {
      fields[field.slice(0, separator)] = field.slice(separator + 1);
    }
    bytes = bytes.subarray(length);
  }
  return fields;
}

function tarPath(raw) {
  while (raw.startsWith('./')) raw = raw.slice(2);
  assert.ok(!raw.startsWith('/'), 'unsafe tar path');
  const path = raw.replace(/\/$/, '');
  assert.ok(!path.split('/').includes('..') && !path.includes('\0'), 'unsafe tar path');
  assert.ok(path === '' || path === '.' || posix.normalize(path) === path, 'noncanonical tar path');
  return path === '.' ? '' : path;
}

// Pass the callback a streaming view of each payload. Read padding and both end
// blocks ourselves so truncated layers and unexpected trailing data fail closed.
async function readTar(stream, visit) {
  let pending = Buffer.alloc(0);
  const iterator = stream[Symbol.asyncIterator]();
  async function* take(size) {
    while (size) {
      if (!pending.length) {
        const next = await iterator.next();
        assert.ok(!next.done, 'truncated tar stream');
        pending = next.value;
      }
      const length = Math.min(size, pending.length);
      const chunk = pending.subarray(0, length);
      pending = pending.subarray(length);
      size -= length;
      yield chunk;
    }
  }
  const read = async size => {
    assert.ok(size <= metadataLimit, 'tar metadata is too large');
    const chunks = [];
    for await (const chunk of take(size)) chunks.push(chunk);
    return Buffer.concat(chunks, size);
  };
  const zero = Buffer.alloc(512);
  let fields = {};
  const str = bytes => bytes.toString().replace(/\0.*$/s, '');
  try {
    for (let count = 0; count <= tarEntryLimit; count++) {
      const header = await read(512);
      if (header.equals(zero)) {
        assert.ok((await read(512)).equals(zero), 'invalid tar end marker');
        assert.deepEqual(fields, {}, 'unconsumed tar metadata');
        assert.ok(pending.every(byte => byte === 0), 'invalid trailing tar data');
        for (;;) {
          const next = await iterator.next();
          if (next.done) return;
          assert.ok(next.value.every(byte => byte === 0), 'invalid trailing tar data');
        }
      }
      const checksum = header.reduce((sum, byte, i) => sum + (i >= 148 && i < 156 ? 32 : byte), 0);
      assert.equal(number(header.subarray(148, 156)), checksum, 'invalid tar header checksum');
      const type = String.fromCharCode(header[156] || 48);
      let size = number(header.subarray(124, 136));
      if (type === 'x') fields = { ...fields, ...paxFields(await read(size)) };
      else if (type === 'L') fields.path = str(await read(size));
      else if (type === 'K') fields.linkpath = str(await read(size));
      else {
        const prefix = str(header.subarray(257, 263)) === 'ustar' ? str(header.subarray(345, 500)) : '';
        const name = str(header.subarray(0, 100));
        const path = tarPath(fields.path ?? (prefix ? prefix + '/' + name : name));
        const uid = Number(fields.uid ?? number(header.subarray(108, 116)));
        const gid = Number(fields.gid ?? number(header.subarray(116, 124)));
        size = Number(fields.size ?? size);
        assert.ok([size, uid, gid].every(value => Number.isSafeInteger(value) && value >= 0), 'invalid tar metadata');
        assert.match(type, /^[01234567]$/, 'unsupported tar entry type');
        const payload = take(size);
        await visit({
          path, size, uid, gid, type, mode: number(header.subarray(100, 108)),
          link: fields.linkpath ?? str(header.subarray(157, 257)),
        }, payload);
        for await (const _ of payload) { /* Skip unused payloads. */ }
        fields = {};
      }
      await read((512 - size % 512) % 512);
    }
    throw new Error('tar entry limit exceeded');
  } finally {
    await iterator.return?.();
  }
}

export async function extractArchive(archive, layout, signal) {
  await mkdir(layout);
  await mkdir(join(layout, 'blobs', 'sha256'), { recursive: true });
  const hash = createHash('sha256');
  await withArchive(archive, signal, source => readTar((async function* () {
    for await (const chunk of source) {
      hash.update(chunk);
      yield chunk;
    }
  })(), async ({ path, type, size }, payload) => {
    if (type === '5') {
      assert.ok(['', 'blobs', 'blobs/sha256'].includes(path) && size === 0, 'unexpected OCI archive directory');
      return;
    }
    assert.ok(type === '0' && /^(index\.json|oci-layout|blobs\/sha256\/[a-f0-9]{64})$/.test(path), 'unexpected OCI archive entry');
    await pipeline(Readable.from(payload), createWriteStream(join(layout, path), { flags: 'wx', mode: 0o644 }));
  }));
  assert.equal((await json(join(layout, 'oci-layout'))).imageLayoutVersion, '1.0.0');
  return 'sha256:' + hash.digest('hex');
}

// A whiteout only hides lower-layer entries. Apply all removals before adding
// entries from this layer, including entries written before an opaque marker.
export function applyLayer(files, layer) {
  function hide(path, includeSelf) {
    for (const key of files.keys()) {
      if ((includeSelf && key === path) || key.startsWith(path ? path + '/' : '')) files.delete(key);
    }
  }
  for (const { path } of layer) {
    const name = posix.basename(path);
    if (!name.startsWith('.wh.')) continue;
    const parent = posix.dirname(path) === '.' ? '' : posix.dirname(path);
    if (name === '.wh..wh..opq') hide(parent, false);
    else {
      assert.ok(name.length > 4 && !['.', '..'].includes(name.slice(4)), 'invalid OCI whiteout');
      hide(posix.join(parent, name.slice(4)), true);
    }
  }
  const parents = new Set();
  function rememberParents(path) {
    for (let parent = posix.dirname(path); parent !== '.' && !parents.has(parent); parent = posix.dirname(parent)) {
      parents.add(parent);
    }
  }
  for (const path of files.keys()) rememberParents(path);
  for (const entry of layer) {
    if (posix.basename(entry.path).startsWith('.wh.') || !entry.path) continue;
    if (entry.type !== '5' && parents.has(entry.path)) hide(entry.path, true);
    files.set(entry.path, entry);
    rememberParents(entry.path);
  }
}

function layerStream(path, mediaType, signal) {
  const source = createReadStream(path, { signal });
  if (mediaType === layerType) return source;
  assert.equal(mediaType, layerType + '+gzip', 'unsupported OCI layer compression');
  const decoder = createGunzip();
  source.on('error', error => decoder.destroy(error));
  decoder.on('close', () => source.destroy());
  return source.pipe(decoder);
}

export async function inspectLayout(layout, { os = 'linux', architecture = 'amd64', canary, signal }) {
  const index = await json(join(layout, 'index.json'));
  assert.ok(!JSON.stringify(index).includes(canary), 'planted .env canary found in the OCI index');
  const blobs = new Map();
  const layers = new Map();
  const images = [];
  const files = new Map();
  const blobDir = join(layout, 'blobs', 'sha256');
  async function check(descriptor) {
    const { digest, size, mediaType } = descriptor;
    assert.match(digest, digestPattern, 'invalid OCI descriptor digest');
    assert.ok(Number.isSafeInteger(size) && size >= 0, 'invalid OCI descriptor size');
    const path = join(blobDir, digest.slice(7));
    if (blobs.has(digest)) {
      assert.deepEqual(blobs.get(digest), { size, mediaType }, 'conflicting OCI descriptors');
      return path;
    }
    assert.equal((await stat(path)).size, size, `OCI descriptor size mismatch for ${digest}`);
    const hash = createHash('sha256');
    // Use a fresh scanner for each object; separate blobs do not share bytes.
    const rawScan = tracker(canary);
    for await (const bytes of createReadStream(path, { signal })) {
      hash.update(bytes);
      rawScan.scan(bytes);
    }
    assert.ok(!rawScan.found, 'planted .env canary found in an OCI blob');
    assert.equal('sha256:' + hash.digest('hex'), digest, `OCI descriptor digest mismatch for ${digest}`);
    blobs.set(digest, { size, mediaType });
    return path;
  }
  async function imageIndex(value, depth = 0, platform) {
    assert.ok(depth <= 8 && value.schemaVersion === 2 && Array.isArray(value.manifests), 'invalid OCI index');
    for (const descriptor of value.manifests) {
      const path = await check(descriptor);
      const hint = descriptor.platform ?? platform;
      if (platform && descriptor.platform) {
        assert.equal(descriptor.platform.os, platform.os, 'nested OCI index OS mismatch');
        assert.equal(descriptor.platform.architecture, platform.architecture, 'nested OCI index architecture mismatch');
      }
      if (descriptor.mediaType === indexType) await imageIndex(await json(path), depth + 1, hint);
      else {
        assert.equal(descriptor.mediaType, manifestType, 'unsupported OCI manifest type');
        const manifest = await json(path);
        assert.ok(manifest.schemaVersion === 2 && Array.isArray(manifest.layers), 'invalid OCI manifest');
        assert.equal(manifest.config.mediaType, configType, 'unsupported OCI image config type');
        const config = await json(await check(manifest.config));
        if (hint) {
          assert.equal(config.os, hint.os, 'OCI platform OS disagrees with config');
          assert.equal(config.architecture, hint.architecture, 'OCI platform architecture disagrees with config');
        }
        assert.ok(config.rootfs?.type === 'layers' && config.rootfs.diff_ids?.length === manifest.layers.length,
          'OCI rootfs does not describe its layers');
        for (const [i, layer] of manifest.layers.entries()) {
          const layerPath = await check(layer);
          if (!layers.has(layer.digest)) {
            const hash = createHash('sha256');
            const layerScan = tracker(canary);
            const entries = [];
            const stream = layerStream(layerPath, layer.mediaType, signal);
            let size = 0;
            await readTar((async function* () {
              for await (const bytes of stream) {
                size += bytes.length;
                assert.ok(size <= layerLimit, 'uncompressed OCI layer exceeds its size limit');
                hash.update(bytes);
                layerScan.scan(bytes);
                yield bytes;
              }
            })(), async (entry, payload) => {
              if (entry.path === binaryPath.slice(1) && entry.type === '0') {
                const binaryHash = createHash('sha256');
                const marker = tracker(rustScanMarker);
                for await (const bytes of payload) {
                  binaryHash.update(bytes);
                  marker.scan(bytes);
                }
                entry.binary = { digest: 'sha256:' + binaryHash.digest('hex'), marker: marker.found };
              }
              entries.push(entry);
            });
            assert.ok(!layerScan.found, 'planted .env canary found in an OCI layer');
            layers.set(layer.digest, { entries, diffId: 'sha256:' + hash.digest('hex') });
          }
          assert.equal(layers.get(layer.digest).diffId, config.rootfs.diff_ids[i], 'OCI layer diff ID mismatch');
        }
        if (config.os === os && config.architecture === architecture) images.push({ descriptor, manifest, config });
      }
    }
  }
  await imageIndex(index);
  assert.equal(images.length, 1, `expected one OCI image for ${os}/${architecture}`);
  assert.deepEqual((await readdir(blobDir)).sort(), [...blobs.keys()].map(digest => digest.slice(7)).sort(), 'unreferenced OCI blobs');
  const { descriptor, manifest, config } = images[0];
  for (const layer of manifest.layers) applyLayer(files, layers.get(layer.digest).entries);
  return {
    files, config: config.config, descriptor,
    digests: {
      index: await sha256(join(layout, 'index.json'), signal),
      manifest: descriptor.digest,
      config: manifest.config.digest,
      layers: manifest.layers.map((layer, i) => ({ digest: layer.digest, diffId: config.rootfs.diff_ids[i] })),
      binary: files.get(binaryPath.slice(1))?.binary?.digest,
    },
  };
}

export function assertRustImage({ files, config }, version, revision) {
  assert.deepEqual(config.Entrypoint, entrypoint);
  assert.deepEqual(config.Cmd, ['start']);
  assert.equal(config.User, `${imageUser}:${imageUser}`);
  assert.deepEqual(config.Healthcheck?.Test, ['CMD', binaryPath, 'healthcheck']);
  assert.equal(config.WorkingDir, '/app');
  assert.ok(Object.hasOwn(config.ExposedPorts ?? {}, imagePort + '/tcp'), 'missing exposed HTTP port');
  const env = new Map(config.Env.map(line => line.split(/=(.*)/s, 2)));
  assert.equal(env.size, config.Env.length, 'duplicate OCI environment name');
  for (const [key, value] of Object.entries({
    IMPLUVIUM_DATA_DIR: '/data', IMPLUVIUM_LIBRARY_DIR: '/library', IMPLUVIUM_SPA_DIR: '/app/spa',
    IMPLUVIUM_LISTEN: `${wildcardIpv4}:${imagePort}`,
  })) assert.equal(env.get(key), value, key);
  for (const name of [
    'DATABASE_URL', 'DATABASE_URL_FILE', 'IMPLUVIUM_EXTERNAL_URL', 'LD_LIBRARY_PATH', 'LD_PRELOAD',
    'DATA', 'LIBRARY', 'EXTERNAL_URL', 'NGINX_CONFIG', 'PORT', 'NODE_ENV', 'NUXT_TELEMETRY_DISABLED',
  ]) {
    assert.ok(!env.has(name), `unexpected baked-in environment variable ${name}`);
  }
  for (const [name, value] of Object.entries({
    version, revision, source: 'https://github.com/user2223/impluvium',
  })) assert.equal(config.Labels?.['org.opencontainers.image.' + name], value, `OCI ${name} label`);
  const binary = files.get(binaryPath.slice(1));
  assert.ok(binary?.binary?.marker && binary.mode & 0o111, 'Rust binary or scan marker missing');
  assert.deepEqual([binary.uid, binary.gid], [0, 0]);
  const data = files.get('data');
  assert.deepEqual([data?.type, data?.uid, data?.gid, data?.mode], ['5', imageUser, imageUser, 0o700]);
  for (const path of [
    'usr/bin/tini', 'etc/ssl/certs/ca-certificates.crt', 'library',
    'usr/lib/postgresql/18/bin/pg_dump', 'usr/lib/postgresql/18/bin/pg_restore',
    'app/spa/index.html', 'app/spa/loading.css', 'app/spa/csp-hashes.json',
  ]) assert.ok(files.has(path), `Rust runtime is missing /${path}`);
  assert.ok([...files.keys()].some(path => /^app\/spa\/flags\/.+\.svg$/.test(path)), 'SPA flags missing');
  for (const [path, entry] of files) {
    assert.ok(!/(?:^|\/)(?:\.git|\.env[^/]*|node_modules|prisma(?:\.config\.ts)?|nginx(?:\.conf)?|launch\.sh|torrential)(?:\/|$)/.test(path),
      `unexpected runtime path /${path}`);
    assert.ok(!/^(?:usr\/)?(?:local\/)?(?:s?bin)\/(?:node(?:js)?|npm|npx|pnpm|corepack|cargo|rustc|gcc|g\+\+|cc)$/.test(path),
      `unexpected runtime tool /${path}`);
    if (path.startsWith('app/')) {
      assert.ok(path === 'app/spa' || path.startsWith('app/spa/'), `unexpected /app entry /${path}`);
      assert.deepEqual([entry.uid, entry.gid], [0, 0], `SPA ownership for /${path}`);
    }
  }
}

// umoci selects by a reference annotation on the top-level descriptor. Only
// that local wrapper is generated here; the referenced blobs stay byte-for-byte.
export async function selectForBundle(layout, selected, descriptor) {
  await mkdir(selected);
  await symlink(join(layout, 'blobs'), join(selected, 'blobs'));
  await writeFile(join(selected, 'oci-layout'), '{"imageLayoutVersion":"1.0.0"}\n');
  await writeFile(join(selected, 'index.json'), JSON.stringify({
    schemaVersion: 2, mediaType: indexType, manifests: [{
      ...descriptor, annotations: { ...descriptor.annotations, 'org.opencontainers.image.ref.name': 'smoke' },
    }],
  }) + '\n');
}
