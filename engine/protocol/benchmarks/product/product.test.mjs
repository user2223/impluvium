// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import assert from 'node:assert/strict';
import { Buffer } from 'node:buffer';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { closeSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, symlinkSync } from 'node:fs';
import { basename, join } from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const generator = fileURLToPath(new URL('models.mjs', import.meta.url));
const outputRoot = fileURLToPath(new URL('../../../../target/', import.meta.url));
const ids = [
  'smoke', 'paths-at', 'path-over', 'target-over', 'component-over',
  'chunk-min', 'chunk-zero', 'chunk-max', 'chunk-over',
  'features-at', 'features-over', 'feature-bytes-over', 'metadata-at', 'metadata-over',
  'signatures-at', 'signatures-over', 'signature-invalid', 'id-mismatch',
];

let directory, inputs;

function readGenerated(output, cases) {
  execFileSync(process.execPath, [generator, output, ...cases], { stdio: 'inherit' });
  const { fixtures } = JSON.parse(readFileSync(join(output, 'inputs.json'), 'utf8'));
  return Object.fromEntries(fixtures.map(record => [record.id, {
    record, envelope: readFileSync(join(output, record.file)),
  }]));
}

before(() => {
  mkdirSync(outputRoot, { recursive: true });
  directory = mkdtempSync(join(outputRoot, 'product-smoke-'));
  inputs = readGenerated(join(directory, 'fixtures'), ids);
});
after(() => {
  if (directory) rmSync(directory, { recursive: true });
});

function fields(buffer) {
  let offset = 0;
  function varint() {
    let value = 0;
    for (let factor = 1; ; factor *= 128) {
      assert.ok(offset < buffer.length);
      const byte = buffer[offset++];
      value += (byte & 127) * factor;
      if (byte < 128) return value;
    }
  }
  const result = [];
  while (offset < buffer.length) {
    const tag = varint();
    const wire = tag & 7;
    let value;
    if (wire === 0) {
      value = varint();
    } else {
      assert.equal(wire, 2);
      const width = varint();
      assert.ok(offset + width <= buffer.length);
      value = buffer.subarray(offset, offset + width);
      offset += width;
    }
    result.push({ number: tag >> 3, value });
  }
  return result;
}

const values = (buffer, field) => fields(buffer).filter(item => item.number === field).map(item => item.value);
const payload = id => values(inputs[id].envelope, 2)[0];
const hash = value => createHash('sha256').update(value).digest('hex');

function verifyEnvelope(id) {
  const { record, envelope } = inputs[id];
  const type = values(envelope, 1)[0];
  const body = payload(id);
  const signatures = values(envelope, 3);
  const [keyId] = values(signatures[0], 1);
  const [signature] = values(signatures[0], 2);
  const rawKey = Buffer.from(record.publicKey, 'hex');
  const der = Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), rawKey]);
  const key = createPublicKey({ key: der, format: 'der', type: 'spki' });
  const message = Buffer.concat([Buffer.from(`DSSEv1 ${type.length} ${type} ${body.length} `), body]);
  assert.equal(keyId.toString('hex'), hash(rawKey).slice(0, 16));
  return verify(null, message, key, signature);
}

test('smoke envelope and receipt are identical across generation runs', () => {
  const again = readGenerated(join(directory, 'again'), ['smoke']);
  assert.deepEqual(again.smoke, inputs.smoke);
  const { record, envelope } = inputs.smoke;
  assert.equal(record.envelopeBytes, envelope.length);
  assert.equal(record.envelopeSha256, hash(envelope));
  assert.equal(record.manifestId, hash(payload('smoke')));
  assert.equal(record.requestedId, record.manifestId);
});

test('smoke signs the raw payload including unknown fields across 17 entries', () => {
  assert.ok(verifyEnvelope('smoke'));
  const entries = values(payload('smoke'), 8);
  assert.equal(entries.length, 17);
  assert.ok(entries.every(entry => values(entry, 100).length === 1));
  assert.equal(values(payload('smoke'), 100).length, 32);
});

