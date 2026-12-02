import assert from 'node:assert/strict';
import { access, link, mkdir, mkdtemp, open, readFile, readdir, rm, stat, watch, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { PassThrough } from 'node:stream';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { assertPrivateProc, mappedId, restoreSucceeded, usePrivateProc } from '../oci-smoke-bundle.mjs';
import { sha256 } from '../oci-inventory.mjs';
import { assertReaped, completeCandidate, publishAfterSmoke, stageCandidate } from '../oci-smoke.mjs';
import { reservedUidRanges } from '../oci-smoke-scope.mjs';
import { commands } from '../shell.mjs';
import { cancellation, command, deadline } from '../smoke-process.mjs';
import { yaml } from '../yaml.mjs';

const root = new URL('../../../', import.meta.url);
const workflow = fileURLToPath(new URL('.gitea/workflows/ci.yml', root));
const passingEvidence = digest => ({ status: 'passed', stage: 'complete', digests: { archive: digest } });

const pg16Warning = [
  'pg_restore: error: could not execute query: ERROR:  unrecognized configuration parameter "transaction_timeout"',
  'Command was: SET transaction_timeout = 0;',
  'pg_restore: warning: errors ignored on restore: 1',
].join('\n');

test('allows exactly the known PostgreSQL 16 restore error', () => {
  assert.ok(restoreSucceeded({ code: 0 }, 18));
  assert.ok(restoreSucceeded({ code: 1, stderr: pg16Warning }, 16));
  for (const major of [17, 18]) assert.ok(!restoreSucceeded({ code: 1, stderr: pg16Warning }, major));
  for (const stderr of [
    pg16Warning.replace(': 1', ': 2'),
    pg16Warning + '\npg_restore: error: another error',
    pg16Warning.replace(' = 0;', ' = 2;'),
    'pg_restore: error: transaction_timeout',
  ]) assert.ok(!restoreSucceeded({ code: 1, stderr }, 16));
  assert.ok(!restoreSucceeded({ code: null, stderr: pg16Warning }, 16));
});

test('resolves independent mappings for namespace root and the runtime UID', () => {
  const table = '0 1000 1\n1 165536 65536\n';
  assert.equal(mappedId(table, 0), 1000);
  assert.equal(mappedId(table, 10001), 175536);
  assert.throws(() => mappedId('0 1000 1\n', 10001), /does not map ID 10001/);
});

test('mounts a fresh read-only PID-only procfs within the private PID namespace', () => {
  const spec = {
    mounts: [
      { type: 'proc', destination: '/proc' },
      { type: 'tmpfs', destination: '/proc/extra' },
      { type: 'tmpfs', destination: '/dev' },
    ],
    linux: {
      namespaces: [{ type: 'pid' }],
      maskedPaths: ['/proc/kcore', '/sys/firmware'],
      readonlyPaths: ['/proc/sys'],
    },
  };
  usePrivateProc(spec);
  assert.deepEqual(spec.mounts, [
    { type: 'proc', source: 'proc', destination: '/proc', options: ['subset=pid', 'ro', 'nosuid', 'nodev', 'noexec'] },
    { type: 'tmpfs', destination: '/dev' },
  ]);
  assert.deepEqual(spec.linux, { namespaces: [{ type: 'pid' }], maskedPaths: ['/sys/firmware'], readonlyPaths: [] });
});

test('procfs evidence binds PID 1 to the live init and rejects visibility of a job-only process', async t => {
  const fixture = await mkdtemp(join(tmpdir(), 'oci-proc-view-'));
  t.after(() => rm(fixture, { recursive: true, force: true }));
  const [init, job, proc] = ['init', 'job', 'proc'].map(name => join(fixture, name));
  await writeFile(init, 'tini');
  await writeFile(job, 'job supervisor command');
  await mkdir(join(proc, '1'), { recursive: true });
  const jobProcess = { pid: 27, command: await sha256(job) };
  const verify = () => assertPrivateProc(proc, init, jobProcess);
  const pidOne = join(proc, '1', 'exe');
  await link(job, pidOne);
  await assert.rejects(verify, /PID 1 is not the OCI init/);
  await rm(pidOne);
  await link(init, pidOne);
  await verify();
  await mkdir(join(proc, '27'));
  const command = join(proc, '27', 'cmdline');
  await writeFile(command, 'container process reusing the numeric PID');
  await verify();
  await writeFile(command, 'job supervisor command');
  await assert.rejects(verify, /exposes the job supervisor/);
});

test('reserves only the builder and its nonoverlapping subordinate UIDs', () => {
  const passwd = 'root:x:0:0\nbuilder:x:1000:1000\npostgres:x:101:101\n';
  const ranges = reservedUidRanges('builder', 1000, passwd, '1000:165536:65536\nother:231072:65536\n');
  assert.deepEqual(ranges, [[1000, 1001], [165536, 231072]]);
  assert.throws(() => reservedUidRanges('builder', 1000, passwd, 'builder:165536:65536\nother:200000:65536'),
    /shares a subordinate UID/);
  assert.throws(() => reservedUidRanges('builder', 1000, passwd, 'builder:100:65536'), /UID ranges overlap/);
  assert.throws(() => reservedUidRanges('builder', 1000, passwd, 'builder:100:2'), /intersects a local account/);
});

test('a missing kernel teardown receipt or failed cleanup leaves failed evidence and blocks publication', async () => {
  const evidence = { status: 'failed', stage: 'digest recheck' };
  let staged = 0;
  const publish = async completed => {
    assert.deepEqual(completed, { status: 'passed', stage: 'complete' });
    assert.deepEqual(evidence, { status: 'failed', stage: 'staging' });
    staged++;
  };
  for (const receipt of ['', 'reaped', 'reaped\nextra\n']) {
    await assert.rejects(completeCandidate(evidence, async () => assertReaped(receipt), publish), /did not verify/);
    assert.deepEqual(evidence, { status: 'failed', stage: 'cleanup' });
  }
  await assert.rejects(completeCandidate(evidence, async () => {
    assertReaped('reaped\n');
    throw new Error('filesystem cleanup failed');
  }, publish), /filesystem cleanup failed/);
  assert.deepEqual(evidence, { status: 'failed', stage: 'cleanup' });
  assert.equal(staged, 0);
  await assert.rejects(completeCandidate(evidence, async () => assertReaped('reaped\n'), async () => {
    throw new Error('evidence write failed');
  }), /evidence write failed/);
  assert.deepEqual(evidence, { status: 'failed', stage: 'staging' });
  await completeCandidate(evidence, async () => assertReaped('reaped\n'), publish);
  assert.deepEqual(evidence, { status: 'passed', stage: 'complete' });
  assert.equal(staged, 1);
});

test('intentional smoke or digest failure blocks publication of the actual staging path', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'oci-smoke-gate-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const archive = join(dir, 'source.tar');
  const output = join(dir, 'tested-rust-image');
  const bytes = 'fixture archive';
  await writeFile(archive, bytes);
  const digest = await sha256(archive);
  const evidence = passingEvidence(digest);
  const publish = () => stageCandidate(archive, output, evidence);
  const verify = async () => assert.equal(await sha256(archive), digest, 'changed archive');
  await assert.rejects(stageCandidate(archive, output, { ...evidence, status: 'failed' }), /requires passing smoke evidence/);
  await assert.rejects(access(output), /ENOENT/);
  await assert.rejects(publishAfterSmoke(async () => { throw new Error('intentional smoke failure'); }, verify, publish),
    /intentional smoke failure/);
  await assert.rejects(access(output), /ENOENT/);
  const smoke = async () => {};
  await writeFile(archive, 'modified fixture');
  await assert.rejects(publishAfterSmoke(smoke, verify, publish), /changed archive/);
  await assert.rejects(access(output), /ENOENT/);
  await assert.rejects(publish(), /staged archive digest mismatch/);
  await assert.rejects(access(output), /ENOENT/);
  assert.equal(await readFile(archive, 'utf8'), 'modified fixture');
  await writeFile(archive, bytes);
  await publishAfterSmoke(smoke, verify, publish);
  assert.deepEqual((await readdir(output)).sort(), ['SHA256SUMS', 'evidence.json', 'server-image.tar']);
  assert.equal(await readFile(join(output, 'server-image.tar'), 'utf8'), bytes);
  assert.equal(await readFile(join(output, 'SHA256SUMS'), 'utf8'), digest.slice(7) + '  server-image.tar\n');
  assert.deepEqual(JSON.parse(await readFile(join(output, 'evidence.json'), 'utf8')), evidence);
});

