import path from 'node:path';
import { InputError, json, plainObject, problem } from '../ci/common.mjs';
import { toml } from '../ci/toml.mjs';

export const cratesReportingProductVersion = Object.freeze({
  'desktop/src-tauri/Cargo.toml': 'impluvium',
  'desktop/src-tauri/remote/Cargo.toml': 'remote',
  'server/crates/server-bin/Cargo.toml': 'server-bin',
  'torrential/Cargo.toml': 'torrential',
});

const number = '(0|[1-9][0-9]{0,4})';
const pattern = new RegExp(`^${number}\\.${number}\\.${number}(?:-(dev|rc)\\.([1-9][0-9]{0,4}))?$`);

function parseVersion(value) {
  const match = typeof value === 'string' && pattern.exec(value);
  if (!match) return null;
  const [, major, minor, patch, stage, sequence = '0'] = match;
  const parts = [major, minor, patch].map(Number);
  // Windows version fields are 16-bit, including the field reserved for the prerelease sequence.
  if (Math.max(...parts, Number(sequence)) > 65535) return null;
  return { parts, stage, sequence: Number(sequence) };
}

export function isProductVersion(value) {
  return parseVersion(value) !== null;
}

function validatedVersion(value) {
  const version = parseVersion(value);
  if (!version) throw new TypeError(`invalid product version ${JSON.stringify(value)}`);
  return version;
}

export function compareVersions(left, right) {
  const a = validatedVersion(left), b = validatedVersion(right);
  const stages = ['dev', 'rc', undefined];
  return a.parts[0] - b.parts[0] || a.parts[1] - b.parts[1] || a.parts[2] - b.parts[2] ||
    stages.indexOf(a.stage) - stages.indexOf(b.stage) || a.sequence - b.sequence;
}

export function linuxPackageVersion(value) {
  validatedVersion(value);
  return { version: value.replace('-', '~'), epoch: 0, release: '1' };
}

export function readProductVersion(root) {
  const file = path.join(root, 'Cargo.toml');
  const { data, entries } = toml(file);
  const version = data.workspace?.package?.version;
  if (!isProductVersion(version)) {
    const line = entries.find(entry => entry.keys.join('.') === 'workspace.package.version')?.line ?? 1;
    throw new InputError(problem(file, line, 'workspace.package.version must be MAJOR.MINOR.PATCH, optionally followed by -dev.N or -rc.N'));
  }
  return version;
}

export function releaseTags(event, ref, probeTag) {
  const tags = [];
  if ((event === 'push' || event === 'workflow_dispatch') && ref?.startsWith('refs/tags/')) {
    tags.push(ref.slice('refs/tags/'.length));
  }
  if (event === 'workflow_dispatch' && probeTag) tags.push(probeTag);
  return tags;
}

export function checkProductVersion(root, ...tags) {
  const version = readProductVersion(root);
  const issues = [];
  for (const [manifest, name] of Object.entries(cratesReportingProductVersion)) {
    const file = path.join(root, manifest);
    const { data, entries } = toml(file);
    const inherited = data.package?.version;
    if (data.package?.name !== name || !plainObject(inherited) || inherited.workspace !== true || Object.keys(inherited).length !== 1) {
      const line = entries.find(entry => entry.keys[0] === 'package' && entry.keys[1] === 'version')?.line ?? 1;
      issues.push(problem(file, line, `${name} must set package.version.workspace = true`));
    }
  }
  const file = path.join(root, 'desktop/src-tauri/tauri.conf.json');
  const config = json(file);
  if (!plainObject(config) || Object.hasOwn(config, 'version')) {
    issues.push(problem(file, 1, 'expected a Tauri config object without a version field'));
  }
  for (const tag of tags) {
    if (tag === undefined) continue;
    const taggedVersion = tag.startsWith('v') && parseVersion(tag.slice(1));
    if (!taggedVersion || taggedVersion.stage === 'dev') {
      issues.push(problem('<tag>', 1, `invalid release tag ${JSON.stringify(tag)}; expected vMAJOR.MINOR.PATCH or vMAJOR.MINOR.PATCH-rc.N`));
    } else if (tag !== `v${version}`) {
      issues.push(problem('<tag>', 1, `release tag ${JSON.stringify(tag)} does not match product version ${version}`));
    }
  }
  return { version, issues };
}