test('path and target fixtures hit the byte and component boundaries', () => {
  const [directoryEntry, symlinkEntry] = values(payload('paths-at'), 8);
  const path = values(directoryEntry, 1)[0];
  assert.equal(path.length, 4096);
  assert.deepEqual(values(symlinkEntry, 6)[0], path);
  assert.equal(Math.max(...path.toString().split('/').map(component => component.length)), 255);
  for (const [id, field, length] of [['path-over', 1, 4097], ['target-over', 6, 4097], ['component-over', 1, 256]]) {
    assert.equal(values(values(payload(id), 8)[0], field)[0].length, length);
  }
});

test('chunk fixtures carry the intended sizes and a matching index', () => {
  for (const [id, size] of [['chunk-min', 1], ['chunk-zero', 0], ['chunk-max', 16_777_216], ['chunk-over', 16_777_217]]) {
    const [chunk] = values(payload(id), 9);
    const [file] = values(payload(id), 8);
    assert.deepEqual(values(chunk, 2), [size]);
    assert.deepEqual(values(file, 3), [size]);
    assert.deepEqual(values(file, 4), values(chunk, 1));
    assert.deepEqual(values(file, 7), [Buffer.of(0)]);
  }
});

test('feature fixtures distinguish maximum count from count and value overflow', () => {
  for (const [id, count, length] of [['features-at', 64, 128], ['features-over', 65, 128], ['feature-bytes-over', 1, 129]]) {
    const features = values(payload(id), 6);
    assert.equal(features.length, count);
    assert.ok(features.every(feature => feature.length === length));
    assert.deepEqual(features.map(String), features.map(String).sort());
  }
});

test('envelope lengths, signature limits and authentication failures are distinct', () => {
  for (const [id, size] of [['metadata-at', 16384], ['metadata-over', 16385]]) {
    assert.equal(inputs[id].envelope.length - payload(id).length, size);
    assert.ok(verifyEnvelope(id));
  }
  assert.equal(values(inputs['signatures-at'].envelope, 3).length, 8);
  assert.equal(values(inputs['signatures-over'].envelope, 3).length, 9);
  assert.ok(verifyEnvelope('signatures-at'));
  assert.ok(!verifyEnvelope('signature-invalid'));
  assert.ok(verifyEnvelope('id-mismatch'));
  const { requestedId, manifestId } = inputs['id-mismatch'].record;
  assert.notEqual(requestedId, manifestId);
});

function checkModule(script) {
  execFileSync(process.execPath, ['--input-type=module', '-e', script], {
    cwd: fileURLToPath(new URL('.', import.meta.url)), stdio: 'inherit',
  });
}

const buildFixture = `
  import { buildEvidence } from './build.mjs';
  const target = 'x86_64-unknown-linux-gnu';
  const names = ['product_manifest_verifier', 'impluvium_client', 'impluvium_protocol'];
  const profile = { opt_level: '3', debug_assertions: false };
  const artifacts = names.map((name, index) => ({ target: { name, kind: [index ? 'lib' : 'example'] }, profile }));
  const invocations = names.map((name, index) => ({ status: 0,
    args: ['--crate-name', name, '--crate-type', index ? 'lib' : 'bin', '--target', target, '-C', 'opt-level=3'] }));
  const evidence = (profiles = artifacts, calls = invocations) => buildEvidence(profiles, calls, target);
`;

const qualificationFixture = `
  ${buildFixture}
  const source = { revision: 'a'.repeat(40), clean: true, lockSha256: 'b'.repeat(64) };
  const build = { source, profile: 'release', pinnedCompiler: true,
    overrides: [], artifacts: evidence(), cargoConfiguration: { before: [], after: [] } };
  const machine = { allowedCpus: [0, 1, 2, 3, 4, 5], availableParallelism: 6, cgroupV2: [{ cpuMax: 'max 100000' }] };
  const quiet = { hostPercent: 0, allowedPercent: 2 };
  const record = { preflight: [quiet, quiet, quiet], samples: [quiet], rssBytes: 4096,
    result: { elapsedNs: 123, batchElapsedNs: 500_000_000, iterations: 20, debugAssertions: false,
      outcomes: [{ count: 20, outcome: { entries: 0, chunks: 0, references: 0 } }] } };
  const input = { requestedFinal: true, build, finalSource: source, machine, records: [record] };
`;

