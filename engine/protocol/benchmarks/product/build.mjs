// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('../../../../', import.meta.url));
const EXAMPLE = 'product-manifest-verifier';
const PACKAGE = 'impluvium-client';
const TARGETS = [
  { name: 'product_manifest_verifier', kind: 'example', crateType: 'bin' },
  { name: 'impluvium_client', kind: 'lib', crateType: 'lib' },
  { name: 'impluvium_protocol', kind: 'lib', crateType: 'lib' },
];

function command(program, args, env = process.env, stderr = 'pipe') {
  return execFileSync(program, args, {
    cwd: ROOT, encoding: 'utf8', env, maxBuffer: 32 * 1024 * 1024, stdio: ['ignore', 'pipe', stderr],
  }).trim();
}

export async function sha256(file) {
  const hash = createHash('sha256');
  for await (const block of createReadStream(file)) hash.update(block);
  return hash.digest('hex');
}

export async function sourceState() {
  return {
    revision: command('git', ['rev-parse', 'HEAD']),
    clean: command('git', ['--no-optional-locks', 'status', '--porcelain', '--untracked-files=normal']) === '',
    lockSha256: await sha256(join(ROOT, 'Cargo.lock')),
  };
}

function optional(file) {
  try {
    return readFileSync(file, 'utf8');
  } catch (error) {
    if (error.code === 'ENOENT') return null;
    throw error;
  }
}

