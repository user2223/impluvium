// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import { Buffer } from 'node:buffer';
import { createHash, createPrivateKey, createPublicKey, sign } from 'node:crypto';
import { closeSync, mkdirSync, openSync, writeFileSync, writeSync } from 'node:fs';
import { join } from 'node:path';
import { parseArgs } from 'node:util';

import { isMain } from './cli.mjs';

export const GENERATOR_VERSION = 2;
const MIB = 1024 ** 2;
const PAYLOAD_LIMIT = 512 * MIB;
const METADATA_LIMIT = 16 * 1024;
const ENTRIES = 2_000_000;
const CHUNKS = 4_000_000;
const REFERENCES = 16_000_000;
const CHUNK_BYTES = 16 * MIB;
const PAYLOAD_TYPE = Buffer.from('application/vnd.impluvium.manifest.v3+protobuf');

const sha256 = bytes => createHash('sha256').update(bytes).digest();
const reject = (reason, field = '') => ({ reason, field });

function varint(value) {
  const bytes = [];
  do {
    const low = value % 128;
    value = Math.floor(value / 128);
    bytes.push(low + (value ? 128 : 0));
  } while (value);
  return Buffer.from(bytes);
}

const uint = (field, value) => Buffer.concat([varint(field * 8), varint(value)]);
const frame = (field, size) => Buffer.concat([varint(field * 8 + 2), varint(size)]);
const bytes = (field, value) => {
  const body = Buffer.from(value);
  return Buffer.concat([frame(field, body.length), body]);
};

const preamble = totalSize => Buffer.concat([
  uint(1, 3),
  bytes(2, '12345678-0000-4000-8000-000000000001'),
  bytes(3, '12345678-0000-4000-8000-000000000002'),
  bytes(4, uint(1, 1_700_000_000)),
  bytes(5, Buffer.concat([
    uint(1, 1),
    bytes(2, Buffer.concat([uint(1, 1), uint(2, 65536), uint(3, 262144), uint(4, 1048576)])),
  ])),
  ...(totalSize ? [uint(7, totalSize)] : []),
]);

function digestLabel(index) {
  const id = Buffer.alloc(32);
  id.writeUInt32BE(index + 1);
  return id;
}

const chunk = (index, size) => bytes(9, Buffer.concat([bytes(1, digestLabel(index)), uint(2, size)]));
const packed = indexes => bytes(7, Buffer.concat(indexes.map(varint)));
const file = (path, size, hash, references) => bytes(8, Buffer.concat([
  bytes(1, path), uint(2, 1), uint(3, size), bytes(4, hash), uint(5, 0o644), references,
]));
const directory = (path, extension = Buffer.alloc(0)) =>
  bytes(8, Buffer.concat([bytes(1, path), uint(2, 3), uint(5, 0o755), extension]));
const symlink = (target) => bytes(8, Buffer.concat([bytes(1, 'link'), uint(2, 2), bytes(6, target)]));
const pathFor = index => {
  const number = String(index).padStart(7, '0');
  return `assets/${number.slice(0, 3)}/file-${number}`;
};

function sequence(parts) {
  return { size: parts.reduce((sum, part) => sum + part.length, 0), parts: () => parts };
}

// Both models introduce every chunk before reusing it. Counts divide evenly.
function geometry(entries, chunks, references) {
  const perFile = references / entries;
  const groups = Math.min(entries, chunks / perFile);
  const stride = chunks / groups;
  return { perFile, groups, stride };
}

function indexedFile(index, model) {
  const { perFile, groups, stride } = model;
  const first = (index % groups) * stride;
  const indexes = Array.from({ length: perFile }, (_, i) => first + (i % stride));
  // The first index, count and stride determine the ordered sequence.
  const hash = digestLabel(first);
  hash.writeUInt32BE(perFile, 4);
  hash.writeUInt32BE(stride, 8);
  return file(pathFor(index).padEnd(model.pathBytes + Number(index < model.extraPaths), 'a'),
    perFile * model.chunkBytes, hash, packed(indexes));
}

const widths = [128, 16384, 2097152, 268435456];
const varintSize = value => 1 + widths.filter(limit => value >= limit).length;

