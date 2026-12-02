// SPDX-License-Identifier: 0BSD
// Prints the independent reference reader's decision for every saved input below a directory, one JSON
// line each, in the same form as the Rust `diff-dump`. It needs Node 24 (the reference sources are
// TypeScript that Node runs directly) and no installed packages; the BLAKE3 function of the reference's
// own dependency is used when it happens to be installed. A manifest is skipped only when its validation actually
// reaches the hash and the function is missing; every earlier rejection is still a decision.
//
// Usage: node reference-decisions.mjs DIRECTORY
import { closeSync, openSync, readFileSync, readSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { Rejection, scanBinary } from '../../conformance/reference/src/profile.ts';
import { scanJson } from '../../conformance/reference/src/json-profile.ts';
import { manifestSemantics, verifyEnvelope } from '../../conformance/reference/src/documents.ts';
import { seedPublicKey } from '../../conformance/reference/src/ed25519.ts';
import { loadAsset, readIndex } from '../../conformance/reference/src/loader.ts';

// Shared with the Rust side: the input bound and the synthetic key seeds (keys.json).
const LIMIT = 65536;
const seeds = JSON.parse(readFileSync(new URL('./keys.json', import.meta.url), 'utf8')).seeds;
const publicKey = name => seedPublicKey(Buffer.from(seeds[name], 'hex')).toString('hex');
const trusted = {
  manifest: [{ publicKeyHex: publicKey('content'), role: 'content' }],
  descriptor: [{ publicKeyHex: publicKey('content'), role: 'content' }],
  ticket: [{ publicKeyHex: publicKey('ticket'), role: 'depot-ticket', status: 'current' }],
  session: [{ publicKeyHex: publicKey('device'), role: 'device' }],
  pairing: [{ publicKeyHex: publicKey('device'), role: 'device' }],
};

async function optionalBlake3() {
  try {
    const url = new URL('../../conformance/reference/node_modules/@noble/hashes/blake3.js', import.meta.url);
    const module = await import(url.href);
    const hash = module.blake3 ?? module.default?.blake3;
    return typeof hash === 'function' ? hash : undefined;
  } catch { return undefined; }
}

// A rejection is a decision. Any other exception is the reference reader failing, kept visible as a difference.
function rejection(error) {
  if (!(error instanceof Rejection)) return { crash: error instanceof Error ? error.message : String(error) };
  return { accepted: false, reason: error.reason, field: error.field };
}

function readAtMost(path, count) {
  const descriptor = openSync(path, 'r');
  try {
    const buffer = Buffer.alloc(count);
    let filled = 0;
    while (filled < count) {
      const read = readSync(descriptor, buffer, filled, count - filled, null);
      if (!read) break;
      filled += read;
    }
    return buffer.subarray(0, filled);
  } finally { closeSync(descriptor); }
}

export function savedInputs(root) {
  if (!statSync(root).isDirectory()) throw new Error(`${root} is not a directory`);
  const found = [];
  // A class directory may be absent; one that exists must be readable throughout.
  const list = path => {
    try { return readdirSync(path); } catch (error) { if (error?.code === 'ENOENT') return undefined; throw error; }
  };
  for (const cls of ['binary', 'json', 'envelope']) {
    for (const name of list(join(root, cls)) ?? []) {
      const files = list(join(root, cls, name));
      if (!files) throw new Error(`${cls}/${name} vanished while listing`);
      for (const file of files) if (file.endsWith('.bin')) found.push(`${cls}/${name}/${file}`);
    }
  }
  return found.sort();
}

export async function decisions(root) {
  const index = await readIndex();
  const schema = await loadAsset('schema.json', index), unicode = await loadAsset('unicode16.json', index);
  const blake3 = await optionalBlake3();
  const lines = [];
  for (const input of savedInputs(root)) {
    const [cls, name] = input.split('/');
    const stages = cls === 'envelope' ? (name === 'manifest' ? ['envelope', 'document'] : ['envelope']) : [cls];
    const bytes = readAtMost(join(root, input), LIMIT + 1);
    for (const stage of stages) {
      let decision;
      if (bytes.length > LIMIT) decision = { skipped: 'too_large' };
      else {
        try {
          if (stage === 'binary') decision = { accepted: true, value: scanBinary(bytes, name, schema, { limit: LIMIT }) };
          else if (stage === 'json') decision = { accepted: true, value: scanJson(bytes, name, schema, LIMIT) };
          else if (stage === 'envelope') decision = { accepted: true, validKeys: verifyEnvelope(bytes, name, trusted[name], schema).validKeys.length };
          else {
            const checked = verifyEnvelope(bytes, name, trusted[name], schema);
            decision = { accepted: true, warnings: manifestSemantics(checked.model, unicode, {}, blake3).warnings.length };
          }
        } catch (error) { decision = error instanceof Error && error.message === 'BLAKE3 semantic gate requires container dependency' ? { skipped: 'blake3_unavailable' } : rejection(error); }
      }
      lines.push(JSON.stringify({ ...decision, input, stage }));
    }
  }
  return lines;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [root, ...extra] = process.argv.slice(2);
  if (!root || extra.length) { console.error('usage: node reference-decisions.mjs DIRECTORY'); process.exitCode = 2; }
  else {
    try { for (const line of await decisions(root)) console.log(line); }
    catch (error) { console.error('reference-decisions: ' + (error instanceof Error ? error.stack : String(error))); process.exitCode = 2; }
  }
}