test('publication owns a fresh inode independent of source hard links and open writers', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'oci-smoke-inode-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const archive = join(dir, 'source.tar'), alias = join(dir, 'alias.tar'), output = join(dir, 'tested');
  const bytes = 'fixture archive';
  await writeFile(archive, bytes);
  await link(archive, alias);
  const writer = await open(alias, 'r+');
  try {
    const digest = await sha256(archive);
    await stageCandidate(archive, output, passingEvidence(digest));
    await writer.write('changed');
    const candidate = join(output, 'server-image.tar');
    assert.notEqual((await stat(candidate)).ino, (await stat(alias)).ino);
    assert.equal(await readFile(candidate, 'utf8'), bytes);
    assert.equal(await sha256(candidate), digest);
    assert.equal((await stat(output)).mode & 0o777, 0o700);
  } finally {
    await writer.close();
  }
});

test('cancellation during private staging removes the partial publication', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'oci-smoke-cancel-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const archive = join(dir, 'source.tar'), output = join(dir, 'tested');
  await writeFile(archive, Buffer.alloc(4 * 1024 * 1024));
  const digest = await sha256(archive);
  const controller = new AbortController();
  const abort = (async () => {
    for await (const event of watch(dir, { signal: AbortSignal.timeout(5_000) })) {
      if (event.filename?.startsWith('.rust-candidate-')) {
        controller.abort(new Error('fixture cancelled during staging'));
        return;
      }
    }
  })();
  await assert.rejects(stageCandidate(archive, output, passingEvidence(digest), controller.signal), /abort|cancel/i);
  await abort;
  assert.deepEqual(await readdir(dir), ['source.tar']);
});