const cpuFixture = String.raw`
  const cpus = [0, 1, 2, 3, 4, 5];
  function point(ms, total, external, ownBefore = 0, ownAfter = ownBefore) {
    const row = (label, ticks, active) => label + ' ' + active + ' 0 0 ' + (ticks - active) + ' 0 0 0 0';
    const system = [row('cpu', total, external), ...cpus.map(cpu =>
      row('cpu' + cpu, Math.floor((total + cpu) / cpus.length), cpu === 0 ? external : 0))].join('\n');
    const worker = ticks => '7 (benchmark worker) ' + Array.from({ length: 13 }, (_, i) => i === 11 ? ticks : 0).join(' ');
    return { beforeNs: ms * 1e6, afterNs: ms * 1e6,
      counters: { system, ownBefore: worker(ownBefore), ownAfter: worker(ownAfter) } };
  }
`;

test('activity samples remove only worker CPU and fail closed on missing accounting', () => {
  checkModule(String.raw`
    import assert from 'node:assert/strict';
    import { busy, cpuCounters, isQuiet } from './linux.mjs';
    const stat = 'cpu 40 0 50 500 20 0 0 10 2 1\ncpu7 0 0 50 500 20 0 0 10 2 1';
    const fields = Array.from({ length: 13 }, () => '0');
    fields[11] = '40';
    fields[12] = '30';
    const latest = cpuCounters(stat, '135 (a worker name)) ' + fields.join(' '), [7]);
    assert.deepEqual(latest, { host: { total: 620, idle: 500 }, allowed: { total: 580, idle: 500 }, own: 70 });
    const baseline = { host: { total: 520, idle: 475 }, allowed: { total: 480, idle: 475 }, own: 0 };
    assert.deepEqual(busy(baseline, latest), { hostPercent: 5, allowedPercent: 5 });
    assert.ok(!isQuiet([busy(baseline, latest)]));
    assert.ok(!isQuiet([busy(latest, latest)]));
    assert.ok(!isQuiet([busy(null, latest)]));
    assert.throws(() => cpuCounters(stat, null, [8]), /missing CPU counters/);
  `);
});

test('qualification refuses debug, active CPUs, missing samples and fewer than six CPUs', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { judge } from './run.mjs';
    ${qualificationFixture}
    assert.deepEqual(judge(input), []);
    assert.ok(judge({ ...input, build: { ...build, profile: 'dev' } }).includes('requires_optimized_release_without_debug_assertions'));
    assert.ok(judge({ ...input, records: [{ ...record, result: { ...record.result, debugAssertions: true } }] })
      .includes('requires_optimized_release_without_debug_assertions'));
    assert.ok(judge({ ...input, records: [{ ...record, samples: [{ ...quiet, allowedPercent: 3 }] }] })
      .includes('external_cpu_busy_or_unavailable'));
    assert.ok(judge({ ...input, records: [{ ...record, samples: [] }] }).includes('external_cpu_busy_or_unavailable'));
    assert.ok(judge({ ...input, machine: { ...machine, cgroupV2: [{ cpuMax: '500000 100000' }] } })
      .includes('requires_six_available_cpus'));
  `);
});

test('the cgroup mount root contributes its quota for both root and nested membership', () => {
  checkModule(String.raw`
    import assert from 'node:assert/strict';
    import { cgroups, hasSixCpus } from './linux.mjs';
    const root = '/sys/fs/cgroup';
    const files = new Map([
      [root + '/cgroup.controllers', 'cpu memory'],
      [root + '/cpu.max', '100000 100000'],
      [root + '/nested/cgroup.events', 'populated 1'],
      [root + '/nested/cpu.max', 'max 100000'],
    ]);
    const read = path => files.get(path) ?? null;
    const eligible = membership => hasSixCpus({ allowedCpus: [0, 1, 2, 3, 4, 5],
      availableParallelism: 6, cgroupV2: cgroups(membership, read) });
    assert.deepEqual(cgroups('0::/\n', read), [{ cpuMax: '100000 100000', memoryMax: null }]);
    assert.equal(eligible('0::/\n'), false);
    assert.equal(eligible('0::/nested\n'), false);
    files.set(root + '/cpu.max', 'max 100000');
    assert.equal(eligible('0::/\n'), true);
    files.delete(root + '/cpu.max');
    assert.equal(eligible('0::/\n'), true);
    assert.equal(eligible('0::/nested\n'), true);
    assert.equal(eligible('0::/missing\n'), false);
    assert.equal(cgroups('0::/\n', path => {
      if (path === root + '/cpu.max') throw new Error('unreadable quota');
      return read(path);
    }), null);
  `);
});

test('closing CPU samples detect a loaded verification before any subsequent idle time', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { busy, isQuiet, timedSamples } from './linux.mjs';
    import { measuredResult } from './run.mjs';
    ${cpuFixture}
    const reading = (total, external) => ({ host: { total, idle: total - external },
      allowed: { total, idle: total - external }, own: 0 });
    const start = reading(600, 0);
    const afterIdle = reading(1200, 10);
    assert.ok(isQuiet([busy(start, afterIdle)]));
    const cpu = { startNs: 0, endNs: 200_000_000, first: point(0, 600, 0),
      checkpoints: [], last: point(200, 720, 10) };
    const closed = measuredResult({ cpu, batchElapsedNs: 200_000_000 }, cpus).samples;
    assert.deepEqual(closed, [{ hostPercent: 1000 / 120, allowedPercent: 1000 / 120 }]);
    assert.ok(!isQuiet(closed));
    assert.deepEqual(timedSamples([start, reading(660, 0)]), [null]);
    assert.ok(isQuiet(timedSamples([start, reading(900, 0)])));
    assert.ok(!isQuiet(timedSamples([start, reading(1200, 0), reading(1260, 20)])));
  `);
});

