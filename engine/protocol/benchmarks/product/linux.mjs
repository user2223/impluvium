// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import { readFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { dirname, join, normalize } from 'node:path';

const CGROUP = '/sys/fs/cgroup';
export const BUSY_LIMIT_PERCENT = 2;
export const CPU_COUNT = 6;
export const SAMPLE_MS = 1000;
export const TIMED_SAMPLE_MS = 300;
export const PREFLIGHT_SAMPLES = 3;
export const MIN_BATCH_MS = 500;
export const MIN_ALLOWED_TICKS = 120;
export const MAX_CAPTURE_NS = 2_000_000;
export const MAX_TIMED_GAP_MS = 550;

const read = path => readFileSync(path, 'utf8').trim();
const optional = path => {
  try {
    return read(path);
  } catch {
    return null;
  }
};

function cgroupFile(path) {
  try {
    return read(path);
  } catch (error) {
    if (error.code === 'ENOENT') return null;
    throw error;
  }
}

function expandCpuList(text) {
  if (!/^\d+(?:-\d+)?(?:,\d+(?:-\d+)?)*$/.test(text)) throw new Error('invalid CPU affinity');
  const cpus = [];
  for (const item of text.split(',')) {
    const [first, last = first] = item.split('-').map(Number);
    for (let cpu = first; cpu <= last; cpu++) cpus.push(cpu);
  }
  return cpus;
}

export function cgroups(membership, readOptional = cgroupFile) {
  try {
    const unified = /^0::(\/.*)$/m.exec(membership)?.[1];
    if (!unified || normalize(unified) !== unified ||
        readOptional(join(CGROUP, 'cgroup.controllers')) === null) return null;
    const limits = [];
    for (let dir = join(CGROUP, unified.slice(1)); ; dir = dirname(dir)) {
      // Some hierarchies disable the controllers. A missing child directory
      // means the mount does not show the process's accounting hierarchy.
      if (dir !== CGROUP && readOptional(join(dir, 'cgroup.events')) === null) return null;
      limits.push({ cpuMax: readOptional(join(dir, 'cpu.max')), memoryMax: readOptional(join(dir, 'memory.max')) });
      if (dir === CGROUP) return limits;
    }
  } catch {
    return null;
  }
}

export function machine() {
  const cpu = read('/proc/cpuinfo').split(/\n\s*\n/)[0];
  const value = name => cpu.split('\n').find(line => line.split(':')[0].trim() === name)
    ?.split(':').slice(1).join(':').trim();
  const affinity = /^Cpus_allowed_list:\s+([^\n]+)$/m.exec(read('/proc/self/status'))?.[1];
  const memTotal = /^MemTotal:\s+(\d+) kB$/m.exec(read('/proc/meminfo'))?.[1];
  const allowedCpus = expandCpuList(affinity ?? '');
  return {
    os: process.platform,
    architecture: process.arch,
    kernel: /^[\d.]+/.exec(read('/proc/sys/kernel/osrelease'))?.[0] ?? null,
    cpuModel: value('model name') ?? value('Processor') ?? null,
    cpuFlags: (value('flags') ?? value('Features'))?.split(/\s+/).sort() ?? [],
    onlineCpuCount: expandCpuList(read('/sys/devices/system/cpu/online')).length,
    allowedCpus,
    availableParallelism: availableParallelism(),
    memoryBytes: memTotal ? Number(memTotal) * 1024 : null,
    cpuSettings: allowedCpus.map(cpu => {
      const base = `/sys/devices/system/cpu/cpu${cpu}`;
      const maxKhz = optional(join(base, 'cpufreq/cpuinfo_max_freq'));
      return { cpu, governor: optional(join(base, 'cpufreq/scaling_governor')),
        maxKhz: maxKhz ? Number(maxKhz) : null,
        threadSiblings: optional(join(base, 'topology/thread_siblings_list')) };
    }),
    cgroupV2: cgroups(read('/proc/self/cgroup')),
  };
}

export function hasSixCpus(machine) {
  return machine.allowedCpus.length === CPU_COUNT &&
    machine.availableParallelism === CPU_COUNT &&
    machine.cgroupV2?.length > 0 && machine.cgroupV2.every(({ cpuMax }) => {
      if (cpuMax === null) return true;
      const quota = /^(max|\d+) ([1-9]\d*)$/.exec(cpuMax);
      return Boolean(quota && (quota[1] === 'max' || Number(quota[1]) >= CPU_COUNT * Number(quota[2])));
    });
}

function workerTicks(processStat) {
  if (processStat == null) return 0;
  const fields = processStat.slice(processStat.lastIndexOf(')') + 1).trim().split(/\s+/);
  const own = Number(fields[11]) + Number(fields[12]);
  if (!Number.isSafeInteger(own) || own < 0) throw new Error('invalid verifier CPU counters');
  return own;
}