test('cancellation interrupts the final hash before staging can publish', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'oci-smoke-hash-cancel-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const archive = join(dir, 'source.tar'), output = join(dir, 'tested');
  await writeFile(archive, 'fixture archive');
  const digest = await sha256(archive);
  const controller = new AbortController();
  const reason = new Error('fixture cancelled after final hash began');
  let startHash;
  const hashing = new Promise(resolve => { startHash = resolve; });
  const hash = async (candidate, signal) => {
    assert.notEqual(candidate, archive);
    assert.equal(await readFile(candidate, 'utf8'), 'fixture archive');
    startHash();
    return deadline(new Promise(() => {}), 250, 'final hash stayed active after cancellation', signal);
  };
  const staging = stageCandidate(archive, output, passingEvidence(digest), controller.signal, hash);
  const failed = assert.rejects(staging, error => error === reason);
  await deadline(hashing, 1_000, 'final hash did not start');
  controller.abort(reason);
  await failed;
  assert.deepEqual(await readdir(dir), ['source.tar']);
});

test('the workflow exports the default image once and uploads its files only after mandatory smoke', async () => {
  const dockerfile = await readFile(new URL('Dockerfile', root), 'utf8');
  assert.equal(dockerfile.trimEnd().split('\n').at(-1), 'FROM rust-runtime AS runtime');
  const source = await readFile(workflow, 'utf8');
  const job = source.split('\n  server-image:\n')[1].split('\n  client-linux:\n')[0];
  assert.equal([...job.matchAll(/^\s+image runtime rust-candidate\.tar$/gm)].length, 1);
  assert.match(job, /image legacy-runtime legacy-server-image\.tar/);
  assert.match(job, /python3 -I -B tools\/ci\/oci-smoke-supervisor\.py \\\n\s+runuser -u builder/);
  assert.match(job, /test "\$\(cat "\$build_receipt"\)" = reaped/);
  const steps = job.split('\n      - ');
  const smoke = steps.find(step => step.startsWith('name: Smoke the exported Rust image'));
  assert.match(smoke, /node tools\/ci\/oci-smoke\.mjs/);
  assert.match(smoke, /--archive "\$RUNNER_TEMP\/out\/rust-candidate\.tar"/);
  assert.match(smoke, /--output "\$RUNNER_TEMP\/tested-rust-image"/);
  assert.doesNotMatch(smoke, /continue-on-error|\n\s+if:/);
  const uploads = steps.filter(step => step.startsWith('uses: actions/upload-artifact@'));
  assert.equal(uploads.length, 3);
  const [diagnostics, upload, evidence] = uploads;
  assert.match(diagnostics, /if: failure\(\)/);
  assert.match(diagnostics, /path: \$\{\{ runner\.temp \}\}\/rust-smoke\/evidence\.json\n/);
  assert.match(upload, /name: server-image\n/);
  assert.match(upload, /\n\s+path: \$\{\{ runner\.temp \}\}\/tested-rust-image\/server-image\.tar\n/);
  assert.match(upload, /retention-days: 30\n?$/);
  assert.match(evidence, /name: server-image-evidence\n/);
  assert.match(evidence, /retention-days: 30\n?$/);
  for (const step of [upload, evidence]) assert.doesNotMatch(step, /\n\s+(?:continue-on-error|if):/);
  const paths = evidence.split('path: |\n')[1].split('if-no-files-found: error')[0].trim().split('\n').map(line => line.trim());
  assert.deepEqual(paths, ['SHA256SUMS', 'evidence.json']
    .map(name => '${{ runner.temp }}/tested-rust-image/' + name));
  assert.ok(steps.indexOf(smoke) < steps.indexOf(upload));
  assert.ok(steps.indexOf(upload) < steps.indexOf(evidence));
});

