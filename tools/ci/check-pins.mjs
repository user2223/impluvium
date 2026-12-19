import path from 'node:path';
import { existsSync } from 'node:fs';
import { cli, files, InputError, json, keyLine, lineAt, problem, read, stringOption } from './common.mjs';
import { dependencies, manifests } from './cargo.mjs';
import { commands, downloadTools, executable, hasToolWord, withoutRedirections } from './shell.mjs';
import { toml } from './toml.mjs';
import { walkYaml, yaml } from './yaml.mjs';
import { yamlData } from './pnpm-licences.mjs';
import { toolContract } from './protocol-tools.mjs';
import { windowsPins } from './protocol-contract.mjs';
import { protocolWorkflowIssues } from './protocol-workflow.mjs';
import { archivePin, pinFile, readPins } from './pin-list.mjs';

const requiredJobs = ['checks', 'rust', 'server', 'desktop-ui', 'server-image', 'client-linux'];
const jobImagePins = {
  checks: 'FEDORA_CI_IMAGE', rust: 'FEDORA_CI_IMAGE', 'client-linux': 'FEDORA_CI_IMAGE',
  server: 'UBUNTU_CI_IMAGE', 'server-db': 'UBUNTU_CI_IMAGE', 'desktop-ui': 'UBUNTU_CI_IMAGE',
  'server-image': 'UBUNTU_CI_IMAGE',
};
const smokeScript = 'tools/ci/install-smoke-postgres.sh';
const fetchTool = 'tools/ci/fetch-tool.sh';
const aptPins = {
  Dockerfile: {
    tini: 'TRIXIE_TINI_VERSION', 'postgresql-client-18': 'TRIXIE_POSTGRESQL_18_VERSION',
    libpq5: 'TRIXIE_POSTGRESQL_18_VERSION', 'postgresql-client-common': 'TRIXIE_POSTGRESQL_COMMON_VERSION',
  },
  'server-db': { 'postgresql-client-18': 'NOBLE_POSTGRESQL_18_VERSION' },
  [smokeScript]: {
    locales: 'NOBLE_LOCALES_VERSION',
    'postgresql-common': 'NOBLE_POSTGRESQL_COMMON_VERSION', 'postgresql-client-common': 'NOBLE_POSTGRESQL_COMMON_VERSION',
    libpq5: 'NOBLE_POSTGRESQL_18_VERSION',
    ...Object.fromEntries([16, 17, 18].flatMap(major =>
      [`postgresql-${major}`, `postgresql-client-${major}`].map(name => [name, `NOBLE_POSTGRESQL_${major}_VERSION`]))),
  },
};
const nonResolvingCargo = new Set(['fmt', '--version', '-V', 'help', 'version']);
const toolPin = /^(?:[A-Z][A-Z_0-9]*_(?:VERSION|SHA256)|RUST_NIGHTLY|RUSTUP_TOOLCHAIN)$/;
const imagePin = /^[^\s$]+@sha256:[a-f0-9]{64}$/;
const actionPin = /^[^\s@]+@[a-f0-9]{40}$/;
const packageManagerPin = /^pnpm@\d+\.\d+\.\d+\+sha(?:224|256|384|512)\.[a-f0-9]+$/;
const workflowShells = new Set(['bash', 'sh', 'bash -e {0}', 'bash --noprofile --norc -eo pipefail {0}', 'bash --noprofile --norc -euo pipefail {0}', 'sh -e {0}']);
const mountKeys = new Set(['type', 'from', 'source', 'src', 'target', 'dst', 'destination',
  'readonly', 'ro', 'readwrite', 'rw', 'id', 'sharing', 'required', 'mode', 'uid', 'gid', 'size', 'env']);
const packageActions = {
  pnpm: { install: ['install', 'i'], allowed: ['run', 'exec', 'help', 'list', 'ls', 'why', '--version', '-v', '--help', '-h'], download: ['dlx', 'create'] },
  npm: { install: ['install', 'i', 'ci'], allowed: ['run', 'run-script', 'help', 'list', 'ls', 'why', '--version', '-v', '--help', '-h'], download: ['exec', 'x', 'create', 'init'] },
  yarn: { install: ['install'], allowed: ['run', 'exec', 'help', 'list', 'why', '--version', '-v', '--help', '-h'], download: ['dlx', 'create'] },
};
const lockChangingActions = new Set(['update', 'upgrade', 'add', 'remove', 'up', 'dedupe', 'import',
  'uninstall', 'un', 'unlink', 'link', 'rm', 'upgrade-interactive', 'rebuild', 'patch', 'patch-commit', 'set', 'config']);

function imageParts(image) {
  const withoutDigest = image.split('@')[0];
  const slash = withoutDigest.lastIndexOf('/');
  const colon = withoutDigest.lastIndexOf(':');
  return { name: colon > slash ? withoutDigest.slice(0, colon) : withoutDigest,
    tag: colon > slash ? withoutDigest.slice(colon + 1) : '' };
}

function packageAction(tokens) {
  let index = 1;
  if (['--version', '-v', '--help', '-h'].includes(tokens[index]?.value)) {
    return { index, action: tokens[index].value };
  }
  while (tokens[index]?.value.startsWith('-')) {
    const option = tokens[index++].value;
    if (['--filter', '-F', '--dir', '-C', '--prefix'].includes(option)) {
      if (!tokens[index]) return undefined;
      index++;
    } else if (!/^(?:--(?:filter|dir|prefix)=.+|-r|--recursive|-w|--workspace-root|--silent)$/.test(option)) return undefined;
  }
  return { index, action: tokens[index]?.value };
}

// A package name in a lock does not prove which binary an exec launcher will
// select. Reject absent packages; leave that remaining ambiguity as exit 2.
function downloadIsLocked(root, spec) {
  const match = /^(@[^/@\s]+\/[^/@\s]+|[^/@\s]+)(?:@[^\s]+)?$/.exec(spec ?? '');
  if (!match) return undefined;
  const name = match[1];
  try {
    for (const lock of ['pnpm-lock.yaml', 'package-lock.json', 'npm-shrinkwrap.json']) {
      const file = path.join(root, lock);
      if (!existsSync(file)) continue;
      if (lock === 'pnpm-lock.yaml') {
        const packages = yaml(file).value?.packages?.value;
        if (!packages || typeof packages !== 'object' || Array.isArray(packages)) return undefined;
        return Object.keys(packages).some(key => key.startsWith(name + '@'));
      }
      const data = json(file);
      if (!data.packages || typeof data.packages !== 'object' || Array.isArray(data.packages)) return undefined;
      return Object.keys(data.packages).some(key => key === `node_modules/${name}` || key.endsWith(`/node_modules/${name}`));
    }
  } catch (error) {
    if (error instanceof InputError) return undefined;
    throw error;
  }
  if (existsSync(path.join(root, 'yarn.lock'))) return undefined;
  return false;
}