export function cpuCounters(stat, processStat, cpus) {
  const selected = new Set(cpus.map(cpu => `cpu${cpu}`));
  const sum = { total: 0, idle: 0 };
  let host;
  for (const line of stat.split('\n')) {
    const [label, ...rest] = line.split(/\s+/);
    if (label !== 'cpu' && !selected.has(label)) continue;
    const ticks = rest.slice(0, 8).map(Number);
    if (ticks.length !== 8 || ticks.some(tick => !Number.isSafeInteger(tick) || tick < 0)) {
      throw new Error('invalid CPU counters');
    }
    const total = ticks.reduce((a, b) => a + b, 0);
    // iowait and steal count as busy. Guest time is already in the first eight fields.
    const idle = ticks[3];
    if (label === 'cpu') {
      host = { total, idle };
    } else {
      sum.total += total;
      sum.idle += idle;
      selected.delete(label);
    }
  }
  if (!host || selected.size) throw new Error('missing CPU counters');
  return { host, allowed: sum, own: workerTicks(processStat) };
}

export function snapshot(cpus, pid) {
  try {
    return cpuCounters(read('/proc/stat'), pid ? read(`/proc/${pid}/stat`) : null, cpus);
  } catch {
    return null;
  }
}

export function busy(before, after, coveredShare = 1) {
  if (!before || !after) return null;
  const own = (after.ownBefore ?? after.own) - before.own;
  const percent = scope => {
    const total = after[scope].total - before[scope].total;
    const idle = after[scope].idle - before[scope].idle;
    if (total <= 0 || idle < 0 || idle > total || own < 0 || own > total) return null;
    // Charge all observed external activity to the covered verification time.
    return 100 * Math.max(0, total - idle - own) / (total * coveredShare);
  };
  return { hostPercent: percent('host'), allowedPercent: percent('allowed') };
}

export function isQuiet(samples) {
  return samples.length > 0 && samples.every(sample => sample &&
    Number.isFinite(sample.hostPercent) && sample.hostPercent <= BUSY_LIMIT_PERCENT &&
    Number.isFinite(sample.allowedPercent) && sample.allowedPercent <= BUSY_LIMIT_PERCENT);
}

export function timedSamples(snapshots, coveredShares = []) {
  const samples = [];
  for (let i = 1; i < snapshots.length; i++) {
    const before = snapshots[i - 1];
    const after = snapshots[i];
    const delta = before && after ? after.allowed.total - before.allowed.total : 0;
    const sample = busy(before, after, coveredShares[i - 1]);
    // A short final interval can only qualify independently, with advancing
    // counters and zero observed external ticks. Never average it into an
    // earlier interval. The first interval always needs a full sample.
    const quietTail = i > 1 && i === snapshots.length - 1 && delta > 0 &&
      sample?.hostPercent === 0 && sample.allowedPercent === 0;
    samples.push(delta >= MIN_ALLOWED_TICKS || quietTail ? sample : null);
  }
  return samples;
}

export function verificationSamples(window, batchElapsedNs, cpus) {
  if (!window || !Array.isArray(window.checkpoints)) return [];
  const { startNs, endNs, first, last } = window;
  const validNs = value => Number.isSafeInteger(value) && value >= 0;
  const stamped = point => validNs(point?.beforeNs) && validNs(point?.afterNs) && point.beforeNs <= point.afterNs;
  if (!validNs(startNs) || !validNs(endNs) || endNs <= startNs || endNs - startNs !== batchElapsedNs ||
      !stamped(first) || !stamped(last) || !window.checkpoints.every(stamped) ||
      first.afterNs > startNs || last.beforeNs < endNs ||
      startNs - first.beforeNs > MAX_CAPTURE_NS || last.afterNs - endNs > MAX_CAPTURE_NS) return [];

  const points = [first, ...window.checkpoints.filter(point =>
    point.beforeNs >= startNs && point.afterNs <= endNs), last];
  const coveredShares = [];
  for (let i = 1; i < points.length; i++) {
    const before = points[i - 1];
    const after = points[i];
    const from = i === 1 ? startNs : before.afterNs;
    const to = i === points.length - 1 ? endNs : after.beforeNs;
    const covered = to - from;
    const observed = after.afterNs - before.beforeNs;
    if (covered <= 0 || observed > MAX_TIMED_GAP_MS * 1e6) return [];
    coveredShares.push(covered / observed);
  }
  try {
    const snapshots = points.map(({ beforeNs, afterNs, counters }) => {
      if (afterNs - beforeNs > MAX_CAPTURE_NS || !counters ||
          typeof counters.ownBefore !== 'string' || typeof counters.ownAfter !== 'string') {
        throw new Error('unavailable timed CPU counters');
      }
      return { ...cpuCounters(counters.system, counters.ownAfter, cpus), ownBefore: workerTicks(counters.ownBefore) };
    });
    return timedSamples(snapshots, coveredShares);
  } catch {
    return [];
  }
}

export function peakRss(pid) {
  const status = optional(`/proc/${pid}/status`);
  const peak = /^VmHWM:\s+(\d+) kB$/m.exec(status ?? '')?.[1];
  return peak ? Number(peak) * 1024 : null;
}