test('the workflow smoke command returns failure and creates only a diagnostic report for an invalid image', async t => {
  const steps = yaml(workflow).value.jobs.value['server-image'].value.steps.value.map(step => step.value);
  const run = steps.find(step => step.name?.value.startsWith('Smoke the exported Rust image')).run.value;
  const invocation = commands(run, workflow);
  assert.equal(invocation.length, 1, 'the smoke must be the only shell command in the step');
  const [exec, node, script, ...args] = invocation[0].map(token => token.value);
  assert.deepEqual([exec, node, script], ['exec', 'node', 'tools/ci/oci-smoke.mjs']);
  assert.match(run, /--revision "\$GITHUB_SHA"\s*$/);

  const dir = await mkdtemp(join(tmpdir(), 'oci-workflow-failure-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await mkdir(join(dir, 'out'));
  await writeFile(join(dir, 'out', 'rust-candidate.tar'), '');
  const revision = 'a'.repeat(40);
  const env = { RUNNER_TEMP: dir, IMPLUVIUM_VERSION: 'test', GITHUB_SHA: revision };
  const argv = [script, ...args.map(arg => arg.replace(/\$([A-Z_]+)/g, (_, key) => env[key]))];
  const logPath = join(dir, 'smoke.log');
  const log = await open(logPath, 'w');
  try {
    const result = await command(process.execPath, argv, {
      cwd: fileURLToPath(root), ms: 5_000, stdio: ['ignore', 'ignore', log.fd],
    });
    const stderr = await readFile(logPath, 'utf8');
    assert.equal(result.code, 1, stderr);
    assert.match(stderr, /OCI archive is empty/);
    assert.match(stderr, /Rust image smoke failed during archive inventory/);
  } finally {
    await log.close();
  }
  assert.deepEqual(JSON.parse(await readFile(join(dir, 'rust-smoke', 'evidence.json'), 'utf8')), {
    status: 'failed', mechanism: 'rootless-runc', version: 'test', revision, stage: 'archive inventory', postgres: [],
  });
  await assert.rejects(access(join(dir, 'tested-rust-image')), /ENOENT/);
});

test('cancels a pending smoke operation and enforces operation deadlines', async () => {
  const pending = new Promise(() => {});
  const controller = new AbortController();
  const wait = deadline(pending, 1_000, 'probe', controller.signal);
  controller.abort(new Error('fixture cancelled'));
  await assert.rejects(wait, /fixture cancelled/);
  await assert.rejects(deadline(pending, 5, 'probe'), /probe timed out/);
});

test('EOF on the supervisor control pipe interrupts active work', async () => {
  const input = new PassThrough();
  const signal = cancellation(input);
  input.resume();
  const work = deadline(new Promise(() => {}), 1_000, 'active smoke', signal);
  input.end();
  await assert.rejects(work, /supervisor closed the control pipe/);
});