function indexedModel(entries, chunks, references, targetSize) {
  const chunkBytes = 4096;
  const shape = { ...geometry(entries, chunks, references), pathBytes: targetSize ? 80 : 32,
    extraPaths: 0, chunkBytes };
  const head = preamble(references * chunkBytes);
  const perChunk = chunk(0, chunkBytes).length;
  const { perFile, groups, stride } = shape;
  const fixed = indexedFile(0, shape).length - perFile - varintSize(perFile);
  let size = head.length + chunks * perChunk;
  for (let group = 0; group < groups; group++) {
    let packedSize = 0;
    for (let i = 0; i < stride; i++) {
      packedSize += varintSize(group * stride + i);
    }
    packedSize *= perFile / stride;
    size += (fixed + varintSize(packedSize) + packedSize) * (entries / groups);
  }
  if (targetSize) {
    // Every entry body already needs a two-byte size prefix. Keep the path
    // length below 128 so each additional path byte adds exactly one wire byte.
    const extra = targetSize - size;
    if (extra < 0 || shape.pathBytes + Math.ceil(extra / entries) > 127) {
      throw new Error('cannot fill the payload with path bytes');
    }
    shape.pathBytes += Math.floor(extra / entries);
    shape.extraPaths = extra % entries;
    size = targetSize;
  }
  return {
    size,
    *parts() {
      yield head;
      for (let i = 0; i < entries; i++) yield indexedFile(i, shape);
      for (let i = 0; i < chunks; i++) yield chunk(i, chunkBytes);
    },
  };
}

function repeatedRecords(head, count, exemplar, record) {
  return {
    size: head.length + count * exemplar.length,
    *parts() {
      yield head;
      for (let i = 0; i < count; i++) yield record(i);
    },
  };
}

function fillUnknown(size) {
  // Field 100 has a two-byte tag. Search across length-prefix boundaries.
  for (let prefix = 3; prefix <= 7; prefix++) {
    const length = size - prefix;
    if (length >= 0 && frame(100, length).length === prefix) return bytes(100, Buffer.alloc(length));
  }
  throw new Error('cannot fill unknown field');
}

function singleChunk(size) {
  return sequence([preamble(size), file('file', size, digestLabel(0), packed([0])), chunk(0, size)]);
}

function features(count, length) {
  return sequence([preamble(0), ...Array.from({ length: count }, (_, i) =>
    bytes(6, String(i).padStart(2, '0').padEnd(length - 3, 'a') + '.v1'))]);
}

const longPath = 'a'.repeat(252) + (`/${'b'.repeat(255)}`).repeat(15) + '/end';
const small = () => indexedModel(8, 8, 32);

