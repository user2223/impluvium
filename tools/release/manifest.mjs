import { isDeepStrictEqual } from 'node:util';
import { InputError, plainObject, problem } from '../ci/common.mjs';
import { pinFile, readPins } from '../ci/pin-list.mjs';
import { readProductVersion } from '../packaging/product-version.mjs';
import { parseStrictJson } from './strict-json.mjs';

export const payloads = Object.freeze({
  'server-image': { kind: 'oci-archive', file: 'server-image.tar' },
  'client-linux-deb': { kind: 'deb', suffix: '.deb' },
  'client-linux-rpm': { kind: 'rpm', suffix: '.rpm' },
  'client-linux-appimage': { kind: 'appimage', suffix: '.AppImage' },
  'third-party-licenses': { kind: 'license-archive' },
  'debug-symbols': { kind: 'debug-archive' },
});

export const manifestName = 'release-manifest';
export const sumsName = 'sha256sums';
export const metadataFiles = Object.freeze({ [manifestName]: 'release-manifest.json', [sumsName]: 'SHA256SUMS' });
export const plannedSource = 'product-sources';
export const plannedMessage = `${plannedSource}: planned, not yet delivered`;

const toolchainPins = {
  node: 'NODE_VERSION', pnpm: 'PNPM_PACKAGE_MANAGER',
  rust_stable: 'RUST_STABLE_VERSION', rust_nightly: 'RUST_NIGHTLY_VERSION',
};
const packageManagerPin = /^pnpm@(\d+\.\d+\.\d+)\+sha512\.[a-f0-9]{128}$/;
const versionPin = /^(?:v?\d[0-9A-Za-z.+~-]*|nightly-\d{4}-\d{2}-\d{2}|[A-F0-9]{8})$/;
export const sha256Pattern = /^[a-f0-9]{64}$/;
const filePattern = /^[A-Za-z0-9][A-Za-z0-9._+~-]{0,254}$/;

export function expect(condition, file, message) {
  if (!condition) throw new InputError(problem(file, 1, message));
}

export function fields(value, names, file, subject) {
  expect(plainObject(value) && Object.keys(value).length === names.length &&
    names.every(name => Object.hasOwn(value, name)), file, `${subject} must have fields ${names.join(', ')}`);
}

export function deliveryFile(name, file) {
  if (typeof file !== 'string' || !filePattern.test(file)) return false;
  if (Object.hasOwn(metadataFiles, name)) return file === metadataFiles[name];
  if (Object.values(metadataFiles).includes(file)) return false;
  const contract = payloads[name];
  if (contract.file) return file === contract.file;
  return !contract.suffix || file.endsWith(contract.suffix);
}

function buildInputs(root) {
  const pins = readPins(root);
  const toolchains = {}, image_digests = {}, input_pins = {};
  const packageManager = packageManagerPin.exec(pins.PNPM_PACKAGE_MANAGER);
  expect(packageManager, pinFile, 'expected a pinned pnpm version and SHA-512');
  for (const [name, key] of Object.entries(toolchainPins)) {
    const version = name === 'pnpm' ? packageManager[1] : pins[key];
    expect(versionPin.test(version), pinFile, `${key} must name a toolchain version`);
    toolchains[name] = version;
  }
  for (const key of Object.keys(pins).sort()) {
    const value = pins[key];
    if (key.endsWith('_URL')) continue;
    if (key.endsWith('_IMAGE')) {
      const match = /@(?<digest>sha256:[a-f0-9]{64})$/.exec(value);
      expect(match, pinFile, `${key} must have a pinned SHA-256 image digest`);
      image_digests[key] = match.groups.digest;
    } else if (key.endsWith('_ACTION')) {
      const match = /@(?<revision>[a-f0-9]{40})$/.exec(value);
      expect(match, pinFile, `${key} must have a full action revision`);
      input_pins[key] = match.groups.revision;
    } else {
      const valid = key === 'PNPM_PACKAGE_MANAGER' ||
        (key.endsWith('_VERSION') && versionPin.test(value)) || (key.endsWith('_SHA256') && sha256Pattern.test(value));
      expect(valid, pinFile, `unsupported or invalid input pin ${key}`);
      input_pins[key] = value;
    }
  }
  expect(Object.keys(image_digests).length, pinFile, 'expected pinned images');
  return { toolchains, image_digests, input_pins };
}

export function manifestHeader(root, run, file) {
  const version = readProductVersion(root);
  expect(run.tag === null || (run.tag === `v${version}` && !version.includes('-dev.')), file,
    'release tag does not match the product version or is a development tag');
  return {
    schema: 1, version, tag: run.tag, git_sha: run.git_sha,
    ci: { run_id: run.run_id, run_attempt: run.run_attempt }, ...buildInputs(root),
  };
}

export function releaseManifest(header, files) {
  return {
    ...header,
    artifacts: Object.entries(payloads).map(([name, { kind }]) => {
      const { file, size, sha256 } = files.get(name);
      return { name, kind, os: 'linux', arch: 'x86_64', file, size, sha256 };
    }),
    test_inputs: [],
    planned_artifacts: [plannedSource],
  };
}

export const manifestBytes = manifest => Buffer.from(JSON.stringify(manifest, null, 2) + '\n');

export function checkManifest(bytes, expected) {
  const file = metadataFiles[manifestName];
  const manifest = parseStrictJson(bytes.toString('utf8'), file);
  fields(manifest, Object.keys(expected), file, 'schema 1 manifest');
  for (const key of Object.keys(expected)) {
    if (key === 'artifacts') continue;
    expect(isDeepStrictEqual(manifest[key], expected[key]), file, `${key} differs from the release contract or run inputs`);
  }
  expect(Array.isArray(manifest.artifacts), file, 'artifacts must be an array');
  const byName = new Map(expected.artifacts.map(artifact => [artifact.name, artifact]));
  for (const artifact of manifest.artifacts) {
    fields(artifact, ['name', 'kind', 'os', 'arch', 'file', 'size', 'sha256'], file, 'payload entry');
    expect(typeof artifact.name === 'string' && Object.hasOwn(payloads, artifact.name), file, 'unknown payload artifact name');
    const reference = byName.get(artifact.name);
    expect(reference, file, `duplicate payload artifact ${artifact.name}`);
    for (const key of Object.keys(reference)) {
      expect(artifact[key] === reference[key], file, `${artifact.name} has a mismatched ${key}`);
    }
    byName.delete(artifact.name);
  }
  expect(!byName.size, file, `missing payload artifacts ${[...byName.keys()].join(', ')}`);
  expect(bytes.equals(manifestBytes(expected)), file, 'expected canonical schema 1 bytes');
}
