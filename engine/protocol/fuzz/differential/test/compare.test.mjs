// SPDX-License-Identifier: 0BSD
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { canonical, compareDecisions, isClean, parseDecisions } from '../compare-decisions.mjs';

const line = value => JSON.stringify(value);
const script = fileURLToPath(new URL('../compare-decisions.mjs', import.meta.url));

test('canonical form ignores key order and keeps types', () => {
  assert.equal(canonical({ b: 1, a: { d: [1, '1'], c: null } }), canonical({ a: { c: null, d: [1, '1'] }, b: 1 }));
  assert.notEqual(canonical({ a: 1 }), canonical({ a: '1' }));
});

test('equal decisions in any key order compare clean', () => {
  const left = parseDecisions(line({ input: 'a', stage: 'binary', accepted: true, value: { x: 1 } }), 'left');
  const right = parseDecisions(line({ stage: 'binary', value: { x: 1 }, input: 'a', accepted: true }), 'right');
  const result = compareDecisions(left, right);
  assert.equal(result.compared, 1);
  assert.ok(isClean(result));
});

test('a different reason, field or semantic result is a difference', () => {
  const base = { input: 'a', stage: 'binary', accepted: false, reason: 'malformed_wire', field: 'Envelope.payload' };
  for (const change of [{ reason: 'duplicate_field' }, { field: '' }, { accepted: true }, { warnings: 1 }]) {
    const result = compareDecisions(parseDecisions(line(base), 'l'), parseDecisions(line({ ...base, ...change }), 'r'));
    assert.equal(result.differences.length, 1, JSON.stringify(change));
    assert.ok(!isClean(result));
  }
});

test('skipped decisions and known differences do not count as differences', () => {
  const left = parseDecisions(line({ input: 'a', stage: 'envelope', skipped: 'too_large' }) + '\n' + line({ input: 'b', stage: 'json', accepted: true }), 'l');
  const right = parseDecisions(line({ input: 'a', stage: 'envelope', accepted: true }) + '\n' + line({ input: 'b', stage: 'json', accepted: false }), 'r');
  const result = compareDecisions(left, right, new Set(['b|json']));
  assert.deepEqual([result.skipped, result.known, result.differences.length], [1, 1, 0]);
  assert.ok(isClean(result));
});

test('inputs present on one side only are reported', () => {
  const result = compareDecisions(parseDecisions(line({ input: 'a', stage: 's' }), 'l'), parseDecisions(line({ input: 'b', stage: 's' }), 'r'));
  assert.deepEqual([result.onlyLeft, result.onlyRight], [['a|s'], ['b|s']]);
  assert.ok(!isClean(result));
});

test('an empty comparison is not clean', () => {
  const result = compareDecisions(parseDecisions('', 'l'), parseDecisions('', 'r'));
  assert.equal(result.compared, 0);
  assert.ok(!isClean(result));
});

test('malformed lines and repeated decisions are input errors', () => {
  assert.throws(() => parseDecisions('not json', 'f'), /not JSON/);
  assert.throws(() => parseDecisions(line({ input: 'a' }), 'f'), /lacks input or stage/);
  assert.throws(() => parseDecisions(line({ input: 'a', stage: 's' }) + '\n' + line({ input: 'a', stage: 's' }), 'f'), /repeated/);
});

test('the command line exits 0, 1 and 2', () => {
  const directory = mkdtempSync(join(tmpdir(), 'compare-decisions-'));
  try {
    const same = join(directory, 'same.jsonl'), other = join(directory, 'other.jsonl');
    writeFileSync(same, line({ input: 'a', stage: 's', accepted: true }) + '\n');
    writeFileSync(other, line({ input: 'a', stage: 's', accepted: false }) + '\n');
    const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: 'utf8' }).status;
    assert.equal(run(same, same), 0);
    assert.equal(run(same, other), 1);
    const empty = join(directory, 'empty.jsonl');
    writeFileSync(empty, '');
    assert.equal(run(empty, empty), 1);
    assert.equal(run(same), 2);
    assert.equal(run(same, join(directory, 'missing.jsonl')), 2);
  } finally { rmSync(directory, { recursive: true, force: true }); }
});