export function cargoConfiguration(root, cargoHome, read = optional) {
  const configFiles = (directory, scope) => ['config', 'config.toml'].flatMap(name => {
    const text = read(join(directory, name));
    if (text === null) return [];
    const lines = text.split('\n').map(line => line.trim()).filter(line => line && !line.startsWith('#'));
    // The checked-in root only defines command aliases. Reject other tables,
    // top-level settings and includes when qualifying a measurement.
    const aliasesOnly = lines.length === 0 || (lines[0] === '[alias]' &&
      lines.slice(1).every(line => /^[\w-]+\s*=\s*"[^"]*"$/.test(line)));
    return [{ scope, name, aliasesOnly, sha256: createHash('sha256').update(text).digest('hex') }];
  });

  const files = configFiles(join(root, '.cargo'), 'repository');
  for (let dir = root; dirname(dir) !== dir;) {
    dir = dirname(dir);
    files.push(...configFiles(join(dir, '.cargo'), 'ancestor'));
  }
  files.push(...configFiles(cargoHome, 'cargo_home'));
  return files;
}

function flagValues(args, ...names) {
  return args.flatMap((arg, index) => {
    for (const name of names) {
      if (arg === name) return [args[index + 1] ?? ''];
      if (arg.startsWith(`${name}=`)) return [arg.slice(name.length + 1)];
      if (name === '-C' && arg.startsWith('-C')) return [arg.slice(2)];
    }
    return [];
  });
}

export function buildEvidence(artifacts, invocations, target) {
  return TARGETS.map(({ name, kind, crateType }) => {
    const targets = artifacts.filter(record => record.target.name.replaceAll('-', '_') === name &&
      record.target.kind.includes(kind));
    const calls = invocations.filter(call => flagValues(call.args, '--crate-name').includes(name) &&
      flagValues(call.args, '--crate-type').includes(crateType));
    return {
      name, artifactCount: targets.length, invocationCount: calls.length,
      profile: targets[0]?.profile ?? null, features: targets[0]?.features ?? [],
      compiler: calls.map(({ args, status }) => {
        const codegen = flagValues(args, '-C', '--codegen').map(value => value.replaceAll('_', '-'));
        return {
          status, targetMatches: flagValues(args, '--target').join() === target,
          optimization: codegen.filter(value => /^opt-level(?:=|$)/.test(value)),
          debugAssertions: codegen.filter(value => /^debug-assertions(?:=|$)/.test(value)),
          incremental: codegen.some(value => /^incremental(?:=|$)/.test(value)),
          debugCfg: flagValues(args, '--cfg').some(value => /^debug_assertions(?:=|$)/.test(value)),
          responseFile: args.some(arg => arg.startsWith('@')),
        };
      }),
    };
  });
}

export function optimizedArtifacts(evidence) {
  return evidence.length === TARGETS.length && evidence.every((entry, index) =>
    entry.name === TARGETS[index].name && entry.artifactCount === 1 && entry.invocationCount === 1 &&
    entry.profile?.opt_level === '3' && entry.profile.debug_assertions === false &&
    entry.compiler.length === 1 && entry.compiler.every(call =>
      call.status === 0 && call.targetMatches && !call.debugCfg && !call.responseFile && !call.incremental &&
      call.optimization.join() === 'opt-level=3' &&
      (call.debugAssertions.length === 0 || (call.debugAssertions.length === 1 &&
        /^debug-assertions=(?:off|no|false|0)$/.test(call.debugAssertions[0])))));
}

export function controlledConfiguration(before, after) {
  return [before, after].every(config =>
    config.every(file => file.scope === 'repository' && file.aliasesOnly)) &&
    JSON.stringify(before) === JSON.stringify(after);
}

export function buildOverrides(env) {
  // Cache locations are checked separately. Record override names, including
  // empty values, without publishing flag contents, tool paths or credentials.
  const cargoAndRust = /^(?:CARGO(?:_|$)|RUST)/;
  const native = /^(?:(?:HOST|TARGET)_)?(?:CC|CXX|CPP|AR|AS|LD|NM|RANLIB|STRIP|OBJCOPY|CFLAGS|CXXFLAGS|CPPFLAGS|LDFLAGS|ARFLAGS)(?:_|$)/;
  const toolchain = /^(?:CMAKE|PKG_CONFIG|AWS_LC|OPENSSL)(?:_|$)|^(?:CROSS_COMPILE|CRATE_CC_NO_DEFAULTS|BUILD_CC|COMPILER_PATH|GCC_EXEC_PREFIX|LIBRARY_PATH|CPATH|C_INCLUDE_PATH|CPLUS_INCLUDE_PATH|SDKROOT|NODE_OPTIONS)$/;
  return Object.keys(env).filter(name => name !== 'CARGO_HOME' && name !== 'RUSTUP_HOME' &&
    (cargoAndRust.test(name) || native.test(name) || toolchain.test(name))).sort();
}

export async function build(output, debug) {
  const source = await sourceState();
  const channel = /^channel = "([^"]+)"$/m.exec(readFileSync(join(ROOT, 'rust-toolchain.toml'), 'utf8'))?.[1];
  if (!channel) throw new Error('missing Rust toolchain pin');
  const rustcPath = realpathSync(command('rustup', ['which', '--toolchain', channel, 'rustc']));
  const cargoPath = realpathSync(command('rustup', ['which', '--toolchain', channel, 'cargo']));
  const compiler = command(rustcPath, ['--version', '--verbose']);
  const target = /^host: (\S+)$/m.exec(compiler)?.[1];
  const cargo = command(cargoPath, ['--version', '--verbose']);
  const pinnedCompiler = /^release: (\S+)$/m.exec(compiler)?.[1] === channel &&
    /^release: (\S+)$/m.exec(cargo)?.[1] === channel;
  if (!target || !target.includes('-linux-')) throw new Error('expected a native Linux Rust toolchain');

  const launcher = join(output, 'record-rustc.mjs');
  const log = join(output, 'rustc.jsonl');
  writeFileSync(launcher, readFileSync(new URL('record-rustc.mjs', import.meta.url)), { flag: 'wx', mode: 0o755 });
  writeFileSync(log, '', { flag: 'wx' });
  const env = {
    ...process.env,
    RUSTC: rustcPath,
    RUSTC_WRAPPER: launcher,
    RUSTC_WORKSPACE_WRAPPER: '',
    CARGO_ENCODED_RUSTFLAGS: '',
    CARGO_INCREMENTAL: '0',
    IMPLUVIUM_BENCH_RUSTC: rustcPath,
    IMPLUVIUM_BENCH_RUSTC_LOG: log,
  };
  const overrides = buildOverrides(process.env);
  const cargoHome = resolve(ROOT, env.CARGO_HOME || join(homedir(), '.cargo'));
  const before = cargoConfiguration(ROOT, cargoHome);
  const args = ['build', '--locked', '--offline', '-p', PACKAGE, '--example', EXAMPLE,
    '--target', target, ...(debug ? [] : ['--release'])];
  const stdout = command(cargoPath, [...args, '--target-dir', join(output, 'build'), '--message-format=json'], env, 'inherit');
  const after = cargoConfiguration(ROOT, cargoHome);
  const artifacts = stdout.split('\n').map(line => JSON.parse(line))
    .filter(record => record.reason === 'compiler-artifact');
  const executable = artifacts.find(record =>
    record.target.name === EXAMPLE && record.target.kind.includes('example'))?.executable;
  if (!executable) throw new Error('Cargo did not report the verifier executable');
  const invocations = readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map(line => JSON.parse(line));

  return {
    executable,
    parameters: {
      source, compiler, pinnedCompiler, cargo, target, command: ['cargo', ...args],
      profile: debug ? 'dev' : 'release', overrides,
      cargoConfiguration: { before, after },
      artifacts: buildEvidence(artifacts, invocations, target),
      binarySha256: await sha256(executable),
      node: process.version, openssl: process.versions.openssl,
    },
  };
}