// For the arguments of the xtask program: true when they run `sqlx prepare` and no --locked follows a second --
// (the arguments after it reach the Cargo build that prepare starts). Other uses of the word prepare do not count.
function prepareWithoutLocked(args) {
  const at = args.findIndex((word, index) => word === 'sqlx' && args[index + 1] === 'prepare');
  if (at < 0) return false;
  const rest = args.slice(at + 2), separator = rest.indexOf('--');
  return separator < 0 || !rest.slice(separator + 1).includes('--locked');
}

// The alias that `cargo xtask` expands to must live in the root .cargo/config.toml and run its package with --locked.
// Returns 'locked' or the reason it is not.
function xtaskAlias(root) {
  // An extensionless config takes precedence over config.toml and could replace the alias.
  if (existsSync(path.join(root, '.cargo/config'))) return '.cargo/config (without extension) takes precedence over config.toml; remove it';
  const file = path.join(root, '.cargo/config.toml');
  if (!existsSync(file)) return 'alias xtask is not defined in .cargo/config.toml';
  const alias = toml(file).data.alias?.xtask;
  const words = typeof alias === 'string' ? alias.split(/\s+/).filter(Boolean) : Array.isArray(alias) ? alias : undefined;
  if (!words || words[0] !== 'run') return 'alias xtask must be a cargo run command';
  const own = words.slice(0, words.includes('--') ? words.indexOf('--') : undefined);
  return own.includes('--locked') ? 'locked' : 'alias xtask must run with --locked before its -- separator';
}

function checkAptInstall(tokens, file, state, site) {
  if (!Object.hasOwn(aptPins, site) || path.posix.basename(tokens[0]?.value ?? '') !== 'apt-get') return;
  const action = tokens.findIndex(token => token.value === 'install');
  if (action < 0) return;
  for (const token of tokens.slice(action + 1)) {
    const name = token.value.split(/[:=/]/, 1)[0];
    if (!Object.hasOwn(aptPins[site], name)) continue;
    const pin = aptPins[site][name];
    if (token.literalDollar || token.value !== name + '=${' + pin + '}') {
      state.issues.push(problem(file, token.line, `${name} must use its ${pin} pin`));
    } else state.aptSeen.get(site).add(name);
  }
}

