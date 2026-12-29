// Whether the protocol checks of a run can say anything new. They depend on the engine, the dependencies, the
// toolchain and the tools of the CI, and on nothing in the server or the web interface.
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { cli, required, stringOption } from './common.mjs';
import { baseSelection } from './protocol-base.mjs';
import { fail } from './protocol-contract.mjs';

const inputs = [/^engine\//, /(^|\/)Cargo\.(toml|lock)$/, /(^|\/)rust-toolchain(\.toml)?$/, /(^|\/)\.cargo\//, /^\.gitea\//,
  /^(package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|\.npmrc|deny\.toml|\.?clippy\.toml|\.gitattributes)$/];
/** Files in tools/ci that only the server and the web interface use. Every other file there counts as an input. */
export const serverOnly = ['tools/ci/server-tests.json', 'tools/ci/server-db-tests.env', 'tools/ci/server-dependencies.json',
  'tools/ci/check-api-routes.mjs', 'tools/ci/check-server-boundaries.mjs', 'tools/ci/oci-smoke.mjs', 'tools/ci/oci-smoke-bundle.mjs', 'tools/ci/install-smoke-postgres.sh', 'tools/ci/names-baseline.json',
  'tools/ci/fixtures/registry-api-types.ts', 'tools/ci/fixtures/registry-foundation-types.ts'];

/** The self-tests in tools/ci/test run every time and are used by no other step that the scope decides about. */
export const isInput = file => inputs.some(pattern => pattern.test(file)) ||
  file.startsWith('tools/ci/') && !file.startsWith('tools/ci/test/') && !serverOnly.includes(file);

/** Only a pull request can leave the checks out. Release tags, the weekly run and a run by hand are complete. */
export function protocolScope(event, base, files) {
  if (event !== 'pull_request') return { protocol: true, reason: `a complete run (${event})` };
  if (base?.status !== 'available') return { protocol: true, reason: 'there is no base to compare with' };
  if (!files?.length) return { protocol: true, reason: 'no changed file was found' };
  const found = files.filter(isInput);
  return found.length ? { protocol: true, reason: `${found.length} changed inputs, the first is ${found[0]}` } :
    { protocol: false, reason: `none of the ${files.length} changed files is an input` };
}

function changedFiles(root, base, head) {
  const git = args => {
    const result = spawnSync('git', args, { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
    if (result.error || result.signal || result.status !== 0) fail(`git ${args[0]} failed: ${result.stderr}`);
    return result.stdout;
  };
  if (git(['rev-parse', 'HEAD']).trim() !== head) fail('checkout and declared source SHA differ');
  git(['fetch', '--no-tags', '--depth=1', 'origin', base]);
  // Without rename detection both names of a moved file are in the list.
  return git(['diff', '--name-only', '--no-renames', '-z', base, head]).split('\0').filter(Boolean);
}

function run(options) {
  required(options, 'root', 'event', 'ref', 'current-sha');
  if (!/^[a-f0-9]{40}$/.test(options['current-sha'])) fail('current-sha must be a commit SHA');
  const base = baseSelection(options.event, options.ref, options['pr-base'], options.before);
  const comparable = options.event === 'pull_request' && base.status === 'available';
  const files = comparable ? changedFiles(path.resolve(options.root), base.sha, options['current-sha']) : [];
  const { protocol, reason } = protocolScope(options.event, base, files);
  console.error(`Protocol checks: ${protocol ? 'run' : 'left out'}, ${reason}.`);
  console.log(`protocol=${protocol}`);
  return [];
}
await cli(import.meta.url, `Usage: node tools/ci/protocol-scope.mjs --root DIR --event EVENT --ref REF --current-sha SHA [--pr-base SHA] [--before SHA]
Print protocol=false when a pull request changes no input of the protocol checks, and protocol=true otherwise.
Exit: 0 decided, 2 usage, input or Git error.`, {
  root: stringOption, event: stringOption, ref: stringOption, 'current-sha': stringOption, 'pr-base': stringOption, before: stringOption,
}, run);