test('a loaded short closing interval cannot borrow idle ticks from an earlier interval', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { cpuCounters, isQuiet, timedSamples } from './linux.mjs';
    import { measuredResult } from './run.mjs';
    ${cpuFixture}
    const reading = (ms, total, external) => {
      const { system, ownAfter } = point(ms, total, external).counters;
      return cpuCounters(system, ownAfter, cpus);
    };
    assert.ok(100 * 10 / 660 < 2);
    assert.ok(!isQuiet(timedSamples([reading(0, 600, 0), reading(1000, 1200, 0), reading(1100, 1260, 10)])));
    const cpu = { startNs: 0, endNs: 600_000_000, first: point(0, 600, 0),
      checkpoints: [point(500, 900, 0)], last: point(600, 960, 10) };
    const samples = last => measuredResult({ cpu: { ...cpu, last }, batchElapsedNs: cpu.endNs }, cpus).samples;
    const busy = samples(cpu.last);
    assert.deepEqual(busy, [{ hostPercent: 0, allowedPercent: 0 }, null]);
    assert.ok(!isQuiet(busy));
    assert.ok(!isQuiet(samples(point(600, 900, 0))));
    assert.ok(isQuiet(samples(point(600, 960, 0))));
  `);
});

test('message delivery delay cannot extend the measured CPU window', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { isQuiet } from './linux.mjs';
    import { judge, measuredResult } from './run.mjs';
    ${cpuFixture}
    ${qualificationFixture}
    const cpu = { startNs: 0, endNs: 503_000_000, first: point(0, 600, 0),
      checkpoints: [], last: point(503, 902, 10) };
    const publish = window => measuredResult({ ...record.result, cpu: window, batchElapsedNs: cpu.endNs }, cpus);
    const exact = publish(cpu);
    const delayed = point(953, 1170, 10);
    assert.ok(100 * 10 / 570 < 2);
    assert.deepEqual(exact.samples, [{ hostPercent: 1000 / 302, allowedPercent: 1000 / 302 }]);
    assert.ok(!Object.hasOwn(exact.result, 'cpu'));
    assert.ok(judge({ ...input, records: [{ ...record, ...exact }] }).includes('external_cpu_busy_or_unavailable'));
    assert.deepEqual(publish({ ...cpu, last: delayed }).samples, []);
    assert.deepEqual(publish({ ...cpu, endNs: delayed.beforeNs, last: delayed }).samples, []);
    const withOutsideCheckpoint = publish({ ...cpu, checkpoints: [delayed] });
    assert.deepEqual(withOutsideCheckpoint.samples, exact.samples);
    const good = publish({ ...cpu, last: point(503, 902, 0) });
    assert.ok(isQuiet(good.samples));
    assert.deepEqual(judge({ ...input, records: [{ ...record, ...good }] }), []);
    const withWorkerTicks = publish({ ...cpu, last: point(503, 902, 12, 4, 12) });
    assert.deepEqual(withWorkerTicks.samples, [{ hostPercent: 800 / 302, allowedPercent: 800 / 302 }]);
    const readOverhang = { startNs: 1_000_000, endNs: 501_000_000, checkpoints: [],
      first: { ...point(0, 600, 0), afterNs: 1_000_000 },
      last: { ...point(501, 900, 6), afterNs: 502_000_000 } };
    assert.ok(!isQuiet(measuredResult({ cpu: readOverhang, batchElapsedNs: 500_000_000 }, cpus).samples));
    const missed = { ...cpu, endNs: 2_000_000_000, last: point(2000, 1800, 0) };
    assert.deepEqual(measuredResult({ cpu: missed, batchElapsedNs: missed.endNs }, cpus).samples, []);
  `);
});

