import { createHash } from 'node:crypto';
import { constants } from 'node:fs';
import { lstat, mkdir, open, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { read } from '../ci/common.mjs';
import { checkManifest, deliveryFile, expect, fields, manifestBytes, manifestHeader, manifestName, metadataFiles,
  payloads, plannedMessage, plannedSource, releaseManifest, sha256Pattern, sumsName } from './manifest.mjs';
import { parseStrictJson } from './strict-json.mjs';

const checkOutputs = new Set(['protocol-schema-evidence', 'protocol-product-evidence', 'server-image-evidence']);
const failureOutput = 'rust-image-smoke';
const payloadNames = Object.keys(payloads);
const deliveryNames = [...payloadNames, manifestName, sumsName];
const metadataLimit = 1024 * 1024;
const positiveInteger = value => Number.isSafeInteger(value) && value > 0;
const runFields = ['run_id', 'run_attempt'];

function readRun(file, checking) {
  const run = parseStrictJson(read(file), file);
  fields(run, [...runFields, 'git_sha', 'tag', 'conclusion', 'artifacts'], file, 'CI run');
  expect(typeof run.run_id === 'string' && /^[1-9][0-9]*$/.test(run.run_id), file, 'run_id must be a positive decimal string');
  expect(positiveInteger(run.run_attempt), file, 'run_attempt must be a positive integer');
  expect(typeof run.git_sha === 'string' && /^[a-f0-9]{40}$/.test(run.git_sha), file, 'git_sha must be a full lowercase Git SHA');
  expect(run.tag === null || typeof run.tag === 'string', file, 'tag must be a string or null');
  expect([null, 'success', 'failure'].includes(run.conclusion), file, 'invalid run conclusion');
  expect(Array.isArray(run.artifacts), file, 'CI artifacts must be an array');

  const names = checking ? deliveryNames : payloadNames;
  const seen = new Set(), filenames = new Set(), records = new Map();
  for (const entry of run.artifacts) {
    const name = entry?.name;
    const delivery = names.includes(name);
    expect(name !== plannedSource, file, plannedMessage);
    expect(delivery || checkOutputs.has(name) || name === failureOutput, file, 'unknown CI artifact name');
    expect(!seen.has(name), file, `duplicate CI artifact ${name}`);
    seen.add(name);
    fields(entry, ['name', ...runFields, ...(delivery ? ['file', 'size', 'sha256'] : [])], file, `CI artifact ${name}`);
    expect(entry.run_id === run.run_id && entry.run_attempt === run.run_attempt, file, `foreign run or attempt for ${name}`);
    expect(name !== failureOutput || run.conclusion === 'failure', file, `${failureOutput} is only allowed on a failed run`);
    if (!delivery) continue;
    expect(deliveryFile(name, entry.file), file, `invalid file name for ${name}`);
    expect(!filenames.has(entry.file), file, `duplicate delivery file name ${entry.file}`);
    filenames.add(entry.file);
    expect(positiveInteger(entry.size), file, `invalid size for ${name}`);
    expect(typeof entry.sha256 === 'string' && sha256Pattern.test(entry.sha256), file, `invalid SHA-256 for ${name}`);
    records.set(name, entry);
  }
  expect(run.conclusion === 'success' || (!checking && run.conclusion === null), file,
    'delivery verification requires a successful run and generation requires a running or successful run');
  for (const name of names) expect(records.has(name), file, `missing CI artifact ${name}`);
  return { run, records };
}

function digest(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

async function fingerprint(file, expected, capture) {
  const handle = await open(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const before = await handle.stat();
    expect(before.isFile(), expected.name, 'expected one regular file');
    expect(before.size === expected.size, expected.name, 'file size does not match the CI inventory');
    expect(!capture || before.size <= metadataLimit, expected.name, 'release metadata exceeds the size limit');
    const hash = createHash('sha256');
    let size = 0;
    const chunks = [];
    for await (const chunk of handle.createReadStream({ autoClose: false, end: before.size - 1 })) {
      hash.update(chunk);
      size += chunk.length;
      if (capture) chunks.push(chunk);
    }
    const after = await handle.stat();
    expect(size === expected.size && after.size === before.size && after.mtimeMs === before.mtimeMs &&
      after.ctimeMs === before.ctimeMs, expected.name, 'file changed while reading');
    const sha256 = hash.digest('hex');
    expect(sha256 === expected.sha256, expected.name, 'file SHA-256 does not match the CI inventory');
    return { file: expected.file, size, sha256, bytes: capture ? Buffer.concat(chunks, size) : undefined };
  } finally {
    await handle.close();
  }
}

async function resolveDirectory(input, label, allowMissing = false) {
  expect(input.length > 0, label, 'expected a directory path');
  let directory = path.isAbsolute(input) ? path.parse(input).root : process.cwd();
  // Inspect each component before interpreting a later `..` or trailing slash.
  const components = input.split(path.sep).filter(Boolean);
  for (const [index, component] of components.entries()) {
    if (component === '.') continue;
    if (component === '..') {
      directory = path.dirname(directory);
      continue;
    }
    directory = path.join(directory, component);
    const info = await lstat(directory).catch(error => {
      if (error.code !== 'ENOENT' || !allowMissing || index !== components.length - 1) throw error;
    });
    if (!info) break;
    expect(!info.isSymbolicLink(), label, 'symlink components are not allowed');
    expect(info.isDirectory(), label, 'expected a directory path');
  }
  return directory;
}

async function readDelivery(directory, records, beforeHash) {
  const directories = new Map();
  for (const name of await readdir(directory)) {
    expect(records.has(name), '<artifacts>', 'unexpected entry in the artifact directory');
    const subdirectory = path.join(directory, name);
    const info = await lstat(subdirectory, { bigint: true });
    expect(info.isDirectory(), name, 'expected an artifact subdirectory');
    directories.set(name, { subdirectory, dev: info.dev, ino: info.ino });
  }
  const files = new Map();
  for (const [name, record] of records) {
    const previous = directories.get(name);
    expect(previous, name, 'missing artifact directory');
    const { subdirectory, dev, ino } = previous;
    const children = await readdir(subdirectory, { withFileTypes: true });
    expect(children.length === 1 && children[0].isFile(), name, 'expected exactly one regular file');
    expect(children[0].name === record.file, name, 'file name does not match the CI inventory');
    // Tests use this callback to replace the directory between enumeration and hashing.
    beforeHash?.(name);
    const file = await fingerprint(path.join(subdirectory, record.file), record, Object.hasOwn(metadataFiles, name));
    const current = await lstat(subdirectory, { bigint: true });
    expect(current.isDirectory() && current.dev === dev && current.ino === ino, name, 'artifact directory changed while reading');
    files.set(name, file);
  }
  return files;
}

function checksumBytes(files, manifest) {
  const rows = payloadNames.map(name => {
    const { file, sha256 } = files.get(name);
    return `${sha256}  ${name}/${file}`;
  });
  rows.push(`${digest(manifest)}  ${manifestName}/${metadataFiles[manifestName]}`);
  return Buffer.from(rows.join('\n') + '\n');
}

export async function generateRelease({ root, artifacts, runFile, output, beforeHash }) {
  const { run, records } = readRun(runFile, false);
  const header = manifestHeader(root, run, runFile);
  const source = await resolveDirectory(artifacts, '<artifacts>');
  const files = await readDelivery(source, records, beforeHash);
  const manifest = manifestBytes(releaseManifest(header, files));
  expect(manifest.length <= metadataLimit, manifestName, 'release metadata exceeds the size limit');
  const destination = await resolveDirectory(output, '<output>', true);
  const relative = path.relative(source, destination);
  expect(relative === '..' || relative.startsWith('..' + path.sep) || path.isAbsolute(relative), '<output>',
    'output directory must be outside the downloaded artifacts');
  await mkdir(destination);
  try {
    const manifestDirectory = path.join(destination, manifestName);
    const manifestPath = path.join(manifestDirectory, metadataFiles[manifestName]);
    await mkdir(manifestDirectory);
    await writeFile(manifestPath, manifest, { flag: 'wx' });
    const finishedManifest = await readFile(manifestPath);
    expect(finishedManifest.equals(manifest), manifestName, 'manifest changed before checksumming');
    const sumsDirectory = path.join(destination, sumsName);
    await mkdir(sumsDirectory);
    await writeFile(path.join(sumsDirectory, metadataFiles[sumsName]), checksumBytes(files, finishedManifest), { flag: 'wx' });
  } catch (error) {
    await rm(destination, { recursive: true, force: true });
    throw error;
  }
}

export async function checkRelease({ root, artifacts, runFile, beforeHash }) {
  const { run, records } = readRun(runFile, true);
  const header = manifestHeader(root, run, runFile);
  const source = await resolveDirectory(artifacts, '<artifacts>');
  const files = await readDelivery(source, records, beforeHash);
  const manifest = files.get(manifestName).bytes;
  checkManifest(manifest, releaseManifest(header, files));
  expect(files.get(sumsName).bytes.equals(checksumBytes(files, manifest)), metadataFiles[sumsName],
    'checksum list differs from the delivery files and finished manifest');
  return plannedMessage;
}
