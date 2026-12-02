// SPDX-License-Identifier: 0BSD
// Compares two files of decisions (one JSON object per line) on the same saved inputs: the protected
// Rust input (`diff-dump`) and the independent reference reader (`reference-decisions.mjs`).
// A decision is compared as a whole: accept or reject, reason, field and semantic result.
// A line that either side marks `skipped` is counted and not compared.
//
// Usage: node compare-decisions.mjs RUST.jsonl REFERENCE.jsonl [--known known-differences.json] [--show N]
// Exit status: 0 when at least one decision was compared and no difference remains, 1 on differences, 2 on a usage or input error.
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export function canonical(value) {
  if (Array.isArray(value)) return '[' + value.map(canonical).join(',') + ']';
  if (value !== null && typeof value === 'object') {
    return '{' + Object.keys(value).sort().map(key => JSON.stringify(key) + ':' + canonical(value[key])).join(',') + '}';
  }
  return JSON.stringify(value);
}

export function parseDecisions(text, label) {
  const decisions = new Map();
  for (const [index, line] of text.split('\n').entries()) {
    if (!line.trim()) continue;
    let value;
    try { value = JSON.parse(line); } catch { throw new Error(`${label}: line ${index + 1} is not JSON`); }
    if (typeof value?.input !== 'string' || typeof value?.stage !== 'string') throw new Error(`${label}: line ${index + 1} lacks input or stage`);
    const key = value.input + '|' + value.stage;
    if (decisions.has(key)) throw new Error(`${label}: repeated decision ${key}`);
    decisions.set(key, value);
  }
  return decisions;
}

export function compareDecisions(left, right, known = new Set()) {
  const result = { compared: 0, skipped: 0, known: 0, onlyLeft: [], onlyRight: [], differences: [] };
  for (const [key, a] of left) {
    const b = right.get(key);
    if (!b) { result.onlyLeft.push(key); continue; }
    if (a.skipped !== undefined || b.skipped !== undefined) { result.skipped++; continue; }
    result.compared++;
    if (canonical(a) !== canonical(b)) {
      if (known.has(key)) result.known++;
      else result.differences.push({ key, left: a, right: b });
    }
  }
  for (const key of right.keys()) if (!left.has(key)) result.onlyRight.push(key);
  return result;
}

// An empty comparison proves nothing, so it is never clean.
export function isClean(result) {
  return result.compared > 0 && !result.differences.length && !result.onlyLeft.length && !result.onlyRight.length;
}

function main(args) {
  const files = [], options = { known: undefined, show: 10 };
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--known') options.known = args[++i];
    else if (args[i] === '--show') options.show = Number(args[++i]);
    else files.push(args[i]);
  }
  if (files.length !== 2 || !Number.isSafeInteger(options.show)) {
    console.error('usage: node compare-decisions.mjs RUST.jsonl REFERENCE.jsonl [--known FILE] [--show N]');
    return 2;
  }
  try {
    const known = new Set(options.known ? JSON.parse(readFileSync(options.known, 'utf8')).known.map(item => item.input + '|' + item.stage) : []);
    const result = compareDecisions(parseDecisions(readFileSync(files[0], 'utf8'), files[0]), parseDecisions(readFileSync(files[1], 'utf8'), files[1]), known);
    console.log(`compared=${result.compared} skipped=${result.skipped} known=${result.known} differences=${result.differences.length} onlyRust=${result.onlyLeft.length} onlyReference=${result.onlyRight.length}`);
    for (const item of result.differences.slice(0, options.show)) console.log(`DIFFERENCE ${item.key}\n  rust:      ${canonical(item.left)}\n  reference: ${canonical(item.right)}`);
    for (const key of result.onlyLeft.slice(0, options.show)) console.log(`ONLY IN RUST ${key}`);
    for (const key of result.onlyRight.slice(0, options.show)) console.log(`ONLY IN REFERENCE ${key}`);
    return isClean(result) ? 0 : 1;
  } catch (error) {
    console.error('compare-decisions: ' + (error instanceof Error ? error.message : String(error)));
    return 2;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = main(process.argv.slice(2));
