// SPDX-License-Identifier: 0BSD
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { decisions, savedInputs } from '../reference-decisions.mjs';

function saved(files) {
  const root = mkdtempSync(join(tmpdir(), 'reference-decisions-'));
  for (const [path, bytes] of Object.entries(files)) {
    mkdirSync(join(root, path, '..'), { recursive: true });
    writeFileSync(join(root, path), bytes);
  }
  return root;
}

test('decisions follow the saved layout, sorted, with reasons and fields', async () => {
  const root = saved({
    'binary/Envelope/b.bin': Buffer.from([0x0a, 1, 0x61, 0x0a, 1, 0x62]),
    'binary/Envelope/a.bin': Buffer.from([0x0a, 1, 0x61]),
    'json/Discovery/c.bin': '{}',
    'envelope/manifest/d.bin': Buffer.from([0x0a, 1, 0x61]),
    'envelope/ticket/e.bin': Buffer.alloc(0),
    'envelope/ticket/ignored.txt': 'not an input',
  });
  try {
    assert.deepEqual(savedInputs(root), ['binary/Envelope/a.bin', 'binary/Envelope/b.bin', 'envelope/manifest/d.bin', 'envelope/ticket/e.bin', 'json/Discovery/c.bin']);
    const lines = (await decisions(root)).map(line => JSON.parse(line));
    const by = (input, stage) => lines.find(line => line.input === input && line.stage === stage);
    assert.equal(by('binary/Envelope/a.bin', 'binary').accepted, true);
    assert.equal(by('binary/Envelope/a.bin', 'binary').value.payload_type, 'a');
    assert.deepEqual([by('binary/Envelope/b.bin', 'binary').reason, by('binary/Envelope/b.bin', 'binary').field], ['duplicate_field', 'Envelope.payload_type']);
    assert.equal(by('json/Discovery/c.bin', 'json').accepted, true);
    assert.equal(by('envelope/manifest/d.bin', 'envelope').reason, 'no_signatures');
    assert.equal(by('envelope/manifest/d.bin', 'document').reason, 'no_signatures');
    assert.equal(by('envelope/ticket/e.bin', 'envelope').reason, 'no_signatures');
    assert.equal(lines.length, 6);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('inputs above the shared bound are skipped, not decided', async () => {
  const root = saved({ 'binary/Envelope/big.bin': Buffer.alloc(65537) });
  try {
    const [line] = (await decisions(root)).map(item => JSON.parse(item));
    assert.deepEqual(line, { skipped: 'too_large', input: 'binary/Envelope/big.bin', stage: 'binary' });
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('an unknown message is a visible crash, not a silent pass', async () => {
  const root = saved({ 'binary/NoSuchMessage/x.bin': Buffer.alloc(0) });
  try {
    const [line] = (await decisions(root)).map(item => JSON.parse(item));
    assert.equal(typeof line.crash, 'string');
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('a missing or non-directory root is an error, not an empty result', async () => {
  const root = saved({ 'binary/Envelope/a.bin': Buffer.alloc(0) });
  try {
    await assert.rejects(decisions(join(root, 'absent')));
    await assert.rejects(decisions(join(root, 'binary', 'Envelope', 'a.bin')));
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('an unreadable class directory is an error, not a smaller corpus', () => {
  const root = saved({ 'json/Discovery/a.bin': '{}' });
  try {
    assert.equal(savedInputs(root).length, 1);
    writeFileSync(join(root, 'binary'), 'not a directory');
    assert.throws(() => savedInputs(root));
  } finally { rmSync(root, { recursive: true, force: true }); }
});