test('user and ancestor Cargo configuration cannot qualify a build', () => {
  checkModule(String.raw`
    import assert from 'node:assert/strict';
    import { join, resolve } from 'node:path';
    import { cargoConfiguration, controlledConfiguration } from './build.mjs';
    const parent = resolve('parent'), root = join(parent, 'checkout'), home = resolve('cache');
    const files = new Map([[join(root, '.cargo', 'config.toml'), '[alias]\nexample = "test"\n']]);
    const collect = () => cargoConfiguration(root, home, path => files.get(path) ?? null);
    const clean = collect();
    assert.ok(controlledConfiguration(clean, clean));
    const ancestor = join(parent, '.cargo', 'config.toml');
    files.set(ancestor, '[build]\nrustc-wrapper = "wrapper"\n');
    assert.equal(collect().at(-1).scope, 'ancestor');
    assert.ok(!controlledConfiguration(collect(), collect()));
    files.delete(ancestor);
    files.set(join(home, 'config'), '[profile.release.package.impluvium-protocol]\nopt-level = 0\n');
    assert.equal(collect().at(-1).scope, 'cargo_home');
    assert.ok(!controlledConfiguration(clean, collect()));
    files.clear();
    files.set(join(root, '.cargo', 'config.toml'), 'include = "elsewhere.toml"\n');
    assert.ok(!controlledConfiguration(collect(), collect()));
  `);
});

test('the example and both verifier libraries require optimized artifact profiles and actual rustc flags', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { optimizedArtifacts } from './build.mjs';
    ${buildFixture}
    assert.ok(optimizedArtifacts(evidence()));
    for (const index of [0, 1, 2]) {
      const badProfiles = artifacts.with(index, { ...artifacts[index], profile: { ...profile, opt_level: '0' } });
      const badCalls = invocations.with(index, { ...invocations[index], args: [...invocations[index].args, '-Copt-level=0'] });
      assert.ok(!optimizedArtifacts(evidence(badProfiles)));
      assert.ok(!optimizedArtifacts(evidence(artifacts, badCalls)));
      assert.ok(!optimizedArtifacts(evidence(artifacts, invocations.filter((_, i) => i !== index))));
    }
    const flags = invocations[2];
    const debug = invocations.with(2, { ...flags, args: [...flags.args, '--codegen=debug-assertions=yes'] });
    assert.ok(!optimizedArtifacts(evidence(artifacts, debug)));
    const unoptimized = invocations.with(2, { ...flags, args: [...flags.args, '--codegen', 'opt_level=0'] });
    assert.ok(!optimizedArtifacts(evidence(artifacts, unoptimized)));
  `);
});

test('build overrides are named and refused, and incremental compiler flags independently disqualify', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { buildOverrides, optimizedArtifacts } from './build.mjs';
    import { judge } from './run.mjs';
    ${qualificationFixture}
    const env = { CARGO_HOME: 'cache', RUSTUP_HOME: 'toolchains', PATH: 'tools',
      CARGO_INCREMENTAL: '1', CARGO_PROFILE_RELEASE_LTO: 'fat', CARGO_ENCODED_RUSTFLAGS: '',
      CARGO_BUILD_TARGET: 'other', CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER: 'runner',
      CARGO_FUTURE_BUILD_SETTING: '1', RUSTFLAGS: '-C opt-level=0', RUSTUP_TOOLCHAIN: 'explicit',
      CC_x86_64_unknown_linux_gnu: 'cc', TARGET_CFLAGS: '-O0', AWS_LC_SYS_USE_PREBUILT: '1' };
    const overrides = buildOverrides(env);
    assert.deepEqual(overrides, Object.keys(env).filter(key => !['CARGO_HOME', 'RUSTUP_HOME', 'PATH'].includes(key)).sort());
    for (const override of overrides) {
      const detected = buildOverrides({ [override]: env[override] });
      assert.deepEqual(judge({ ...input, build: { ...build, overrides: detected } }), ['unqualified_build_configuration']);
    }
    for (const index of [0, 1, 2]) {
      const call = invocations[index];
      const incremental = index % 2 ? ['--codegen=incremental=private-cache'] : ['-C', 'incremental=private-cache'];
      const actual = evidence(artifacts, invocations.with(index, { ...call, args: [...call.args, ...incremental] }));
      assert.equal(actual[index].compiler[0].incremental, true);
      assert.ok(!JSON.stringify(actual).includes('private-cache'));
      assert.ok(!optimizedArtifacts(actual));
      assert.deepEqual(judge({ ...input, build: { ...build, artifacts: actual } }),
        ['requires_optimized_release_without_debug_assertions']);
    }
  `);
});

