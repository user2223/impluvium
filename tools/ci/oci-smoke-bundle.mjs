import assert from 'node:assert/strict';
import { copyFile, chmod, chown, mkdir, readFile, readdir, stat, unlink, writeFile } from 'node:fs/promises';
import { lookup } from 'node:dns/promises';
import { createInterface } from 'node:readline';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { binaryPath, entrypoint, imagePort, imageUser, sha256 } from './oci-inventory.mjs';
import { cancellation, command, deadline, launch, run, stop, succeeded } from './smoke-process.mjs';

export const postgresPort = 55432;
const alternateHttpPort = 18080;
export const postgresMajors = [16, 17, 18];
const sourceDB = 'smoke';
const restoreDB = 'smoke_restore';
const identityFiles = ['.impluvium-instance', 'instance.key'];
const sentinel = 'impluvium backup smoke';
// Turns a current database back into one of the schema before the newest migration.
const newestMigration = {
  version: 6,
  undo: `ALTER TABLE invitations DROP COLUMN user_id, ADD COLUMN consumed_at timestamptz;
    CREATE TABLE auth_throttles (key_hash bytea);
    DELETE FROM _sqlx_migrations WHERE version = 6;`,
};
const tools = '/usr/lib/postgresql/18/bin';
const libraryName = 'libpq.so.5';

export function restoreSucceeded({ code, stderr = '' }, major) {
  if (code === 0) return true;
  if (major !== 16 || code !== 1) return false;
  const lines = stderr.trim().split('\n').map(line => line.trimEnd()).filter(Boolean);
  return lines.length === 3
    && /^pg_restore: error: could not execute query: ERROR:\s+unrecognized configuration parameter "transaction_timeout"$/.test(lines[0])
    && lines[1] === 'Command was: SET transaction_timeout = 0;'
    && lines[2] === 'pg_restore: warning: errors ignored on restore: 1';
}

export function mappedId(table, id) {
  for (const row of table.trim().split('\n')) {
    const fields = row.trim().split(/\s+/);
    const [inside, outside, length] = fields.map(Number);
    assert.ok(fields.length === 3 && [inside, outside, length].every(Number.isSafeInteger), 'invalid namespace map');
    if (id >= inside && id < inside + length) return outside + id - inside;
  }
  throw new Error(`namespace does not map ID ${id}`);
}

const statusField = (status, key) => status.match(new RegExp(`^${key}:\\s*(.+)$`, 'm'))?.[1].trim();
const configAt = bundle => join(bundle, 'config.json');
const readConfig = async bundle => JSON.parse(await readFile(configAt(bundle), 'utf8'));
const readMounts = async path => (await readFile(path, 'utf8')).trim().split('\n').map(line => line.split(' '));

export async function assertPrivateProc(procRoot, expectedInit, jobProcess) {
  const [actual, expected] = await Promise.all([stat(join(procRoot, '1', 'exe')), stat(expectedInit)]);
  assert.deepEqual([actual.dev, actual.ino], [expected.dev, expected.ino], 'bundle procfs PID 1 is not the OCI init');
  // A numeric PID can belong to different processes in the two namespaces.
  // Compare the exact job-only process rather than forbidding its PID number.
  const seen = await sha256(join(procRoot, String(jobProcess.pid), 'cmdline')).catch(error => {
    if (!['ENOENT', 'ESRCH'].includes(error.code)) throw error;
  });
  assert.notEqual(seen, jobProcess.command, 'bundle procfs exposes the job supervisor');
}

