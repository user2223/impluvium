// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { isDeepStrictEqual, parseArgs } from 'node:util';

import { build, controlledConfiguration, optimizedArtifacts, sha256, sourceState } from './build.mjs';
import { isMain } from './cli.mjs';
import {
  BUSY_LIMIT_PERCENT, CPU_COUNT, MAX_CAPTURE_NS, MAX_TIMED_GAP_MS, MIN_ALLOWED_TICKS,
  MIN_BATCH_MS, PREFLIGHT_SAMPLES, SAMPLE_MS, TIMED_SAMPLE_MS,
  busy, hasSixCpus, isQuiet, machine, peakRss, snapshot, verificationSamples,
} from './linux.mjs';
import { CASES, GENERATOR_VERSION, generate } from './models.mjs';

export const RESULT_FORMAT_VERSION = 3;
const REPETITIONS = 5;
const WORKER_TIMEOUT_MS = 300_000;

async function preflight(cpus) {
  const samples = [];
  let previous = snapshot(cpus);
  for (let i = 0; i < PREFLIGHT_SAMPLES; i++) {
    await delay(SAMPLE_MS);
    const current = snapshot(cpus);
    samples.push(busy(previous, current));
    previous = current;
  }
  return samples;
}

export function measuredResult({ cpu, ...result }, cpus) {
  return { result, samples: verificationSamples(cpu, result.batchElapsedNs, cpus) };
}

async function measure(executable, file, fixture, cpus) {
  const child = spawn(executable, [file, fixture.publicKey, fixture.requestedId,
    String(MIN_BATCH_MS), String(TIMED_SAMPLE_MS), fixture.precheck ?? '-'], {
    stdio: ['pipe', 'pipe', 'inherit'], timeout: WORKER_TIMEOUT_MS, killSignal: 'SIGKILL',
  });
  let spawnError = false;
  child.on('error', () => { spawnError = true; });
  child.stdin.on('error', () => {}); // Worker exit is reported through the close event.
  const closed = new Promise(done => child.once('close', (code, signal) => done({ code, signal })));
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let samples = [];
  let result = null;
  let rssBytes = null;
  let exit;
  try {
    if ((await lines.next()).value === 'ready') {
      child.stdin.write('start\n');
      if ((await lines.next()).value === 'finished') {
        rssBytes = peakRss(child.pid);
        child.stdin.write('report\n');
        const line = await lines.next();
        if (!line.done) ({ samples, result } = measuredResult(JSON.parse(line.value), cpus));
      }
    }
  } finally {
    child.stdin.end();
    exit = await closed;
  }
  if (spawnError || exit.code !== 0) {
    return { samples, result: null, rssBytes: null, failure: { ...exit, spawnError } };
  }
  return { samples, result, rssBytes };
}

export function judge({ requestedFinal, build, finalSource, machine, records }) {
  const reasons = [];
  if (!requestedFinal) reasons.push('diagnostic_requested_or_partial_suite');
  if (build.profile !== 'release' || !optimizedArtifacts(build.artifacts) ||
      records.some(record => record.result && record.result.debugAssertions !== false)) {
    reasons.push('requires_optimized_release_without_debug_assertions');
  }
  if (!build.source.clean || !finalSource.clean || build.source.revision !== finalSource.revision ||
      build.source.lockSha256 !== finalSource.lockSha256) reasons.push('source_dirty_or_changed');
  if (!build.pinnedCompiler || build.overrides.length ||
      !controlledConfiguration(build.cargoConfiguration.before, build.cargoConfiguration.after)) {
    reasons.push('unqualified_build_configuration');
  }
  if (!hasSixCpus(machine)) reasons.push('requires_six_available_cpus');
  if (records.some(record => record.preflight.length !== PREFLIGHT_SAMPLES ||
      !isQuiet(record.preflight) || !isQuiet(record.samples))) reasons.push('external_cpu_busy_or_unavailable');
  if (records.some(record => !validMeasurement(record) ||
      !Number.isSafeInteger(record.result.batchElapsedNs) || record.result.batchElapsedNs < MIN_BATCH_MS * 1e6 ||
      record.result.elapsedNs > record.result.batchElapsedNs || !completeOutcomes(record.result))) {
    reasons.push('incomplete_measurement');
  }
  return reasons;
}

function validMeasurement({ result, rssBytes }) {
  return Number.isSafeInteger(result?.elapsedNs) && result.elapsedNs > 0 &&
    Number.isSafeInteger(rssBytes) && rssBytes > 0;
}

function completeOutcomes(result) {
  if (!Number.isSafeInteger(result?.iterations) || result.iterations < 1 || !Array.isArray(result.outcomes)) return false;
  let count = 0;
  for (const entry of result.outcomes) {
    if (!Number.isSafeInteger(entry?.count) || entry.count < 1 || !entry.outcome) return false;
    count += entry.count;
  }
  return count === result.iterations;
}