test('parser limit cases require the expected verdict from the wire precheck', () => {
  assert.equal(inputs['path-over'].record.precheck, 'manifest');
  assert.equal(inputs['signatures-over'].record.precheck, 'envelope');
  checkModule(`
    import assert from 'node:assert/strict';
    import { fixtureChecks } from './models.mjs';
    import { casesPassed, caseVerdict } from './run.mjs';
    const manifest = ['entries-over', 'chunks-over', 'references-over', 'path-over', 'target-over', 'features-over', 'feature-bytes-over'];
    const envelope = ['payload-over', 'metadata-over', 'signatures-over'];
    for (const [kind, ids] of [['manifest', manifest], ['envelope', envelope]]) {
      for (const id of ids) {
        const fixture = fixtureChecks(id);
        assert.equal(fixture.precheck, kind);
        const outcome = fixture.expected;
        const report = precheck => caseVerdict(fixture, [{ rssBytes: 4096, result: {
          elapsedNs: 123, iterations: 1, outcomes: [{ count: 1, outcome }], precheck,
        } }]);
        assert.equal(report(null).outcomesMatch, true);
        assert.equal(report(null).precheckMatches, false);
        assert.equal(casesPassed([report(null)]), false);
        assert.equal(casesPassed([report({ reason: 'malformed_wire', field: '' })]), false);
        assert.equal(casesPassed([report(outcome)]), true);
      }
    }
  `);
});

test('accepting the unknown-field flood still fails beyond its RSS allowance', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { fixtureChecks } from './models.mjs';
    import { casesPassed, caseVerdict } from './run.mjs';
    const fixture = { entries: 1_000_000, chunks: 0, references: 0, ...fixtureChecks('unknown-flood') };
    const cap = 768 * 1024 ** 2;
    assert.equal(fixture.budget.rssBytes, cap);
    const result = { elapsedNs: 123, iterations: 1,
      outcomes: [{ count: 1, outcome: { entries: 1_000_000, chunks: 0, references: 0 } }] };
    const verdict = rss => caseVerdict(fixture, [{ result, rssBytes: cap }, { result, rssBytes: rss }]);
    assert.ok(casesPassed([verdict(cap)]));
    assert.equal(verdict(cap + 1).outcomesMatch, true);
    assert.equal(verdict(cap + 1).withinBudget, false);
    assert.ok(!casesPassed([verdict(cap + 1)]));
    assert.ok(!casesPassed([verdict(null)]));
    const timed = { ...fixture, budget: fixtureChecks('million').budget };
    assert.equal(caseVerdict(timed, [{ rssBytes: cap, result: { ...result, elapsedNs: 5_000_000_001 } }]).withinBudget, false);
  `);
});

test('every iteration must match even when the final verdict is correct', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { casesPassed, caseVerdict, judge } from './run.mjs';
    ${qualificationFixture}
    const acceptance = { entries: 8, chunks: 8, references: 32 };
    const rejection = { reason: 'element_limit_exceeded', field: 'Envelope.signatures' };
    for (const [expected, wrong] of [[acceptance, rejection], [rejection, acceptance]]) {
      const fixture = { expected };
      const outcomeRuns = outcomes => caseVerdict(fixture, [{ ...record, result: {
        ...record.result, iterations: 2, outcomes, outcome: expected,
      } }]);
      assert.ok(casesPassed([outcomeRuns([{ count: 2, outcome: expected }])]));
      assert.ok(!casesPassed([outcomeRuns([{ count: 1, outcome: wrong }, { count: 1, outcome: expected }])]));
      for (const count of [0, 1, 3]) {
        assert.ok(!casesPassed([outcomeRuns([{ count, outcome: expected }])]));
      }
      assert.ok(!casesPassed([outcomeRuns([])]));
    }
    const missing = { ...record, result: { ...record.result, outcomes: [{ count: 1, outcome: acceptance }] } };
    assert.ok(judge({ ...input, records: [missing] }).includes('incomplete_measurement'));
  `);
});