async function bindIdentity(pid, digest, expectedMounts, jobProcess) {
  assert.ok(Number.isSafeInteger(pid) && pid > 1, 'missing OCI init PID');
  const initStatus = await readFile(`/proc/${pid}/status`, 'utf8');
  const namespacePids = statusField(initStatus, 'NSpid')?.split(/\s+/).map(Number);
  assert.ok(namespacePids?.length > 1 && namespacePids.at(-1) === 1, 'OCI init must be PID 1 in its own namespace');
  const children = (await readFile(`/proc/${pid}/task/${pid}/children`, 'utf8')).trim().split(/\s+/).map(Number);
  assert.ok(children.length === 1 && children[0] > 1, 'expected one direct child of the OCI init');
  const server = `/proc/${children[0]}`;
  const status = await readFile(join(server, 'status'), 'utf8');
  assert.equal(Number(statusField(status, 'PPid')), pid, 'server parent differs from OCI init');
  for (const field of ['Uid', 'Gid']) {
    assert.deepEqual(statusField(status, field)?.split(/\s+/).map(Number), Array(4).fill(imageUser), `live server ${field}`);
  }
  const mappings = {};
  for (const field of ['uid_map', 'gid_map']) {
    const self = await readFile(`/proc/self/${field}`, 'utf8');
    const actor = await readFile(join(server, field), 'utf8');
    assert.equal(actor, self, `server ${field} differs from RootlessKit`);
    assert.notEqual(mappedId(actor, 0), mappedId(actor, imageUser), `server ${field} collapses IDs`);
    mappings[field] = { root: mappedId(actor, 0), server: mappedId(actor, imageUser) };
  }
  assert.equal(await sha256(join(server, 'exe')), digest, 'running server executable differs from exported binary');
  const mounts = await readMounts(join(server, 'mountinfo'));
  for (const [path, mode, source] of expectedMounts) {
    const matches = mounts.filter(fields => fields[4] === path);
    assert.ok(matches.length === 1 && matches[0][5].split(',').includes(mode), `expected one ${mode} mount at ${path}`);
    const actual = await stat(join(server, 'root', path));
    const requested = await stat(source);
    assert.deepEqual([actual.dev, actual.ino], [requested.dev, requested.ino], `mount source differs at ${path}`);
  }
  const proc = mounts.filter(fields => fields[4] === '/proc');
  assert.ok(proc.length === 1 && proc[0][5].split(',').includes('ro')
    && proc[0][proc[0].indexOf('-') + 1] === 'proc' && proc[0].at(-1).split(',').includes('subset=pid'),
  'bundle needs a read-only PID-only procfs');
  await assertPrivateProc(join(server, 'root/proc'), `/proc/${pid}/exe`, jobProcess);
  return { uid: imageUser, gid: imageUser, mappings, privatePidNamespace: true, proc: 'ro', data: 'rw', library: 'ro', binary: digest };
}

async function dataDirectory(path, mode = 0o700) {
  await mkdir(path, { mode });
  await chown(path, imageUser, imageUser);
  await chmod(path, mode);
  return path;
}

export function usePrivateProc(spec) {
  const withinProc = path => path === '/proc' || path.startsWith('/proc/');
  // PID-only procfs mounts are allowed over masked procfs on supported Linux
  // kernels. runc needs /proc/self/fd, while the candidate needs no job PIDs.
  spec.mounts = [
    { destination: '/proc', source: 'proc', type: 'proc', options: ['subset=pid', 'ro', 'nosuid', 'nodev', 'noexec'] },
    ...spec.mounts.filter(({ destination }) => !withinProc(destination)),
  ];
  for (const key of ['maskedPaths', 'readonlyPaths']) {
    if (spec.linux[key]) spec.linux[key] = spec.linux[key].filter(path => !withinProc(path));
  }
}