export function caseVerdict(fixture, records) {
  const expected = fixture.expected ?? {
    entries: fixture.entries, chunks: fixture.chunks, references: fixture.references,
  };
  const outcomesMatch = records.length > 0 && records.every(({ result }) => completeOutcomes(result) &&
    result.outcomes.every(entry => isDeepStrictEqual(entry.outcome, expected)));
  const precheckMatches = fixture.precheck ? records.every(record =>
    isDeepStrictEqual(record.result?.precheck, expected)) : null;
  const valid = records.filter(validMeasurement);
  const maxElapsedNs = valid.length ? Math.max(...valid.map(record => record.result.elapsedNs)) : null;
  const maxRssBytes = valid.length ? Math.max(...valid.map(record => record.rssBytes)) : null;
  const withinBudget = fixture.budget ? valid.length > 0 && valid.length === records.length &&
    (fixture.budget.seconds === undefined || maxElapsedNs <= fixture.budget.seconds * 1e9) &&
    maxRssBytes <= fixture.budget.rssBytes : null;
  return { outcomesMatch, precheckMatches, withinBudget, maxElapsedNs, maxRssBytes };
}

export const casesPassed = results => results.every(result =>
  result.outcomesMatch && result.precheckMatches !== false && result.withinBudget !== false);

async function main() {
  const { positionals: [out, ...extra], values } = parseArgs({
    allowPositionals: true,
    options: { case: { type: 'string', multiple: true }, repetitions: { type: 'string' },
      debug: { type: 'boolean' }, diagnostic: { type: 'boolean' } },
  });
  const ids = values.case ?? CASES;
  const repetitions = Number(values.repetitions ?? REPETITIONS);
  if (!out || extra.length || new Set(ids).size !== ids.length ||
      ids.some(id => !CASES.includes(id) && id !== 'smoke') ||
      !Number.isInteger(repetitions) || repetitions < 1 || repetitions > REPETITIONS) {
    throw new Error('usage: node run.mjs OUTPUT [--case ID ...] [--repetitions 1..5] [--debug] [--diagnostic]');
  }
  if (process.platform !== 'linux') throw new Error('measurements require Linux /proc accounting');
  const requestedFinal = !values.debug && !values.diagnostic && !values.case && repetitions === REPETITIONS;
  const output = resolve(out);
  mkdirSync(output);
  const machineParameters = machine();
  const { executable, parameters } = await build(output, values.debug);
  const fixturesPath = join(output, 'inputs');
  mkdirSync(fixturesPath);
  const results = [];
  const startedAt = new Date().toISOString();
  for (const id of ids) {
    console.error(`Measuring ${id} (${repetitions} repetitions)`);
    const fixture = generate(fixturesPath, id);
    const file = join(fixturesPath, fixture.file);
    const records = [];
    for (let repeat = 1; repeat <= repetitions; repeat++) {
      if (await sha256(file) !== fixture.envelopeSha256) throw new Error(`fixture digest changed for ${id}`);
      const quietBefore = await preflight(machineParameters.allowedCpus);
      const measured = await measure(executable, file, fixture, machineParameters.allowedCpus);
      records.push({ repeat, preflight: quietBefore, ...measured });
    }
    results.push({ fixture, ...caseVerdict(fixture, records), records });
  }
  const finalSource = await sourceState();
  const reasons = judge({ requestedFinal, build: parameters, finalSource,
    machine: machineParameters, records: results.flatMap(result => result.records) });
  const passed = casesPassed(results);
  const report = {
    resultFormatVersion: RESULT_FORMAT_VERSION, generatorVersion: GENERATOR_VERSION, startedAt,
    quality: reasons.length ? 'diagnostic' : 'final',
    qualificationIssues: reasons, passed,
    build: parameters, finalSource, machine: machineParameters,
    measurement: { repetitions, cpuCount: CPU_COUNT, profile: 'base', preflightSampleMs: SAMPLE_MS,
      timedSampleMs: TIMED_SAMPLE_MS, minBatchMs: MIN_BATCH_MS,
      preflightSamples: PREFLIGHT_SAMPLES, minAllowedTicks: MIN_ALLOWED_TICKS, busyLimitPercent: BUSY_LIMIT_PERCENT,
      maxCaptureNs: MAX_CAPTURE_NS, maxTimedGapMs: MAX_TIMED_GAP_MS,
      workerTimeoutMs: WORKER_TIMEOUT_MS, cache: 'read-through-before-each-repetition' },
    results,
  };
  writeFileSync(join(output, 'result.json'), JSON.stringify(report, null, 2) + '\n', { flag: 'wx' });
  if (!passed || (requestedFinal && reasons.length)) process.exitCode = 1;
}

if (isMain(import.meta.url)) await main();