test('both CLIs execute when import.meta.main is absent', () => {
  const hook = `import { registerHooks } from 'node:module';
    registerHooks({ load(url, context, nextLoad) {
      const result = nextLoad(url, context);
      if (/\\/(models|run)\\.mjs$/.test(url)) {
        result.source = Buffer.from(result.source).toString().replaceAll('import.meta.main', 'undefined');
      }
      return result;
    } });`;
  const runner = fileURLToPath(new URL('run.mjs', import.meta.url));
  for (const cli of [generator, runner]) {
    const stderr = join(directory, basename(cli) + '.stderr');
    const fd = openSync(stderr, 'wx');
    try {
      const result = spawnSync(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent(hook), cli], {
        stdio: ['ignore', 'ignore', fd],
      });
      assert.ifError(result.error);
      assert.equal(result.status, 1);
    } finally {
      closeSync(fd);
    }
    assert.ok(readFileSync(stderr, 'utf8').includes('usage: node ' + basename(cli) + ' OUTPUT'));
  }
});

test('both CLIs execute through a preserved symlinked entry path', () => {
  const alias = join(directory, 'benchmark-link');
  symlinkSync(fileURLToPath(new URL('.', import.meta.url)), alias, 'dir');
  for (const name of ['models.mjs', 'run.mjs']) {
    const stderr = join(directory, name + '.symlink.stderr');
    const fd = openSync(stderr, 'wx');
    try {
      const result = spawnSync(process.execPath, ['--preserve-symlinks-main', join(alias, name)], {
        stdio: ['ignore', 'ignore', fd],
      });
      assert.ifError(result.error);
      assert.equal(result.status, 1);
    } finally {
      closeSync(fd);
    }
    assert.ok(readFileSync(stderr, 'utf8').includes('usage: node ' + name + ' OUTPUT'));
  }
  const out = join(directory, 'symlink-output');
  execFileSync(process.execPath, ['--preserve-symlinks-main', join(alias, 'models.mjs'), out, 'smoke'], { stdio: 'inherit' });
  assert.deepEqual(readFileSync(join(out, 'smoke.bin')), inputs.smoke.envelope);
});

test('identical ordered chunks have the same whole-file digest label', () => {
  const entries = values(payload('signatures-at'), 8);
  assert.deepEqual(values(entries[0], 7), values(entries[2], 7));
  assert.deepEqual(values(entries[0], 4), values(entries[2], 4));
  assert.notDeepEqual(values(entries[0], 7), values(entries[1], 7));
  assert.notDeepEqual(values(entries[0], 4), values(entries[1], 4));
  assert.notDeepEqual(values(entries[0], 4), values(values(payload('signatures-at'), 9)[0], 1));
});

test('the public index identifies the generator and report formats exactly', () => {
  checkModule(`
    import assert from 'node:assert/strict';
    import { readFileSync } from 'node:fs';
    import { GENERATOR_VERSION } from './models.mjs';
    import { RESULT_FORMAT_VERSION } from './run.mjs';
    const index = JSON.parse(readFileSync('results/index.json', 'utf8'));
    assert.equal(index.generatorVersion, GENERATOR_VERSION);
    assert.equal(index.resultFormatVersion, RESULT_FORMAT_VERSION);
  `);
});