function shellChecks(source, file, firstLine, state, toolVersions, toolChecksums, sourceLines, context = {}) {
  const { issues, fedora, channels, root, pins } = state;
  const parsed = commands(source, file, firstLine, sourceLines, Boolean(pins));
  const verified = new Set();
  const ambiguous = [];
  let corepackArchive;
  const cannotVerify = (tool, line) => {
    throw new InputError(problem(file, line, `cannot verify ${tool} invocation at ${file}:${line}; write it as a plain command`));
  };
  const unsupported = (token, detail) => {
    throw new InputError(problem(file, token?.line ?? firstLine, `unsupported construct: ${detail}`));
  };
  const literalPosition = token => {
    if (parsed.hasTools && /[$`]/.test(token?.value ?? '')) unsupported(token, 'dynamic command or tool action');
  };
  const verify = token => {
    if (token.value.includes('$') || token.value.includes('`')) cannotVerify(path.posix.basename(token.value), token.line);
    for (const occurrence of parsed.occurrences) {
      if (token.positions.includes(occurrence.offset)) verified.add(occurrence.offset);
    }
  };
  for (const raw of parsed) {
    const argumentsOnly = withoutRedirections(raw, file);
    let tokens = executable(argumentsOnly);
    while (tokens.length) {
      literalPosition(tokens[0]);
      const command = path.posix.basename(tokens[0].value);
      if (command === 'rustup' && tokens[1]?.value === 'run') {
        const channel = tokens[2]?.value;
        if (!channel || channel.startsWith('-') || !tokens[3]) {
          throw new InputError(problem(file, tokens[0].line, 'use rustup run CHANNEL COMMAND without options'));
        }
        if (![...channels.values()].includes(channel)) issues.push(problem(file, tokens[0].line, `rustup run ${channel} must match a rust-toolchain.toml channel`));
        tokens = executable(tokens.slice(3));
        continue;
      }
      if (command === 'corepack') {
        literalPosition(tokens[1]);
        verify(tokens[0]);
        if (['pnpm', 'npm', 'npx', 'yarn'].includes(tokens[1]?.value)) { tokens = tokens.slice(1); continue; }
        if (!['enable', 'disable', 'pack', '--version', '-v', '--help', '-h'].includes(tokens[1]?.value)) {
          unsupported(tokens[1] ?? tokens[0], 'corepack action is not allowlisted');
        }
      }
      const manager = ['pnpm', 'npm', 'yarn'].includes(command);
      if (manager) literalPosition(tokens[1]);
      const action = manager ? packageAction(tokens) : undefined;
      if (manager && !action) cannotVerify(command, tokens[0].line);
      if (manager) {
        literalPosition(tokens[action.index]);
        if (action.action === undefined && command === 'yarn') action.action = 'install';
        const policy = packageActions[command];
        if (lockChangingActions.has(action.action)) {
          issues.push(problem(file, tokens[0].line, `${command} ${action.action} changes the lock; update dependencies outside CI`));
        } else if (![...policy.install, ...policy.allowed, ...policy.download].includes(action.action)) {
          unsupported(tokens[action.index] ?? tokens[0], `${command} action ${action.action ?? '(default)'} is not allowlisted`);
        }
      }
      if ((command === 'npx' && !['--version', '-v', '--help', '-h'].includes(tokens[1]?.value)) ||
          (manager && packageActions[command].download.includes(action.action))) {
        verify(tokens[0]);
        let index = command === 'npx' ? 1 : action.index + 1;
        if (['--', '--no-install'].includes(tokens[index]?.value)) index++;
        if (!tokens[index] || tokens[index].value.startsWith('-')) cannotVerify(command, tokens[0].line);
        literalPosition(tokens[index]);
        let spec = tokens[index].value;
        if (action?.action === 'create' || action?.action === 'init') {
          // create vite -> create-vite; @scope/name -> @scope/create-name.
          spec = spec.replace(/^(@[^/]+\/)?([^@/]+)(.*)$/, (_, scope = '', name, version) => `${scope}create-${name}${version}`);
        }
        const locked = downloadIsLocked(root, spec);
        if (locked !== false) ambiguous.push({ tool: command, line: tokens[0].line });
        else issues.push(problem(file, tokens[0].line, `${command} package ${spec} is not in a supported lockfile; use a locked local command`));
        tokens = executable(tokens.slice(index));
        continue;
      }
      if (['pnpm', 'yarn'].includes(command) && action?.action === 'exec') {
        verify(tokens[0]);
        let index = action.index + 1;
        if (tokens[index]?.value === '--') index++;
        if (!tokens[index] || tokens[index].value.startsWith('-')) cannotVerify(command, tokens[0].line);
        tokens = executable(tokens.slice(index));
        continue;
      }
      break;
    }
    const words = tokens.map(token => token.value);
    const command = path.posix.basename(words[0] ?? '');
    const download = ['sh', 'bash'].includes(command) && path.posix.basename(words[1] ?? '') === 'fetch-tool.sh';
    const fetchedCorepack = corepackArchive;
    corepackArchive = undefined;
    if (pins && download) {
      const expectedHelper = file === state.dockerFile ? '/tmp/ci/fetch-tool.sh'
        : file === smokeScript ? '${0%/*}/fetch-tool.sh' : fetchTool;
      if (words[1] !== expectedHelper || (file === smokeScript && tokens[1].literalDollar)) {
        issues.push(problem(file, tokens[1].line, `use the repository helper ${expectedHelper}`));
      } else if (words.length !== 4 || !/^[A-Z][A-Z_0-9]*$/.test(words[2] ?? '') || !archivePin(pins, words[2])) {
        issues.push(problem(file, tokens[0].line, `download needs a version, URL and SHA-256 checksum in ${pinFile}`));
      } else if (words[2] === 'COREPACK' && expectedHelper === fetchTool && context.directory === '.' &&
          raw.length === 4 && raw[0] === tokens[0] && !tokens[3].literalDollar) {
        // A leading simple command cannot be inside a conditional, pipeline or
        // another AND-OR list that suppresses the fetch or its failure.
        const prefix = source.slice(0, tokens[0].positions[0]).replace(/^\s*#[^\n]*$/gm, '').trim();
        const setErrexit = /^set[ \t]+([+-])(?=[eu]*e)[eu]+(?:o[ \t]+pipefail)?$/.exec(prefix);
        const errexit = setErrexit ? setErrexit[1] === '-' : context.errexit;
        if ((!prefix || setErrexit) && (raw.separator === '&&' || (raw.separator === '\n' && errexit))) {
          corepackArchive = words[3];
        }
      }
    }
    if (pins) {
      const downloader = executable(tokens, true)[0];
      if (downloader && downloadTools.has(path.posix.basename(downloader.value))) {
        verify(downloader);
        issues.push(problem(file, downloader.line, `unpinned download; use ${fetchTool} with a named pin`));
      }
      if (['apt-get', 'dnf', 'dnf5'].includes(command) && words.some(word => ['install', 'purge'].includes(word))) {
        for (const token of tokens.slice(1)) if (downloadTools.has(token.value)) verify(token);
      }
      checkAptInstall(words[0] === '$SUDO' ? tokens.slice(1) : tokens, file, state, context.site ?? file);
    }
    if (['cargo', 'pnpm', 'npm', 'npx', 'corepack', 'yarn'].includes(command)) verify(tokens[0]);
    if (command === 'cargo') {
      const channel = words[1]?.startsWith('+') ? words[1].slice(1) : undefined;
      if (channel !== undefined && ![...channels.values()].includes(channel)) {
        issues.push(problem(file, tokens[0].line, `cargo +${channel} must match a rust-toolchain.toml channel`));
      }
      const cargoWords = words.slice(0, words.includes('--') ? words.indexOf('--') : undefined);
      let actionIndex = channel === undefined ? 1 : 2;
      while (['--locked', '--frozen'].includes(cargoWords[actionIndex])) actionIndex++;
      const subcommand = cargoWords[actionIndex];
      literalPosition(tokens[1]);
      literalPosition(tokens[actionIndex]);
      // Do not guess whether an unknown global option consumes the action.
      if (subcommand?.startsWith('-') && !nonResolvingCargo.has(subcommand)) {
        unsupported(tokens[actionIndex], 'Cargo global options before the subcommand; place options after the action');
      }
      const runsXtask = subcommand === 'run' && cargoWords.some((word, index) =>
        (['-p', '--package'].includes(word) && cargoWords[index + 1] === 'server-xtask') || word === '--package=server-xtask');
      if (runsXtask) {
        const separator = words.indexOf('--');
        if (separator >= 0 && prepareWithoutLocked(words.slice(separator + 1))) {
          issues.push(problem(file, tokens[0].line, 'cargo run of server-xtask: sqlx prepare requires --locked forwarded to Cargo after --'));
        }
      }
      if (subcommand === 'xtask') {
        // `cargo xtask` is an alias; its --locked comes from the alias, which must be checked in and locked. The Cargo
        // build that `sqlx prepare` starts takes its arguments after the second --, so --locked must be forwarded there.
        const alias = xtaskAlias(root);
        if (alias !== 'locked') issues.push(problem(file, tokens[0].line, `cargo xtask: ${alias}`));
        if (prepareWithoutLocked(words.slice(actionIndex + 1))) {
          issues.push(problem(file, tokens[0].line, 'cargo xtask sqlx prepare requires --locked forwarded to Cargo after --'));
        }
      } else if (!nonResolvingCargo.has(subcommand) && !cargoWords.some(word => ['--locked', '--frozen'].includes(word))) {
        issues.push(problem(file, tokens[0].line, `cargo ${subcommand ?? '(default)'} requires --locked or --frozen before any -- separator`));
      }
    }
    if (command === 'pnpm') {
      const action = packageAction(tokens).action;
      const flags = words.slice(0, words.includes('--') ? words.indexOf('--') : undefined);
      const overridden = flags.some(word => /^--(?:no-frozen-lockfile|(?:config\.)?frozen-lockfile=false)$/.test(word));
      if (packageActions.pnpm.install.includes(action) && (!flags.includes('--frozen-lockfile') || overridden)) {
        issues.push(problem(file, tokens[0].line, `pnpm ${action} requires --frozen-lockfile without an override`));
      }
    }
    if (['pnpm', 'tauri'].includes(command) && words.includes('build') &&
        (command === 'tauri' || words.includes('tauri'))) {
      const separator = words.indexOf('--');
      if (separator < 0 || !words.slice(separator + 1).includes('--locked')) {
        issues.push(problem(file, tokens[0].line, 'Tauri build requires --locked forwarded to Cargo after --'));
      }
    }
    if (['npm', 'yarn'].includes(command) && packageActions[command].install.includes(packageAction(tokens).action ?? (command === 'yarn' ? 'install' : ''))) {
      const verifiedBootstrap = fetchedCorepack && raw.length === 6 && raw[0] === tokens[0] && !tokens[5]?.literalDollar && words.length === 6 && words.slice(0, 5).join(' ') ===
        'npm install -g --offline --ignore-scripts' && words[5] === fetchedCorepack &&
        words[5] === '$RUNNER_TEMP/corepack.tgz';
      const bootstrap = pins ? verifiedBootstrap : command === 'npm' && packageAction(tokens).action === 'install' &&
        words.some(word => ['-g', '--global'].includes(word)) &&
        words.filter(word => word.startsWith('corepack@')).length === 1 &&
        words.some(word => ['corepack@${COREPACK_VERSION}', 'corepack@$COREPACK_VERSION'].includes(word)) && toolVersions.has('COREPACK_VERSION') &&
        words.filter(word => !word.startsWith('-')).length === 3;
      if (!bootstrap) issues.push(problem(file, tokens[0].line, 'use pnpm install --frozen-lockfile (only the centrally pinned Corepack bootstrap is exempt)'));
    }
    if (['dnf', 'dnf5'].includes(command) && words.includes('install')) {
      for (const token of tokens) {
        const match = /^nodejs(?:(\d+)(?:-[A-Za-z0-9_-]+)?)?$/.exec(token.value);
        if (match) {
          if (!match[1]) issues.push(problem(file, token.line, 'Fedora Node package must name its major, for example nodejs24'));
          else fedora.push({ major: Number(match[1]), file, line: token.line });
        }
        if (token.value === 'npm') issues.push(problem(file, token.line, 'use the matching versioned Fedora Node npm package'));
      }
    }
    if (/--opt\s+context:/.test(words.join(' ')) || words.some(word => /^context:[^=]+=docker-image:\/\//.test(word))) {
      issues.push(problem(file, tokens[0]?.line ?? firstLine, 'image context overrides duplicate Dockerfile pins'));
    }
    for (const token of raw) {
      const assigned = /^([A-Za-z_][A-Za-z_0-9]*)=/.exec(token.value)?.[1];
      const value = assigned ? token.value.slice(assigned.length + 1) : undefined;
      const identity = assigned && !token.literalDollar && ['$' + assigned, '${' + assigned + '}'].includes(value);
      if (!identity && (toolVersions.has(assigned) || toolChecksums.has(assigned) || (pins && Object.hasOwn(pins, assigned)))) {
        issues.push(problem(file, token.line, `${assigned} is pinned again in a run script; use its env reference`));
      }
      if (!identity && /^(?:RUSTUP_TOOLCHAIN|RUST_NIGHTLY|NODE_IMAGE|RUST_IMAGE)=/.test(token.value)) {
        issues.push(problem(file, token.line, 'toolchain/image override duplicates its canonical file'));
      }
    }
  }
  for (const occurrence of parsed.occurrences) {
    if (!verified.has(occurrence.offset)) cannotVerify(occurrence.tool, occurrence.line);
  }
  if (ambiguous.length) cannotVerify(ambiguous[0].tool, ambiguous[0].line);
}

function pinRegistry({ issues, nodeMajors, rustImages, pins }) {
  const registered = new Map();
  const register = (kind, identity, value, file, line, repeated = false) => {
    const key = `${kind}:${identity}`;
    if (registered.has(key) && (!repeated || registered.get(key) !== value)) issues.push(problem(file, line, `duplicate or conflicting ${kind} pin for ${identity}`));
    else registered.set(key, value);
  };
  const imageValues = new Set(), actionValues = new Set();
  for (const [name, value] of Object.entries(pins ?? {})) {
    if (name.endsWith('_IMAGE')) {
      if (!imagePin.test(value)) issues.push(problem(pinFile, 1, `${name} must be pinned by sha256 digest`));
      else {
        const { name: repository, tag } = imageParts(value);
        register('image', `${repository}:${tag}`, value, pinFile, 1);
        imageValues.add(value);
      }
    }
    if (name.endsWith('_ACTION')) {
      if (!actionPin.test(value)) issues.push(problem(pinFile, 1, `${name} must be pinned to a full action commit SHA`));
      else {
        register('action', value.split('@')[0], value, pinFile, 1);
        actionValues.add(value);
      }
    }
  }
  const downloads = new Set(Object.keys(pins ?? {}).filter(name => /_(?:URL|SHA256)$/.test(name))
    .map(name => name.replace(/_(?:URL|SHA256)$/, '')));
  for (const name of downloads) {
    if (!archivePin(pins, name)) issues.push(problem(pinFile, 1, `${name} needs a pinned version, HTTPS URL and SHA-256 checksum`));
  }
  const validateImage = (image, file, line) => {
    if (typeof image !== 'string' || !imagePin.test(image)) {
      issues.push(problem(file, line, 'image must be literal and pinned by sha256 digest')); return;
    }
    if (pins && !imageValues.has(image)) issues.push(problem(file, line, `image literal differs from ${pinFile}: ${image}`));
    const { name, tag } = imageParts(image);
    register('image', `${name}:${tag}`, image, file, line, true);
    if (/(?:^|\/)node$/.test(name)) {
      const match = /^(\d+)(?:[.-]|$)/.exec(tag);
      if (!match) issues.push(problem(file, line, 'Node image tag must name a numeric major'));
      else nodeMajors.push({ major: Number(match[1]), file, line });
    }
    if (/(?:^|\/)(?:rust|rustlang\/rust)$/.test(name)) rustImages.push({ tag, file, line });
  };
  return { register, validateImage, actionValues };
}

function checkWorkflow(state, workflowFile) {
  const { root, issues, register, validateImage, pins, actionValues } = state;
  const toolVersions = new Map(), toolChecksums = new Map();
  const workflow = yaml(path.join(root, workflowFile));
  const jobs = workflow.value?.jobs?.value;
  if (!jobs || Array.isArray(jobs) || typeof jobs !== 'object') throw new InputError(problem(workflowFile, 1, 'expected jobs mapping'));
  const required = path.posix.basename(workflowFile) === 'ci.yml';
  if (required && workflow.value.name?.value !== 'impluvium-ci') issues.push(problem(workflowFile, 1, 'workflow name must be impluvium-ci'));
  for (const name of required ? requiredJobs : []) {
    const job = jobs[name];
    if (!job) { issues.push(problem(workflowFile, 1, `required job ${name} is missing`)); continue; }
    if (typeof job.value !== 'object' || Array.isArray(job.value)) throw new InputError(problem(workflowFile, job.line, 'expected job mapping'));
    for (const key of ['if', 'name', ...(['checks', 'rust'].includes(name) ? ['needs'] : [])]) {
      if (job.value[key]) issues.push(problem(workflowFile, job.value[key].line, `${name}: required jobs cannot have job-level ${key}:`));
    }
    if (job.value.strategy?.value?.matrix) issues.push(problem(workflowFile, job.value.strategy.line, `${name}: required jobs cannot use a matrix`));
    const container = job.value.container;
    if (['checks', 'rust'].includes(name) && container?.value && typeof container.value === 'object' &&
        Object.keys(container.value).some(key => key !== 'image')) issues.push(problem(workflowFile, container.line, `${name}: container must define only its pinned image`));
  }
  if (pins && workflowFile === state.workflowFile) {
    for (const [name, pin] of Object.entries(jobImagePins)) {
      const container = jobs[name]?.value?.container;
      const image = container?.value?.image ?? container;
      if (!imagePin.test(pins[pin] ?? '') || image?.value !== pins[pin]) {
        issues.push(problem(workflowFile, image?.line ?? jobs[name]?.line ?? 1, `${name} container image must match ${pin} in ${pinFile}`));
      }
    }
    const db = jobs['server-db'];
    const matrix = db?.value?.strategy?.value?.matrix;
    const service = db?.value?.services?.value?.postgres?.value?.image;
    const entries = matrix?.value?.postgres?.value;
    const majors = [16, 17, 18];
    if (!/^\$\{\{\s*matrix\.postgres\s*\}\}$/.test(service?.value ?? '') ||
        !matrix?.value || Object.keys(matrix.value).length !== 1 ||
        !Array.isArray(entries) || entries.length !== majors.length ||
        !majors.every(major => {
          const image = pins[`POSTGRESQL_${major}_IMAGE`];
          return imagePin.test(image ?? '') && imageParts(image).tag.split('-')[0] === String(major) &&
            entries.filter(entry => entry.value === image).length === 1;
        })) {
      issues.push(problem(workflowFile, service?.line ?? matrix?.line ?? db?.line ?? 1,
        'server-db postgres service matrix must use the PostgreSQL 16, 17 and 18 pins exactly once each'));
    }
  }
  const centralEnv = workflow.value.env?.value ?? {};
  walkYaml(workflow, (node, keys) => {
    const last = keys.at(-1);
    const shellSetting = last === 'shell' && (
      (keys.length === 3 && keys[0] === 'defaults' && keys[1] === 'run') ||
      (keys.length === 5 && keys[0] === 'jobs' && (
        (keys[2] === 'defaults' && keys[3] === 'run') ||
        (keys[2] === 'steps' && /^\d+$/.test(keys[3])))));
    if (shellSetting) {
      if (typeof node.value !== 'string') throw new InputError(problem(workflowFile, node.line, 'unsupported shell: expected bash or sh'));
      if (hasToolWord(node.value, Boolean(pins))) throw new InputError(problem(workflowFile, node.line, 'unsupported shell: value mentions a tool word'));
      if (!workflowShells.has(node.value)) throw new InputError(problem(workflowFile, node.line, 'unsupported shell: use bash, sh or a standard script template'));
    }
    if (keys.includes('strategy') && keys.includes('matrix') && typeof node.value === 'string' && hasToolWord(node.value)) {
      throw new InputError(problem(workflowFile, node.line, 'unsupported construct: strategy.matrix value mentions a tool word'));
    }
    if (last === 'uses') {
      if (typeof node.value !== 'string' || !actionPin.test(node.value)) {
        if (typeof node.value === 'string' && node.value.startsWith('docker://')) validateImage(node.value.slice(9), workflowFile, node.line);
        else issues.push(problem(workflowFile, node.line, 'action must be pinned to a full 40-character commit SHA'));
      } else {
        if (pins && !actionValues.has(node.value)) issues.push(problem(workflowFile, node.line, `action literal differs from ${pinFile}: ${node.value}`));
        register('action', node.value.split('@')[0], node.value, workflowFile, node.line, true);
      }
    }
    if ((last === 'container' && typeof node.value === 'string') || (last === 'image' && keys.includes('jobs'))) {
      // A service image may name one list of its job's matrix; then every image of that list is checked instead.
      const listed = last === 'image' && keys.length === 5 && keys[0] === 'jobs' && keys[2] === 'services'
        ? /^\$\{\{\s*matrix\.([A-Za-z_]\w*)\s*\}\}$/.exec(node.value ?? '') : null;
      const matrix = listed ? jobs[keys[1]]?.value?.strategy?.value?.matrix?.value : undefined;
      const values = matrix?.[listed[1]]?.value;
      if (listed && Array.isArray(values) && values.length > 0) {
        for (const item of values) validateImage(item.value, workflowFile, item.line);
        // include entries add combinations: each one that sets the key must be a pinned literal too.
        const extra = matrix.include?.value;
        if (extra !== undefined && !Array.isArray(extra)) validateImage(extra, workflowFile, matrix.include.line);
        for (const entry of Array.isArray(extra) ? extra : []) {
          const set = entry.value;
          if (!set || typeof set !== 'object' || Array.isArray(set)) validateImage(set, workflowFile, entry.line);
          else if (Object.hasOwn(set, listed[1])) validateImage(set[listed[1]].value, workflowFile, set[listed[1]].line);
        }
      } else validateImage(node.value, workflowFile, node.line);
    }
    if (keys.at(-2) === 'env') {
      if (/^CARGO_ALIAS_/i.test(last)) issues.push(problem(workflowFile, node.line, `${last} would redefine a Cargo alias; remove it`));
      if (/^(?:NODE_IMAGE|RUST_IMAGE|RUST_NIGHTLY|RUSTUP_TOOLCHAIN|NODE_VERSION|PNPM_VERSION|RUST_VERSION)$/.test(last)) issues.push(problem(workflowFile, node.line, `${last} duplicates a canonical image/version file`));
      const topLevel = keys.length === 2 && keys[0] === 'env';
      if (pins && (Object.hasOwn(pins, last) || (topLevel && toolPin.test(last)))) {
        issues.push(problem(workflowFile, node.line, `${last} is pinned in ${pinFile}`));
      }
      if (!pins && !topLevel && toolPin.test(last) && Object.hasOwn(centralEnv, last)) {
        issues.push(problem(workflowFile, node.line, `${last} must be defined once in workflow-level env`));
      }
      if (!pins && topLevel && toolPin.test(last)) {
        register('tool', last, node.value, workflowFile, node.line);
        if (last.endsWith('_VERSION')) {
          if (typeof node.value !== 'string' || !/^v?\d+\.\d+\.\d+(?:[-+][\w.-]+)?$/.test(node.value)) issues.push(problem(workflowFile, node.line, `${last} must be an exact version`));
          toolVersions.set(last, node.value);
        }
        if (last.endsWith('_SHA256')) {
          if (typeof node.value !== 'string' || !/^[a-f0-9]{64}$/.test(node.value)) issues.push(problem(workflowFile, node.line, `${last} must be a SHA256 checksum`));
          toolChecksums.set(last, node.value);
        }
      }
    }
  });
  for (const name of toolVersions.keys()) {
    if (name !== 'COREPACK_VERSION' && !toolChecksums.has(name.replace(/_VERSION$/, '_SHA256'))) issues.push(problem(workflowFile, 1, `${name} needs a matching SHA256 pin`));
  }
  for (const name of toolChecksums.keys()) {
    if (!toolVersions.has(name.replace(/_SHA256$/, '_VERSION'))) issues.push(problem(workflowFile, 1, `${name} needs a matching version pin`));
  }
  walkYaml(workflow, (node, keys) => {
    if (keys.at(-1) === 'run') {
      const defaultsRun = (keys.length === 2 && keys[0] === 'defaults') ||
        (keys.length === 4 && keys[0] === 'jobs' && keys[2] === 'defaults');
      if (defaultsRun) {
        if (!node.value || typeof node.value !== 'object' || Array.isArray(node.value)) {
          throw new InputError(problem(workflowFile, node.line, 'defaults.run must contain a mapping'));
        }
        return;
      }
      if (typeof node.value !== 'string') throw new InputError(problem(workflowFile, node.line, 'run must contain a shell script'));
      const expression = /\$\{\{\s*(?:matrix|inputs)\b/.exec(node.value);
      if (expression) throw new InputError(problem(workflowFile, node.line + lineAt(node.value, expression.index) - 1,
        'unsupported construct: matrix/inputs expressions in run scripts'));
      const job = jobs[keys[1]]?.value;
      const step = job?.steps?.value?.[keys[3]]?.value;
      const jobDefaults = job?.defaults?.value?.run?.value;
      const defaults = workflow.value.defaults?.value?.run?.value;
      const shell = step?.shell?.value ?? jobDefaults?.shell?.value ?? defaults?.shell?.value ?? 'bash -e {0}';
      const directory = step?.['working-directory']?.value ?? jobDefaults?.['working-directory']?.value ??
        defaults?.['working-directory']?.value ?? '.';
      const site = workflowFile === state.workflowFile && keys[1] === 'server-db' ? 'server-db' : workflowFile;
      shellChecks(node.value, workflowFile, node.line, state, toolVersions, toolChecksums, undefined,
        { site, directory, errexit: workflowShells.has(shell) });
    }
  });

  // Prevent additional version/hash literals from becoming a second tool pin.
  walkYaml(workflow, (node, keys) => {
    if (keys.at(-1) !== 'run' || typeof node.value !== 'string') return;
    for (const [name, value] of [...toolVersions, ...toolChecksums]) {
      if (typeof value !== 'string') continue;
      const escaped = value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const match = new RegExp(`(^|[^\\w.])${escaped}(?![\\w.])`).exec(node.value);
      if (match) issues.push(problem(workflowFile, node.line + lineAt(node.value, match.index) - 1, `${name} is pinned again in a run script; use its env reference`));
    }
  });
  for (const [name, value] of toolVersions) state.toolVersions.set(name, value);
  for (const [name, value] of toolChecksums) state.toolChecksums.set(name, value);
}

// Docker option values may be quoted; retain the remaining shell/JSON body.
function dockerOptions(body, file, line) {
  const options = [];
  let rest = body.trimStart();
  while (rest.startsWith('--')) {
    const match = /^--([a-z-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\s]+)))?(?=\s|$)\s*/.exec(rest);
    if (!match) throw new InputError(problem(file, line, 'unsupported Docker instruction option syntax'));
    options.push({ name: match[1], value: match[2] ?? match[3] ?? match[4], offset: body.length - rest.length });
    rest = rest.slice(match[0].length);
  }
  return { options, rest, restOffset: body.length - rest.length };
}

function checkDockerfile(state) {
  const { root, dockerFile, issues, validateImage, toolVersions, toolChecksums, channels, pins } = state;
  const docker = read(path.join(root, dockerFile));
  const syntax = /^\s*#\s*syntax\s*=\s*(\S+)/gim;
  for (const match of docker.matchAll(syntax)) validateImage(match[1], dockerFile, lineAt(docker, match.index));
  const stages = new Set();
  const args = new Map();
  const argValues = new Map();
  const usedArgs = new Set();
  let beforeFrom = true;
  let stageCount = 0;
  const imageSource = (source, line) => {
    const variable = /^\$(?:\{([A-Za-z_]\w*)\}|([A-Za-z_]\w*))$/.exec(source);
    if (variable) {
      const name = variable[1] ?? variable[2];
      if (!args.has(name)) { issues.push(problem(dockerFile, line, `${name} needs a digest-pinned ARG default`)); return; }
      usedArgs.add(name);
      validateImage(args.get(name).value, dockerFile, args.get(name).line);
    } else if (!stages.has(source.toLowerCase())) validateImage(source, dockerFile, line);
  };
  // Docker removes backslash-newline before interpreting instruction options.
  // Map every retained character back to its physical line for diagnostics.
  let instruction = '', instructionLine = 1, instructionLines = [];
  const instructions = [];
  for (const [index, line] of docker.split('\n').entries()) {
    if (!line.trim() || /^\s*#/.test(line)) continue;
    if (!instruction) instructionLine = index + 1;
    const continued = /\\\s*$/.test(line);
    const text = continued ? line.replace(/\\\s*$/, '') : line;
    instruction += text;
    instructionLines.push(...Array(text.length).fill(index + 1));
    if (!continued) {
      instructions.push({ text: instruction, line: instructionLine, lines: instructionLines });
      instruction = ''; instructionLines = [];
    }
  }
  if (instruction) throw new InputError(problem(dockerFile, instructionLine, 'unfinished Dockerfile continuation'));
  for (const item of instructions) {
    const match = /^\s*(ARG|FROM|RUN|ENV|COPY|ADD|CMD|ENTRYPOINT|EXPOSE|HEALTHCHECK|LABEL|MAINTAINER|ONBUILD|SHELL|STOPSIGNAL|USER|VOLUME|WORKDIR)\s+([\s\S]*)$/i.exec(item.text);
    if (!match) throw new InputError(problem(dockerFile, item.line, 'expected a known Dockerfile instruction'));
    const op = match[1].toUpperCase(), body = match[2];
    const bodyOffset = item.text.length - body.length;
    const location = offset => item.lines[bodyOffset + offset] ?? item.line;
    if (['ONBUILD', 'SHELL'].includes(op)) throw new InputError(problem(dockerFile, item.line, `${op} instructions are not supported; use ordinary shell-form RUN`));
    if (op === 'ARG') {
      const arg = /^([A-Za-z_][A-Za-z_0-9]*)(?:=(.*))?$/.exec(body);
      if (!arg) throw new InputError(problem(dockerFile, item.line, 'malformed ARG'));
      if (arg[2] !== undefined) {
        if (toolVersions.has(arg[1]) || toolChecksums.has(arg[1])) issues.push(problem(dockerFile, item.line, `${arg[1]} must be pinned only in workflow-level env`));
        if (args.has(arg[1])) issues.push(problem(dockerFile, item.line, `duplicate image ARG ${arg[1]}`));
        argValues.set(arg[1], arg[2].replace(/^(['"])(.*)\1$/, '$2'));
        if (pins && Object.hasOwn(pins, arg[1]) && pins[arg[1]] !== argValues.get(arg[1])) {
          issues.push(problem(dockerFile, item.line, `${arg[1]} differs from ${pinFile}`));
        }
      }
      if (arg[2]?.includes('@sha256:')) {
        if (!beforeFrom) issues.push(problem(dockerFile, item.line, 'image ARG defaults must precede the first FROM'));
        args.set(arg[1], { value: arg[2].replace(/^(['"])(.*)\1$/, '$2'), line: item.line });
      }
    }
    if (op === 'FROM') {
      beforeFrom = false;
      const from = /^(?:--platform=\S+\s+)?(\S+)(?:\s+AS\s+(\S+))?\s*$/i.exec(body);
      if (!from) throw new InputError(problem(dockerFile, item.line, 'unsupported FROM syntax'));
      let image = from[1];
      const variable = /^\$(?:\{([A-Za-z_]\w*)\}|([A-Za-z_]\w*))$/.exec(image);
      if (variable) {
        const name = variable[1] ?? variable[2];
        if (!args.has(name)) issues.push(problem(dockerFile, item.line, `${name} needs a digest-pinned ARG default`));
        else {
          image = args.get(name).value;
          if (!usedArgs.has(name)) validateImage(image, dockerFile, args.get(name).line);
          usedArgs.add(name);
        }
      } else if (!stages.has(image.toLowerCase()) && image !== 'scratch') validateImage(image, dockerFile, item.line);
      stages.add(String(stageCount++));
      if (from[2]) stages.add(from[2].toLowerCase());
    }
    if (op === 'ADD' && pins && /(?:https?|git|ssh):\/\/|\bgit@|\$/.test(body)) {
      issues.push(problem(dockerFile, item.line, 'unpinned or dynamic ADD source; use fetch-tool.sh for downloads'));
    }
    if (op === 'COPY') {
      for (const option of dockerOptions(body, dockerFile, item.line).options) {
        if (option.name !== 'from') continue;
        if (!option.value) throw new InputError(problem(dockerFile, item.line, 'use COPY --from=SOURCE'));
        imageSource(option.value, location(option.offset));
      }
    }
    if (op === 'RUN') {
      const parsed = dockerOptions(body, dockerFile, item.line);
      for (const option of parsed.options) {
        if (!['mount', 'network', 'security'].includes(option.name) || !option.value) {
          throw new InputError(problem(dockerFile, item.line, 'unsupported RUN option; use --mount=, --network= or --security='));
        }
        if (option.name === 'mount') {
          const seen = new Set();
          for (const field of option.value.split(',')) {
            const [name, ...parts] = field.split('=');
            const key = name.toLowerCase();
            if (!mountKeys.has(key) || seen.has(key)) {
              throw new InputError(problem(dockerFile, location(option.offset), 'unsupported mount key: unknown or duplicate key'));
            }
            seen.add(key);
            const value = parts.join('=').replace(/^(['"])(.*)\1$/, '$2');
            if (!parts.length && !['readonly', 'ro', 'readwrite', 'rw', 'required'].includes(key)) {
              throw new InputError(problem(dockerFile, location(option.offset), 'unsupported mount key: expected key=value'));
            }
            if (key === 'from') {
              if (!value) throw new InputError(problem(dockerFile, location(option.offset), 'unsupported mount source: expected from=SOURCE'));
              imageSource(value, location(option.offset));
            }
          }
        }
      }
      const script = parsed.rest;
      if (script.startsWith('[') || /<<[-~]?\s*['"]?\w/.test(script)) throw new InputError(problem(dockerFile, item.line, 'use ordinary shell-form RUN without a Dockerfile here-document'));
      shellChecks(script, dockerFile, location(parsed.restOffset), state, toolVersions, toolChecksums,
        item.lines.slice(bodyOffset + parsed.restOffset));
    }
    if (op === 'ENV') {
      for (const name of [...toolVersions.keys(), ...toolChecksums.keys()]) {
        if (new RegExp(`(?:^|\\s)${name}(?:=|\\s)`).test(body)) issues.push(problem(dockerFile, item.line, `${name} must be pinned only in workflow-level env`));
      }
    }
    if (op === 'ENV' && /\bRUSTUP_TOOLCHAIN(?:=|\s)/.test(body)) {
      let value = /\bRUSTUP_TOOLCHAIN(?:=|\s+)(["']?)([^\s"']+)\1/.exec(body)?.[2];
      const variable = /^\$(?:\{(\w+)\}|(\w+))$/.exec(value ?? '');
      if (variable) value = argValues.get(variable[1] ?? variable[2]);
      const rootChannel = channels.get('rust-toolchain.toml');
      if (!value || value !== rootChannel) issues.push(problem(dockerFile, item.line, 'RUSTUP_TOOLCHAIN must match rust-toolchain.toml'));
      if (pins && value !== pins.RUST_STABLE_VERSION) issues.push(problem(dockerFile, item.line, `RUSTUP_TOOLCHAIN differs from ${pinFile}`));
    }
  }
  for (const [name, arg] of args) if (!usedArgs.has(name)) issues.push(problem(dockerFile, arg.line, `unused image pin ${name}`));

}

function checkPackages(state) {
  const { root, allFiles, issues, fedora, nodeMajors, toolVersions, toolChecksums, dockerFile, workflowFile, pins } = state;
  const nodeFile = '.node-version';
  const nodeVersion = read(path.join(root, nodeFile)).trim();
  if (!/^\d+$/.test(nodeVersion)) throw new InputError(problem(nodeFile, 1, 'expected a single Node major'));
  const major = Number(nodeVersion);
  if (pins && nodeVersion !== pins.NODE_VERSION) issues.push(problem(nodeFile, 1, `Node major differs from ${pinFile}`));
  if (major !== 24) issues.push(problem(nodeFile, 1, 'CI tools require Node major 24'));
  for (const file of allFiles) {
    if (path.basename(file) === '.nvmrc' || (path.basename(file) === '.node-version' && file !== nodeFile)) {
      issues.push(problem(file, 1, 'Node version belongs only in root .node-version'));
    }
  }
  for (const file of allFiles.filter(file => path.basename(file) === 'package.json')) {
    const absolute = path.join(root, file), source = read(absolute), data = json(absolute);
    if (file === 'package.json' && (typeof data.packageManager !== 'string' || !packageManagerPin.test(data.packageManager))) {
      issues.push(problem(file, keyLine(source, 'packageManager'), 'root packageManager must pin pnpm exactly with an integrity hash'));
    }
    if (file === 'package.json' && pins && data.packageManager !== pins.PNPM_PACKAGE_MANAGER) {
      issues.push(problem(file, keyLine(source, 'packageManager'), `packageManager differs from ${pinFile}`));
    }
    if (file !== 'package.json' && data.packageManager) issues.push(problem(file, keyLine(source, 'packageManager'), 'packageManager must be defined only in root package.json'));
    const engine = data.engines?.node;
    if (engine !== undefined) {
      // A major, exact version, caret/tilde in that major, or an explicitly
      // bounded same-major range. Open-ended >= ranges also allow future majors.
      const text = String(engine).trim();
      const exact = /^(?:[~^]?)(\d+)(?:\.(?:\d+|x|\*)){0,2}$/.exec(text);
      const bounded = /^>=\s*(\d+)(?:\.\d+){0,2}\s+<\s*(\d+)(?:\.0){0,2}$/.exec(text);
      const sameMajor = exact && Number(exact[1]) === major;
      const boundedMajor = bounded && Number(bounded[1]) === major && Number(bounded[2]) === major + 1;
      if (!sameMajor && !boundedMajor) {
        issues.push(problem(file, keyLine(source, 'node'), `engines.node must constrain Node to major ${major}`));
      }
    }
    for (const section of ['dependencies', 'devDependencies', 'optionalDependencies', 'peerDependencies']) {
      for (const [name, version] of Object.entries(data[section] ?? {})) {
        if (typeof version !== 'string' || /^(?:latest|\*|>=)/.test(version)) issues.push(problem(file, keyLine(source, name), `${name}: dependency must have a bounded version`));
      }
    }
    for (const [name, script] of Object.entries(data.scripts ?? {})) {
      if (typeof script !== 'string') throw new InputError(problem(file, keyLine(source, name), 'package script must be a string'));
      shellChecks(script, file, keyLine(source, name), state, toolVersions, toolChecksums);
    }
  }
  if (json(path.join(root, 'package.json')).engines?.node === undefined) issues.push(problem('package.json', 1, 'root engines.node must specify the Node major'));
  const cargo = manifests(root);
  for (const manifest of cargo.filter(item => !item.relative.startsWith('server/deploy-template/'))) {
    const workspaceDependencies = Object.entries(manifest.data.workspace?.dependencies ?? {}).map(([alias, value]) => ({
      alias, value, line: manifest.entries.find(item => item.keys[0] === 'workspace' && item.keys[2] === alias)?.line ?? 1,
    }));
    for (const dependency of [...dependencies(manifest), ...workspaceDependencies]) {
      const version = typeof dependency.value === 'string' ? dependency.value : dependency.value?.version;
      if (typeof version === 'string' && /\*|>=/.test(version)) issues.push(problem(manifest.relative, dependency.line, `${dependency.alias}: Cargo dependency must have a bounded version`));
    }
  }
  if (!nodeMajors.length) issues.push(problem(dockerFile, 1, 'no tagged Node image found'));
  if (!fedora.length) issues.push(problem(workflowFile, 1, 'no versioned Fedora Node package found'));
  for (const pin of [...nodeMajors, ...fedora]) if (pin.major !== major) issues.push(problem(pin.file, pin.line, `Node major ${pin.major} differs from ${nodeFile} (${major})`));

}

function checkToolchains({ root, allFiles, issues, channels, pins }) {
  for (const file of allFiles.filter(file => path.basename(file) === 'rust-toolchain.toml')) {
    const parsed = toml(path.join(root, file));
    const channel = parsed.data.toolchain?.channel;
    const line = parsed.entries.find(item => item.keys.join('.') === 'toolchain.channel')?.line ?? 1;
    if (typeof channel !== 'string' || !/^(?:\d+\.\d+\.\d+|nightly-\d{4}-\d{2}-\d{2})$/.test(channel)) issues.push(problem(file, line, 'toolchain must be an exact stable release or dated nightly'));
    const expected = file === 'rust-toolchain.toml' ? 'RUST_STABLE_VERSION' : 'RUST_NIGHTLY_VERSION';
    if (pins && channel !== pins[expected]) issues.push(problem(file, line, `Rust channel differs from ${expected} in ${pinFile}`));
    channels.set(file, channel);
  }
  if (!channels.has('rust-toolchain.toml')) throw new InputError(problem('rust-toolchain.toml', 1, 'root toolchain file is required'));
}

export function check(options) {
  const root = path.resolve(options.root ?? '.');
  const protocol = existsSync(path.join(root, 'engine/protocol/xtask/Cargo.toml'));
  const pins = protocol || existsSync(path.join(root, pinFile)) ? readPins(root) : undefined;
  const state = {
    root, pins, allFiles: files(root).filter(file => !file.startsWith('server/deploy-template/')),
    workflowFile: '.gitea/workflows/ci.yml', dockerFile: 'Dockerfile', issues: [],
    nodeMajors: [], rustImages: [], fedora: [], toolVersions: new Map(), toolChecksums: new Map(), channels: new Map(),
    aptSeen: new Map(Object.keys(aptPins).map(site => [site, new Set()])),
  };
  if (pins) {
    for (const key of new Set(Object.values(aptPins).flatMap(Object.values))) {
      if (!/^(?:\d+:)?\d[0-9A-Za-z.+~]*(?:-[0-9A-Za-z.+~]+)*$/.test(pins[key] ?? '')) {
        state.issues.push(problem(pinFile, 1, `${key} needs an exact Debian package version`));
      }
    }
  }
  Object.assign(state, pinRegistry(state));
  checkToolchains(state);
  const workflows = state.allFiles.filter(file => /^(?:\.gitea|\.github)\/workflows\//.test(file));
  if (!workflows.includes(state.workflowFile)) throw new InputError(problem(state.workflowFile, 1, 'required workflow file is missing'));
  for (const file of workflows) checkWorkflow(state, file);
  checkDockerfile(state);
  checkPackages(state);
  if (pins && state.allFiles.includes(smokeScript)) {
    shellChecks(read(path.join(root, smokeScript)), smokeScript, 1, state, state.toolVersions, state.toolChecksums);
  }
  if (pins) {
    for (const [site, seen] of state.aptSeen) {
      const file = site === 'server-db' ? state.workflowFile : site;
      for (const [name, pin] of Object.entries(aptPins[site])) {
        if (!seen.has(name)) state.issues.push(problem(file, 1, `${site} must install ${name} with its ${pin} pin`));
      }
    }
  }
  if (protocol) {
    toolContract(root);
    windowsPins(root);
    state.issues.push(...protocolWorkflowIssues(yamlData(path.join(root, state.workflowFile))).map(message => problem(state.workflowFile, 1, message)));
  }
  const { issues, rustImages, channels, dockerFile } = state;
  if (!rustImages.length) issues.push(problem(dockerFile, 1, 'no Rust image found'));
  for (const image of rustImages) {
    const channel = channels.get('rust-toolchain.toml');
    if (typeof channel !== 'string' || !(image.tag === channel || image.tag.startsWith(channel + '-'))) issues.push(problem(image.file, image.line, `Rust image tag must match root toolchain ${channel}`));
  }
  return issues;
}

await cli(import.meta.url, `Usage: node tools/ci/check-pins.mjs [--root DIR]
Check every file under .gitea/workflows/ and .github/workflows/, Dockerfile, toolchains and package/Cargo manifests.
Require digest images, commit actions, centralized tool pins, locked Cargo commands, frozen pnpm installs,
stable required job IDs, matching Rust image/toolchain and Node 24 across image/package/engines inputs.
Compare build literals with tools/ci/versions.env and require pinned direct downloads.
Deployment templates and generated trees are excluded. See tools/ci/README.md for supported input syntax.
Exit: 0 passed, 1 policy violation, 2 usage or input error.`, { root: stringOption }, check);