export async function smokeWorker({ layout, workspace, migrations, replacedBaselineChecksum, binary, uidRanges, jobProcess }) {
  const signal = cancellation(process.stdin);
  const input = createInterface({ input: process.stdin, terminal: false });
  const loopback = (await lookup('localhost', { family: 4 })).address;
  const dbUrl = database => `postgres://image_smoke@${loopback}:${postgresPort}/${database}`;
  const root = join(workspace, 'runc');
  const bundle = join(workspace, 'bundle');
  const broken = join(workspace, 'missing-library');
  const library = join(workspace, 'library');
  const processEnv = { ...process.env, LC_ALL: 'C' };
  const runRunc = (args, options) => run('buildkit-runc', ['--root', root, '--rootless=true', ...args], options);
  const runcArgs = (args) => ['--root', root, '--rootless=true', ...args];
  const client = (database, sql) => run(tools + '/psql', [
    '-XAt', '-v', 'ON_ERROR_STOP=1', '-d', dbUrl(database), '-c', sql,
  ], { signal, env: { ...processEnv, PGCONNECT_TIMEOUT: '3' } });
  let sequence = 0;
  const active = new Map();

  async function unpack(destination) {
    // RootlessKit supplies the full subordinate UID and GID ranges. umoci sees
    // namespace root and can preserve ownership without rootless flattening.
    await run('umoci', ['unpack', '--image', layout + ':smoke', destination], { ms: 90_000, signal });
    const spec = await readConfig(destination);
    assert.deepEqual(spec.process.args, [...entrypoint, 'start']);
    assert.deepEqual([spec.process.user.uid, spec.process.user.gid], [imageUser, imageUser]);
    assert.equal(await sha256(join(destination, 'rootfs', binaryPath)), binary, 'unpacked binary digest mismatch');
    return spec;
  }

  async function configure(destination, base, data, database, args, dataMode, port) {
    const spec = structuredClone(base);
    assert.equal(spec.root.path, 'rootfs');
    spec.root.readonly = true;
    Object.assign(spec.process, { terminal: false, noNewPrivileges: true, args });
    spec.process.capabilities = Object.fromEntries(
      ['bounding', 'effective', 'inheritable', 'permitted', 'ambient'].map(name => [name, []]),
    );
    const env = new Map(spec.process.env.map(line => line.split(/=(.*)/s, 2)));
    env.set('DATABASE_URL', dbUrl(database));
    env.set('IMPLUVIUM_EXTERNAL_URL', `http://localhost:${port}`);
    if (port !== imagePort) env.set('IMPLUVIUM_LISTEN', `${loopback}:${port}`);
    env.set('IMPLUVIUM_DB_TIMEOUT_SECS', '3');
    env.set('LC_ALL', 'C');
    spec.process.env = [...env].map(([key, value]) => `${key}=${value}`);
    spec.linux.namespaces = spec.linux.namespaces.filter(({ type }) => !['network', 'user', 'cgroup'].includes(type));
    assert.ok(spec.linux.namespaces.some(({ type }) => type === 'pid'), 'bundle needs a private PID namespace');
    delete spec.linux.resources;
    delete spec.linux.cgroupsPath;
    delete spec.linux.uidMappings;
    delete spec.linux.gidMappings;
    // Bring no host libraries into the image. The smoke needs neither sysfs
    // nor a cgroup mount, which may be unavailable in a user namespace.
    spec.mounts = spec.mounts.filter(mount => !['sysfs', 'cgroup', 'cgroup2'].includes(mount.type));
    usePrivateProc(spec);
    for (const [name, source, mode] of [['/data', data, dataMode], ['/library', library, 'ro']]) {
      spec.mounts.push({ destination: name, source, type: 'bind', options: ['bind', mode, 'nosuid', 'nodev', 'noexec'] });
    }
    await writeFile(configAt(destination), JSON.stringify(spec), { mode: 0o600 });
  }

  async function finish(id, task) {
    try {
      if (!task.done) {
        await command('buildkit-runc', runcArgs(['kill', id, 'KILL']), { ms: 5_000 });
        await stop(task);
      }
    } finally {
      // runc run usually removes its state itself. A partial create can leave state.
      const current = await command('buildkit-runc', runcArgs(['state', id]), { ms: 5_000 });
      if (current.code === 0) await runRunc(['delete', '--force', id], { ms: 5_000 });
      else assert.match(current.stderr, /does not exist/i, 'could not inspect runc state during cleanup');
      const after = await command('buildkit-runc', runcArgs(['state', id]), { ms: 5_000 });
      assert.equal(after.code, 1, 'runc state did not report an absent container');
      assert.match(after.stderr, /does not exist/i, 'OCI container state remains after cleanup');
      active.delete(id);
    }
  }

  async function container({ destination = bundle, base, data, database, args = [...entrypoint, 'start'], dataMode = 'rw', port = imagePort }, use) {
    signal.throwIfAborted();
    await configure(destination, base, data, database, args, dataMode, port);
    const id = 'smoke-' + ++sequence;
    const task = launch('buildkit-runc', runcArgs(['run', '--no-new-keyring', '--bundle', destination, id]));
    active.set(id, task);
    try {
      return await use(id, task);
    } catch (error) {
      if (task.done) {
        const result = await task.result;
        console.error(result.stderr || result.error?.message || '');
      }
      throw error;
    } finally {
      await finish(id, task);
    }
  }

  async function ready(port) {
    const result = await fetch(`http://${loopback}:${port}/api/health/ready`, {
      redirect: 'manual', signal: AbortSignal.timeout(1_000),
    });
    await result.body?.cancel();
    return result.status === 200;
  }

  async function serving(base, data, database, check, port = imagePort) {
    return container({ base, data, database, port }, async (id, task) => {
      const end = Date.now() + 90_000;
      for (;;) {
        signal.throwIfAborted();
        if (task.done) {
          throw new Error('configured image command exited before readiness');
        }
        if (await ready(port).catch(() => false)) break;
        assert.ok(Date.now() < end, 'readiness endpoint did not return HTTP 200');
        await sleep(250, undefined, { signal });
      }
      const state = JSON.parse(await runRunc(['state', id], { signal }));
      assert.equal(state.status, 'running');
      const proof = await bindIdentity(state.pid, binary, [['/data', 'rw', data], ['/library', 'ro', library]], jobProcess);
      const procProbe = [
        'read -r name < /proc/1/comm',
        '[ "$name" = tini ]',
        'if [ -e "/proc/$1/cmdline" ]; then',
        '  sum=$(sha256sum "/proc/$1/cmdline")',
        '  [ "${sum%% *}" != "$2" ]',
        'fi',
      ].join('\n');
      await runRunc(['exec', '--user', `${imageUser}:${imageUser}`, id, '/bin/sh', '-eu', '-c',
        procProbe, 'proc-check', String(jobProcess.pid), jobProcess.command.slice(7)], { ms: 10_000, signal });
      // Execute the configured image probe in the running container.
      const command = (...args) => runRunc(['exec', '--user', `${imageUser}:${imageUser}`, id, binaryPath, ...args], { ms: 20_000, signal });
      await command('healthcheck');
      await check(task, command);
      await runRunc(['kill', id, 'TERM'], { signal });
      succeeded(await deadline(task.result, 15_000, 'server shutdown', signal), 'server shutdown');
      assert.equal(await sha256(join(bundle, 'rootfs', binaryPath)), binary, 'bundle binary changed');
      return proof;
    });
  }

  /** Creates the first administrator with the code from the log, signs in and out, and replaces the password twice. */
  async function accounts(task, port, command) {
    const code = task.stderr.match(/setup#code=([0-9a-f]{64})/)?.[1];
    assert.ok(code, 'the log lacks the address of the setup page');
    const send = async (method, path, { body, cookie } = {}) => {
      const response = await fetch(`http://${loopback}:${port}/api/v1${path}`, {
        method,
        redirect: 'manual',
        signal: AbortSignal.timeout(10_000),
        headers: {
          Origin: `http://localhost:${port}`,
          ...(body && { 'Content-Type': 'application/json' }),
          ...(cookie && { Cookie: cookie }),
        },
        ...(body && { body: JSON.stringify(body) }),
      });
      return { status: response.status, body: await response.text(), cookie: response.headers.getSetCookie()[0]?.split(';')[0] };
    };
    const isAdmin = async cookie => {
      const { status, body } = await send('GET', '/user', { cookie });
      assert.equal(status, 200, `current user: ${body}`);
      return JSON.parse(body)?.admin;
    };
    const account = { username: 'smoke-admin', password: 'image smoke password' };
    const setup = { body: { code, ...account, email: 'admin@example.test', displayName: 'Smoke' } };
    const created = await send('POST', '/setup', setup);
    assert.equal(created.status, 204, `setup: ${created.body}`);
    assert.equal((await send('POST', '/setup', setup)).status, 409, 'a second setup');
    assert.equal(await isAdmin(created.cookie), true, 'session of the setup');
    assert.equal((await send('POST', '/auth/signout', { cookie: created.cookie })).status, 204, 'sign-out');
    assert.equal(await isAdmin(created.cookie), undefined, 'the session after the sign-out');
    const wrong = await send('POST', '/auth/signin/simple', { body: { ...account, password: 'another password' } });
    assert.equal(wrong.status, 401, `wrong password: ${wrong.body}`);
    const signedIn = await send('POST', '/auth/signin/simple', { body: account });
    assert.equal(signedIn.status, 200, `sign-in: ${signedIn.body}`);
    assert.equal(await isAdmin(signedIn.cookie), true, 'session of the sign-in');

    const change = { currentPassword: account.password, newPassword: 'another smoke password' };
    const changed = await send('POST', '/user/password', { body: change, cookie: signedIn.cookie });
    assert.equal(changed.status, 204, `password change: ${changed.body}`);
    assert.equal(await isAdmin(signedIn.cookie), undefined, 'the session from before the password change');
    assert.equal(await isAdmin(changed.cookie), true, 'session of the password change');
    // The command for a forgotten password runs next to the server.
    const password = (await command('reset-password', account.username)).match(/ is: ([0-9a-f]{20})$/m)?.[1];
    assert.ok(password, 'the command names the new password');
    assert.equal(await isAdmin(changed.cookie), undefined, 'the session from before the reset');
    const reset = await send('POST', '/auth/signin/simple', { body: { ...account, password } });
    assert.equal(reset.status, 200, `sign-in after the reset: ${reset.body}`);
  }

  async function migrationState(database) {
    const rows = await client(database, "SELECT version::text || ':' || success::text FROM _sqlx_migrations ORDER BY version");
    assert.deepEqual(rows.split('\n'), migrations.map(value => `${value}:true`), 'applied migrations');
    const identity = await client(database, "SELECT instance_id || ':' || layout_version FROM instance_identity");
    const key = await client(database, "SELECT encode(key_id, 'hex') || ':' || encode(public_key, 'hex') || ':' || algorithm FROM content_key_binding WHERE retired_at IS NULL");
    assert.match(identity, /^[a-f0-9-]{36}:[1-9][0-9]*$/);
    assert.match(key, /^[a-f0-9]{16}:[a-f0-9]{64}:ed25519$/);
    return { identity, key };
  }

  async function expectFailure(options, label, matches, exitCode) {
    const result = await container(options, (_, task) => deadline(task.result, 12_000, label, signal));
    if (result.code !== exitCode || !matches(result.stderr ?? '')) {
      console.error(result.stderr || result.error?.message || '');
      throw new Error(`${label} did not fail with the expected exit code and diagnostic`);
    }
  }

  async function refuseMigrationHistory(base, data, database, changeHistory, diagnostic) {
    // Clone the migrated schema and clear the instance binding for an isolated start attempt.
    await client('postgres', `CREATE DATABASE ${database} TEMPLATE ${sourceDB}`);
    await client(database, 'TRUNCATE instance_identity, instance_initialisation, content_key_binding, ticket_key_generation');
    await client(database, changeHistory);
    const historySql = 'SELECT row_to_json(m)::text FROM _sqlx_migrations m ORDER BY version';
    const history = await client(database, historySql);

    await expectFailure({ base, data, database }, database, log => diagnostic.test(log), 1);

    assert.equal(await client(database, historySql), history, 'refused start changed migration history');
    assert.equal(await client(database, `SELECT (SELECT count(*) FROM instance_identity)
      + (SELECT count(*) FROM instance_initialisation) + (SELECT count(*) FROM content_key_binding)
      + (SELECT count(*) FROM ticket_key_generation)`), '0', 'refused start wrote instance rows');
    const files = await readdir(data);
    assert.ok(identityFiles.every(name => !files.includes(name)), 'refused start wrote identity files');
  }

  async function matrixCase(base, badSpec, major) {
    const testDir = join(workspace, 'pg' + major);
    await mkdir(testDir);
    const data = await dataDirectory(join(testDir, 'data'));
    const restored = await dataDirectory(join(testDir, 'restored'));
    const unwritable = await dataDirectory(join(testDir, 'unwritable'));
    const version = Number(await client('postgres', 'SHOW server_version_num'));
    assert.equal(Math.floor(version / 10_000), major);
    let initial;
    const proof = await serving(base, data, sourceDB, async (task, command) => {
      await accounts(task, imagePort, command);
      initial = await migrationState(sourceDB);
      assert.equal((await readFile(join(data, identityFiles[0]), 'utf8')).match(/^id (.+)$/m)?.[1], initial.identity.split(':')[0]);
      await client(sourceDB, `CREATE TABLE image_smoke (value text NOT NULL); INSERT INTO image_smoke VALUES ('${sentinel}');`);
    });
    const secrets = await Promise.all(identityFiles.map(name => readFile(join(data, name))));
    async function persisted(database, path) {
      assert.deepEqual(await migrationState(database), initial, 'database instance identity or key changed');
      assert.equal(await client(database, 'SELECT value FROM image_smoke'), sentinel);
      for (const [i, name] of identityFiles.entries()) {
        assert.ok((await readFile(join(path, name))).equals(secrets[i]), `${name} changed`);
      }
    }

    // A job that was running when the server stopped runs again after the next start.
    await client(sourceDB, `INSERT INTO jobs (id, kind, key, payload, state, attempts, started_at)
      VALUES (gen_random_uuid(), 'cleanup:objects', '', '{}', 'running', 1, now())`);
    await serving(base, data, sourceDB, async task => {
      assert.doesNotMatch(task.stderr, /setup#code=/, 'the setup is finished');
      await persisted(sourceDB, data);
      const jobs = () => client(sourceDB, "SELECT state || ':' || attempts FROM jobs");
      for (const end = Date.now() + 20_000; Date.now() < end && (await jobs()).startsWith('running');) {
        await sleep(250, undefined, { signal });
      }
      assert.equal(await jobs(), 'succeeded:2', 'interrupted job after the restart');
    }, alternateHttpPort);
    await container({ base, data, database: sourceDB, args: [...entrypoint, 'backup'] }, async (_, task) => {
      succeeded(await deadline(task.result, 60_000, 'image backup', signal), 'image backup');
    });
    const sets = (await readdir(join(data, 'backups'))).filter(name => name.startsWith('manual-'));
    assert.equal(sets.length, 1, 'expected one completed manual backup');
    const set = join(data, 'backups', sets[0]);
    const backup = JSON.parse(await readFile(join(set, 'manifest.json'), 'utf8'));
    assert.equal(backup.postgres_server_version_num, version);
    assert.match(backup.pg_dump_version, /^pg_dump \(PostgreSQL\) 18\./);
    assert.equal(`${backup.instance_id}:${backup.layout_version}`, initial.identity, 'backup manifest belongs to another instance');
    assert.equal((await readdir(join(set, 'objects'))).length, 256, 'backup lacks the directories for objects');
    for (const [i, name] of identityFiles.entries()) {
      assert.ok((await readFile(join(set, name))).equals(secrets[i]), `backup ${name} differs`);
      const target = join(restored, name);
      await copyFile(join(set, name), target);
      await chown(target, imageUser, imageUser);
      await chmod(target, 0o600);
    }
    await client('postgres', `CREATE DATABASE ${restoreDB} TEMPLATE template0`);
    assert.equal(await client(restoreDB, "SELECT count(*) FROM pg_tables WHERE schemaname = 'public'"), '0');
    const dumpPath = `/data/backups/${sets[0]}/database.dump`;
    const restoreArgs = [tools + '/pg_restore', '--no-owner', '--no-privileges', '--dbname', dbUrl(restoreDB), dumpPath];
    await container({ base, data, database: restoreDB, args: restoreArgs }, async (_, task) => {
      const result = await deadline(task.result, 60_000, 'image pg_restore', signal);
      if (!restoreSucceeded(result, major)) succeeded(result, 'image pg_restore');
    });
    await serving(base, restored, restoreDB, () => persisted(restoreDB, restored));

    // Upgrade an instance of the previous schema: it is backed up first and keeps its data.
    assert.equal(migrations.at(-1), newestMigration.version, 'update the statements that undo the newest migration');
    await client(restoreDB, newestMigration.undo);
    await serving(base, restored, restoreDB, () => persisted(restoreDB, restored));
    const upgrades = (await readdir(join(restored, 'backups'))).filter(name => name.startsWith('pre-'));
    assert.equal(upgrades.length, 1, 'expected one completed backup before the migration');
    assert.ok(upgrades[0].startsWith(`pre-${migrations.at(-2)}-${newestMigration.version}-`), 'backup of another migration');

    assert.match(replacedBaselineChecksum, /^[0-9a-f]{96}$/);
    await refuseMigrationHistory(base, await dataDirectory(join(testDir, 'replaced-baseline')), 'smoke_replaced_baseline',
      `UPDATE _sqlx_migrations SET checksum = decode('${replacedBaselineChecksum}', 'hex') WHERE version = 1`,
      /development baseline 1 was replaced\. Create a fresh instance/);
    const newerMigration = migrations.at(-1) + 1;
    await refuseMigrationHistory(base, await dataDirectory(join(testDir, 'unknown-migration')), 'smoke_unknown_migration',
      `INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
       VALUES (${newerMigration}, 'newer migration', true, decode(repeat('00', 48), 'hex'), 0)`,
      /migration \d+ is unknown here\); downgrade refused/);

    await expectFailure({ base, data: unwritable, dataMode: 'ro', database: sourceDB }, 'unwritable DATA',
      log => /IMPLUVIUM_DATA_DIR/.test(log) && /read.only|permission denied/i.test(log)
        && /mount|own(?:er|ed)|chmod|uid 10001/i.test(log), 1);
    await expectFailure({ base, data, database: 'missing_database' }, 'invalid database',
      log => /database/i.test(log) && /does not exist|connection|connect/i.test(log), 1);
    await expectFailure({
      destination: broken, base: badSpec, data, database: restoreDB, args: [tools + '/pg_restore', '--version'],
    }, 'missing runtime library', log => /error while loading shared libraries: libpq\.so\.5:/.test(log), 127);
    return { major, postgresVersion: version, pgDumpVersion: backup.pg_dump_version, migrations, proof, readiness: true,
      restart: true, restore: true, replacedBaselineRefused: true, unknownMigrationRefused: true,
      unwritableData: true, invalidDatabase: true, missingLibrary: true, upgrade: true, interruptedJob: true, accounts: true };
  }

  try {
    assert.equal(process.getuid(), 0);
    for (const field of ['uid_map', 'gid_map']) {
      const map = await readFile(`/proc/self/${field}`, 'utf8');
      assert.notEqual(mappedId(map, 0), 0, 'RootlessKit must map namespace root to an unprivileged job user');
      mappedId(map, imageUser);
      if (field === 'uid_map') {
        for (const row of map.trim().split('\n')) {
          const [, start, count] = row.trim().split(/\s+/).map(Number);
          assert.ok(uidRanges.some(([first, end]) => start >= first && start + count <= end),
            'RootlessKit mapped UIDs outside the job builder scope');
        }
      }
    }
    await mkdir(root, { mode: 0o700 });
    await mkdir(library);
    const base = await unpack(bundle);
    const badSpec = await unpack(broken);
    const requiredLib = join(broken, 'rootfs/usr/lib/x86_64-linux-gnu', libraryName);
    await unlink(requiredLib);
    process.stdout.write(JSON.stringify({ ready: true }) + '\n');
    let next = 0;
    for await (const line of input) {
      signal.throwIfAborted();
      const { major } = JSON.parse(line);
      assert.ok(next < postgresMajors.length);
      assert.equal(major, postgresMajors[next++]);
      const result = await matrixCase(base, badSpec, major);
      if (next === postgresMajors.length) {
        assert.equal(await sha256(join(bundle, 'rootfs', binaryPath)), binary);
      }
      process.stdout.write(JSON.stringify(result) + '\n');
      if (next === postgresMajors.length) break;
    }
    assert.equal(next, postgresMajors.length, 'PostgreSQL smoke matrix was interrupted');
    assert.deepEqual(await readdir(root), [], 'runc left container state behind');
  } finally {
    input.close();
    for (const [id, task] of active) await finish(id, task);
  }
}