const cases = {
  'million': { payload: () => indexedModel(1_000_000, 250_000, 4_000_000),
    entries: 1_000_000, chunks: 250_000, references: 4_000_000, budget: { seconds: 5, rssBytes: 1024 ** 3 } },
  'largest': { payload: () => indexedModel(ENTRIES, CHUNKS, REFERENCES, PAYLOAD_LIMIT),
    entries: ENTRIES, chunks: CHUNKS, references: REFERENCES, budget: { seconds: 30, rssBytes: 3 * 1024 ** 3 } },
  'entries-over': { payload: () => repeatedRecords(preamble(0), ENTRIES + 1, directory(pathFor(0)),
    i => directory(pathFor(i))), precheck: 'manifest', expected: reject('element_limit_exceeded', 'Manifest.entries') },
  'chunks-over': { payload: () => repeatedRecords(preamble(0), CHUNKS + 1, chunk(0, 1),
    i => chunk(i, 1)), precheck: 'manifest', expected: reject('element_limit_exceeded', 'Manifest.chunks') },
  'references-over': { payload: () => {
    const half = REFERENCES / 2;
    return sequence([preamble(REFERENCES + 1),
      file('first', half, digestLabel(0), bytes(7, Buffer.alloc(half))),
      file('second', half + 1, digestLabel(0), Buffer.concat([bytes(7, Buffer.alloc(half)), uint(7, 0)])),
      chunk(0, 1)]);
  }, precheck: 'manifest', expected: reject('element_limit_exceeded') },
  'payload-over': {
    payload: () => {
      const head = preamble(0);
      const size = PAYLOAD_LIMIT + 1;
      const padding = frame(100, size - head.length - 7);
      if (padding.length !== 7) throw new Error('unexpected payload padding frame size');
      return {
        size,
        *parts() {
          yield head;
          yield padding;
          const zeros = Buffer.alloc(MIB);
          for (let left = size - head.length - padding.length; left > 0; left -= MIB) {
            yield zeros.subarray(0, Math.min(left, MIB));
          }
        },
      };
    },
    precheck: 'envelope', expected: reject('byte_limit_exceeded', 'Envelope.payload'),
  },
  'paths-at': { payload: () => sequence([preamble(0), directory(longPath), symlink(longPath)]),
    entries: 2, chunks: 0, references: 0 },
  'path-over': { payload: () => sequence([preamble(0), directory(longPath + 'x')]),
    precheck: 'manifest', expected: reject('byte_limit_exceeded', 'Entry.path') },
  'target-over': { payload: () => sequence([preamble(0), symlink(longPath + 'x')]),
    precheck: 'manifest', expected: reject('byte_limit_exceeded', 'Entry.symlink_target') },
  'component-over': { payload: () => sequence([preamble(0), directory('a'.repeat(256))]),
    expected: reject('path_component_too_long', 'Entry.path') },
  'chunk-min': { payload: () => singleChunk(1), entries: 1, chunks: 1, references: 1 },
  'chunk-zero': { payload: () => singleChunk(0), expected: reject('chunk_size_zero', 'Chunk.size') },
  'chunk-max': { payload: () => singleChunk(CHUNK_BYTES), entries: 1, chunks: 1, references: 1 },
  'chunk-over': { payload: () => singleChunk(CHUNK_BYTES + 1), expected: reject('chunk_size_too_large', 'Chunk.size') },
  'features-at': { payload: () => features(64, 128), expected: reject('unknown_required_feature', 'Manifest.required_features') },
  'features-over': { payload: () => features(65, 128), precheck: 'manifest',
    expected: reject('element_limit_exceeded', 'Manifest.required_features') },
  'feature-bytes-over': { payload: () => features(1, 129), precheck: 'manifest',
    expected: reject('byte_limit_exceeded', 'Manifest.required_features') },
  'metadata-at': { payload: small, metadata: METADATA_LIMIT, entries: 8, chunks: 8, references: 32 },
  'metadata-over': { payload: small, metadata: METADATA_LIMIT + 1, precheck: 'envelope', expected: reject('byte_limit_exceeded') },
  'envelope-over': { payload: () => cases.largest.payload(), metadata: METADATA_LIMIT + 1,
    expected: reject('response_too_large') },
  'signatures-at': { payload: small, signatures: 8, entries: 8, chunks: 8, references: 32 },
  'signatures-over': { payload: small, signatures: 9, precheck: 'envelope',
    expected: reject('element_limit_exceeded', 'Envelope.signatures') },
  'signature-invalid': { payload: () => sequence([preamble(0), Buffer.from([0])]), invalidSignature: true,
    expected: reject('invalid_signature', 'Signature.sig') },
  'id-mismatch': { payload: small, invalidId: true, expected: reject('manifest_id_mismatch') },
};

function unknownFields(entries, fields, malformed) {
  const head = preamble(0);
  const optional = uint(100, 1);
  const tail = Buffer.from([0]);
  // Fill an integral number of field occurrences without millions of Buffers.
  const flood = Buffer.alloc(fields * optional.length);
  flood.fill(optional);
  return {
    size: head.length + directory(pathFor(0), optional).length * entries + flood.length + Number(malformed),
    *parts() {
      yield head;
      for (let i = 0; i < entries; i++) yield directory(pathFor(i), optional);
      yield flood;
      if (malformed) yield tail;
    },
  };
}

Object.assign(cases, {
  'unknown-flood': { payload: () => unknownFields(1_000_000, 8_000_000, false),
    entries: 1_000_000, chunks: 0, references: 0, unknownFields: 9_000_000, budget: { rssBytes: 768 * MIB } },
  'unknown-malformed': { payload: () => unknownFields(17, 8_000_000, true),
    unknownFields: 8_000_017, expected: reject('malformed_wire') },
  'smoke': { payload: () => unknownFields(17, 32, false), entries: 17, chunks: 0, references: 0, unknownFields: 49 },
});

