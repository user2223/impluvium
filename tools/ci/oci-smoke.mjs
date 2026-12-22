import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { lookup } from 'node:dns/promises';
import { createWriteStream } from 'node:fs';
import { chmod, chown, lstat, mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { pipeline } from 'node:stream/promises';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { archiveSha256, assertRustImage, extractArchive, inspectLayout, selectForBundle, sha256, withArchive } from './oci-inventory.mjs';
import { postgresMajors, postgresPort, smokeWorker } from './oci-smoke-bundle.mjs';
import { builderScope } from './oci-smoke-scope.mjs';
import { cancellation, command, deadline, launch, run, stop, succeeded } from './smoke-process.mjs';

export async function publishAfterSmoke(smoke, recheck, publish) {
  await smoke();
  await recheck();
  await publish();
}

export async function completeCandidate(evidence, cleanup, stage, signal) {
  evidence.stage = 'cleanup';
  await cleanup();
  signal?.throwIfAborted();
  evidence.stage = 'staging';
  const completed = { ...evidence, status: 'passed', stage: 'complete' };
  await stage(completed);
  Object.assign(evidence, completed);
}

export async function stageCandidate(archive, output, evidence, signal, hash = sha256) {
  signal?.throwIfAborted();
  assert.equal(evidence.status, 'passed', 'publication requires passing smoke evidence');
  const digest = evidence.digests.archive;
  const parent = await lstat(dirname(output));
  assert.ok(parent.isDirectory() && parent.uid === process.getuid() && (!(parent.mode & 0o022) || (parent.mode & 0o1000)),
    'candidate publication requires a protected parent directory');
  const destination = await lstat(output).catch(error => {
    if (error.code !== 'ENOENT') throw error;
  });
  assert.ok(!destination, 'candidate publication directory already exists');
  const staging = await mkdtemp(join(dirname(output), '.rust-candidate-'));
  const archiveName = 'server-image.tar';
  const candidate = join(staging, archiveName);
  let published = false;
  try {
    // Hold a read-only handle to the source and give the upload a new inode.
    await withArchive(archive, signal, source => pipeline(source,
      createWriteStream(candidate, { flags: 'wx', mode: 0o600 }), { signal }));
    assert.equal(await hash(candidate, signal), digest, 'staged archive digest mismatch');
    await writeFile(join(staging, 'SHA256SUMS'), `${digest.slice(7)}  ${archiveName}\n`, { flag: 'wx', mode: 0o600, signal });
    await writeFile(join(staging, 'evidence.json'), JSON.stringify(evidence, null, 2) + '\n', { flag: 'wx', mode: 0o600, signal });
    signal?.throwIfAborted();
    await rename(staging, output);
    published = true;
    signal?.throwIfAborted();
  } catch (error) {
    await rm(published ? output : staging, { recursive: true, force: true });
    throw error;
  }
}

async function postgres(major, dir, signal, use) {
  const bin = '/usr/lib/postgresql/' + major + '/bin/';
  const args = path => ['-u', 'postgres', '--', bin + path];
  const env = { ...process.env, LC_ALL: 'C', PGCONNECT_TIMEOUT: '2' };
  const database = join(dir, 'postgres-' + major);
  const [uid, gid] = await Promise.all([
    run('id', ['-u', 'postgres'], { signal }), run('id', ['-g', 'postgres'], { signal }),
  ]);
  await mkdir(database, { mode: 0o700 });
  await chown(database, Number(uid), Number(gid));
  const address = (await lookup('localhost', { family: 4 })).address;
  await run('runuser', [...args('initdb'), '-D', database, '--auth=trust', '--encoding=UTF8',
    '--locale-provider=libc', '--locale=en_US.utf8'], { env, ms: 45_000, signal });
  // The container and fixture client use a disposable role over loopback.
  // Only the job-side administrator can reach the private Unix socket.
  await writeFile(join(database, 'pg_hba.conf'), 'local all postgres trust\nhost all image_smoke samehost trust\n');
  // The cluster is discarded after the test. Without fsync its shutdown does
  // not depend on how fast the disk of the runner syncs every database file.
  const task = launch('setpriv', ['--reuid', uid, '--regid', gid, '--init-groups', bin + 'postgres', '-D', database,
    '-c', 'fsync=off',
    '-c', 'listen_addresses=' + address, '-p', String(postgresPort), '-c', 'unix_socket_directories=' + database], { env });
  try {
    const connect = ['-XAt', '-v', 'ON_ERROR_STOP=1', '-p', String(postgresPort), '-d', 'postgres'];
    const admin = [...connect, '-h', database, '-U', 'postgres'];
    const end = Date.now() + 30_000;
    for (;;) {
      signal.throwIfAborted();
      assert.ok(!task.done, 'PostgreSQL exited before readiness');
      const probe = await command(bin + 'psql', [...admin, '-c', 'SHOW data_directory'], { env, signal, ms: 3_000 });
      if (probe.code === 0) {
        assert.equal(probe.stdout.trim(), database, 'PostgreSQL readiness came from a different cluster');
        break;
      }
      assert.ok(Date.now() < end, 'PostgreSQL never accepted a TCP connection');
      await sleep(250, undefined, { signal });
    }
    await run(bin + 'psql', [...admin, '-c', 'CREATE ROLE image_smoke LOGIN CREATEDB',
      '-c', 'CREATE DATABASE smoke OWNER image_smoke TEMPLATE template0'], { env, signal, ms: 10_000 });
    assert.equal(await run(bin + 'psql', [...connect, '-h', address, '-U', 'image_smoke', '-c', 'SELECT 1'],
      { env, signal, ms: 5_000 }), '1');
    return await use();
  } catch (error) {
    if (task.done) console.error((await task.result).stderr);
    throw error;
  } finally {
    try {
      if (!task.done) {
        await run('runuser', [...args('pg_ctl'), '-D', database, '-w', '-t', '15', '-m', 'fast', 'stop'],
          { env, ms: 20_000 });
        succeeded(await deadline(task.result, 5_000, 'PostgreSQL shutdown'), 'PostgreSQL shutdown');
      }
    } finally {
      if (!task.done) await stop(task);
      await rm(database, { recursive: true, force: true });
    }
  }
}

const keeper = fileURLToPath(new URL('./oci-smoke-supervisor.py', import.meta.url));
const python = 'python3';

export function assertReaped(receipt) {
  assert.equal(receipt, 'reaped\n', 'OCI smoke supervisor did not verify that all descendants were reaped');
}

function launchSupervisor(args, stdio = ['pipe', 'pipe', 'pipe']) {
  const task = launch(python, ['-I', '-B', keeper, ...args], { stdio: [...stdio, 'pipe'] });
  let receipt = '';
  task.child.stdio[3]?.setEncoding('utf8');
  task.child.stdio[3]?.on('data', bytes => { receipt = (receipt + bytes).slice(0, 32); });
  return { task, receipt: () => receipt };
}

async function verifySupervisor(signal) {
  // The direct child exits after forking a process in another session. A
  // process-group-only cleanup would leave it alive. The timer bounds the
  // fixture even if the supervisor under test fails.
  const fixture = [
    'import ctypes, os, sys, threading, time',
    'mode = sys.argv[1]',
    'def detached():',
    '    time.sleep(5)',
    '    print("detached control exited naturally", file=sys.stderr, flush=True)',
    'pid = os.fork()',
    'if pid == 0:',
    '    os.setsid()',
    '    if mode == "dead-child":',
    '        os._exit(0)',
    '    if mode == "zombie-leader":',
    '        threading.Thread(target=detached).start()',
    '        ctypes.CDLL(None).pthread_exit(None)',
    '    else:',
    '        detached()',
    '    os._exit(0)',
    'if mode != "detached":',
    '    end = time.monotonic() + 3',
    '    while time.monotonic() < end:',
    '        with open(f"/proc/{pid}/status", encoding="ascii") as status:',
    '            if any(line.startswith("State:") and line.split()[1] == "Z" for line in status):',
    '                print("zombie leader confirmed", file=sys.stderr, flush=True)',
    '                break',
    '        time.sleep(0.025)',
    '    else:',
    '        sys.exit("could not confirm a zombie thread-group leader")',
    'os._exit(0)',
  ].join('\n');
  for (const mode of ['detached', 'zombie-leader', 'dead-child']) {
    const { task, receipt } = launchSupervisor([python, '-I', '-c', fixture, mode], ['ignore', 'ignore', 'pipe']);
    try {
      const result = await deadline(task.result, 15_000, 'OCI smoke supervisor control', signal);
      if (mode === 'dead-child') {
        assert.equal(result.code, 0, 'an already-dead child must be reaped without a failed smoke');
        assert.doesNotMatch(result.stderr, /left detached descendants/);
      } else {
        assert.equal(result.code, 1, 'live detached descendant must fail the OCI smoke supervisor control');
        assert.match(result.stderr, /left detached descendants/);
      }
      if (mode !== 'detached') assert.match(result.stderr, /zombie leader confirmed/);
      assert.doesNotMatch(result.stderr, /detached control exited naturally/);
      assertReaped(receipt());
    } finally {
      if (!task.done) await stop(task, 25_000);
    }
  }
}

async function executeSmoke(dir, layout, migrations, replacedBaselineChecksum, binary, evidence, signal, scope, boundary) {
  const workspace = join(dir, 'worker');
  const { uid, gid } = scope;
  await mkdir(workspace, { mode: 0o700 });
  await chown(workspace, Number(uid), Number(gid));
  const jobProcess = { pid: process.pid, command: await sha256('/proc/self/cmdline', signal) };
  signal.throwIfAborted();
  // The job-side subreaper owns the worker and its descendants. Only the
  // subreaper can write the teardown receipt on the fourth descriptor.
  const { task, receipt } = launchSupervisor(['/usr/bin/setpriv', '--reuid', String(uid), '--regid', String(gid), '--init-groups',
    'rootlesskit', '--net=host', '--copy-up=/etc', '--copy-up=/run',
    '--state-dir=' + join(workspace, 'rootlesskit'),
    process.execPath, fileURLToPath(import.meta.url),
    '--worker', JSON.stringify({ layout, workspace, migrations, replacedBaselineChecksum, binary, uidRanges: scope.ranges, jobProcess }),
  ]);
  boundary.reaped = false;
  task.child.stdin.on('error', () => {}); // The result channel reports an early worker exit.
  const reader = createInterface({ input: task.child.stdout, terminal: false });
  const lines = reader[Symbol.asyncIterator]();
  async function receive(ms, label) {
    const current = await deadline(lines.next(), ms, label, signal);
    if (current.done) {
      succeeded(await deadline(task.result, 5_000, 'RootlessKit exit'), 'RootlessKit worker');
      throw new Error(`${label}: incomplete RootlessKit worker output`);
    }
    return JSON.parse(current.value);
  }
  try {
    const started = await receive(15_000, 'RootlessKit startup');
    assert.deepEqual(started, { started: true }, 'invalid RootlessKit startup message');
    assert.equal((await receive(200_000, 'OCI bundle setup')).ready, true);
    for (const major of postgresMajors) {
      evidence.stage = `PostgreSQL ${major}`;
      await postgres(major, dir, signal, async () => {
        task.child.stdin.write(JSON.stringify({ major }) + '\n');
        const result = await receive(480_000, evidence.stage);
        assert.equal(result.major, major);
        assert.deepEqual([result.proof.mappings.uid_map.root, result.proof.mappings.gid_map.root], [uid, gid],
          'runtime namespace root does not map to the job builder');
        evidence.postgres.push(result);
      });
    }
    task.child.stdin.end();
    succeeded(await deadline(task.result, 30_000, 'RootlessKit cleanup'), 'RootlessKit worker');
  } finally {
    // EOF cancels active work. Escalate through the owned subreaper, which
    // waits for the worker and any processes adopted after its exit.
    task.child.stdin.end();
    reader.close();
    try {
      if (!task.done) {
        try {
          const result = await deadline(task.result, 25_000, 'RootlessKit cancellation');
          if (result.stderr) console.error(result.stderr);
        } catch {
          await stop(task, 25_000);
        }
      }
    } finally {
      evidence.descendantsReaped = false;
      assertReaped(receipt());
      boundary.reaped = true;
      evidence.descendantsReaped = true;
    }
  }
}

async function smoke({ archive, output, report, canary, version, revision, root = '.' }) {
  assert.ok(/^[a-f0-9]{40}$/.test(revision), 'expected the full source revision');
  const signal = cancellation();
  const evidence = { status: 'failed', mechanism: 'rootless-runc', version, revision, stage: 'archive inventory', postgres: [] };
  await mkdir(dirname(report), { recursive: true });
  // The output directory is the publication boundary. Create it only after
  // verification so a failed smoke cannot stage a candidate.
  const scratch = await mkdtemp('/tmp/impluvium-oci-');
  const boundary = { reaped: true };
  let workspacePresent = true;
  const cleanup = async () => {
    assert.ok(boundary.reaped, 'OCI processes may still be using the workspace');
    await rm(scratch, { recursive: true, force: true });
    workspacePresent = false;
  };
  try {
    await chmod(scratch, 0o711);
    const layout = join(scratch, 'layout');
    const selected = join(scratch, 'selected');
    const archiveDigest = await extractArchive(archive, layout, signal);
    evidence.digests = { archive: archiveDigest };
    const token = (await readFile(canary, 'utf8')).trim();
    const image = await inspectLayout(layout, { canary: token, signal });
    evidence.digests = { archive: archiveDigest, ...image.digests };
    assertRustImage(image, version, revision);
    await selectForBundle(layout, selected, image.descriptor);
    const versions = (await readdir(join(root, 'server', 'migrations')))
      .filter(name => /^[0-9]+_.+\.sql$/.test(name) && !name.endsWith('.down.sql'))
      .map(name => Number(name.split('_', 1)[0])).sort((a, b) => a - b);
    assert.ok(versions.length > 0 && versions.every(Number.isSafeInteger) && new Set(versions).size === versions.length);
    const replacedBaseline = await readFile(join(root, 'server/crates/server-db/tests/fixtures/replaced/0001_baseline.sql'));
    const replacedBaselineChecksum = createHash('sha384').update(replacedBaseline).digest('hex');
    evidence.umoci = await run('umoci', ['--version'], { signal });
    evidence.runc = (await run('buildkit-runc', ['--version'], { signal })).split('\n')[0];
    await publishAfterSmoke(async () => {
      evidence.stage = 'rootless supervisor control';
      await verifySupervisor(signal);
      evidence.stage = 'rootless bundle setup';
      const scope = await builderScope(signal);
      await executeSmoke(scratch, selected, versions, replacedBaselineChecksum, image.digests.binary, evidence, signal, scope, boundary);
    }, async () => {
      evidence.stage = 'digest recheck';
      signal.throwIfAborted();
      assert.equal(await archiveSha256(archive, signal), archiveDigest, 'OCI archive changed during smoke');
      const checked = await inspectLayout(layout, { canary: token, signal });
      assert.deepEqual(checked.digests, image.digests, 'OCI descriptor chain changed during smoke');
    }, () => completeCandidate(evidence, cleanup, completed => stageCandidate(archive, output, completed, signal), signal));
  } catch (error) {
    // Keep the failing stage in the uploaded evidence. Raw process output
    // stays in the job log; backup contents and workspace paths are excluded.
    console.error(error.stack);
    throw new Error(`Rust image smoke failed during ${evidence.stage}`);
  } finally {
    try {
      if (workspacePresent && boundary.reaped) await cleanup();
      if (evidence.status === 'passed' && signal.aborted) {
        evidence.status = 'failed';
        evidence.stage = 'publication cancelled';
        await rm(output, { recursive: true, force: true });
        signal.throwIfAborted();
      }
    } finally {
      if (evidence.status === 'failed') await writeFile(report, JSON.stringify(evidence, null, 2) + '\n');
    }
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  try {
    const { values } = parseArgs({ options: Object.fromEntries(
      ['worker', 'archive', 'output', 'report', 'canary', 'version', 'revision', 'root'].map(name => [name, { type: 'string' }]),
    ) });
    if (values.worker) {
      process.stdout.write(JSON.stringify({ started: true }) + '\n');
      await smokeWorker(JSON.parse(values.worker));
    } else {
      for (const name of ['archive', 'output', 'report', 'canary', 'version', 'revision']) {
        assert.ok(values[name], `--${name} is required`);
      }
      await smoke(values);
    }
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