export const CASES = Object.keys(cases).filter(id => id !== 'smoke');

export function fixtureChecks(id) {
  const { expected = null, budget, precheck } = cases[id];
  return { expected, budget, precheck };
}

function signingKey(index) {
  const prefix = Buffer.from('302e020100300506032b657004220420', 'hex');
  const seed = sha256(Buffer.from(`impluvium product benchmark key ${index}`));
  return createPrivateKey({ key: Buffer.concat([prefix, seed]), format: 'der', type: 'pkcs8' });
}

function signature(message, index, invalid) {
  const key = signingKey(index);
  const publicKey = createPublicKey(key).export({ format: 'der', type: 'spki' }).subarray(-32);
  const id = sha256(publicKey).subarray(0, 8);
  const sig = sign(null, message, key);
  if (invalid) sig[32] ^= 1;
  return { publicKey, wire: bytes(3, Buffer.concat([bytes(1, id), bytes(2, sig)])) };
}

function writeEnvelope(path, parts) {
  const fd = openSync(path, 'wx');
  const hash = createHash('sha256');
  try {
    for (const part of parts) {
      for (let offset = 0; offset < part.length;) {
        const count = writeSync(fd, part, offset, part.length - offset);
        if (!count) throw new Error('short write of envelope');
        offset += count;
      }
      hash.update(part);
    }
  } finally {
    closeSync(fd);
  }
  return hash.digest('hex');
}

export function generate(directoryPath, id) {
  if (!Object.hasOwn(cases, id)) throw new Error(`unknown case ${id}`);
  const { payload, metadata, signatures = 1, invalidSignature, invalidId,
    entries, chunks, references, unknownFields: unknown } = cases[id];
  const model = payload();
  const prefix = Buffer.from(`DSSEv1 ${PAYLOAD_TYPE.length} ${PAYLOAD_TYPE} ${model.size} `);
  const message = Buffer.allocUnsafe(prefix.length + model.size);
  prefix.copy(message);
  let end = prefix.length;
  for (const part of model.parts()) {
    if (end + part.length > message.length) throw new Error(`payload size overflow in ${id}`);
    end += part.copy(message, end);
  }
  if (end !== message.length) throw new Error(`payload size mismatch in ${id}`);
  const body = message.subarray(prefix.length);
  const manifestId = sha256(body).toString('hex');
  const first = signature(message, 0, invalidSignature);
  // Only the primary key is trusted. Multiple signatures are used on small fixtures.
  const other = Array.from({ length: signatures - 1 }, (_, i) =>
    signature(message, i + 1, false).wire);
  const head = Buffer.concat([bytes(1, PAYLOAD_TYPE), frame(2, body.length)]);
  const parts = [head, body, first.wire, ...other];
  let metadataBytes = head.length + first.wire.length + other.reduce((sum, part) => sum + part.length, 0);
  if (metadata !== undefined) {
    parts.push(fillUnknown(metadata - metadataBytes));
    metadataBytes = metadata;
  }
  const file = `${id}.bin`;
  const envelopeSha256 = writeEnvelope(join(directoryPath, file), parts);
  return {
    id, file, payloadBytes: body.length, metadataBytes, envelopeBytes: body.length + metadataBytes,
    envelopeSha256, manifestId, requestedId: invalidId ? '00'.repeat(32) : manifestId,
    publicKey: first.publicKey.toString('hex'), signatures, entries, chunks, references,
    unknownFields: unknown, ...fixtureChecks(id),
  };
}

if (isMain(import.meta.url)) {
  const { positionals: [output, ...ids] } = parseArgs({ allowPositionals: true });
  if (!output || !ids.length || new Set(ids).size !== ids.length || ids.some(id => !Object.hasOwn(cases, id))) {
    throw new Error('usage: node models.mjs OUTPUT CASE... (see README.md for cases)');
  }
  mkdirSync(output);
  const fixtures = ids.map(id => generate(output, id));
  writeFileSync(join(output, 'inputs.json'), JSON.stringify({ generatorVersion: GENERATOR_VERSION, fixtures }, null, 2) + '\n');
}
