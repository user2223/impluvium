import path from 'node:path';
import { cli, InputError, problem, stringOption } from '../ci/common.mjs';
import { checkProductVersion, linuxPackageVersion, readProductVersion, releaseTags } from './product-version.mjs';

await cli(import.meta.url, `Usage: node tools/packaging/version.mjs [--root DIR] [--linux-version | --check [--tag TAG | --ci]]
Print the workspace product version, or its Debian/RPM version with --linux-version.
Use --check to verify the product manifests and Tauri config, and --ci to check the Git tag and any manual probe tag.`, {
  root: stringOption, 'linux-version': { type: 'boolean' }, check: { type: 'boolean' }, tag: stringOption, ci: { type: 'boolean' },
}, options => {
  const { check, tag, ci, 'linux-version': linux } = options;
  if ((check && linux) || (!check && (ci || tag !== undefined)) || (ci && tag !== undefined)) {
    throw new InputError(problem('<arguments>', 1, 'use --tag or --ci with --check; --linux-version is a separate mode'));
  }
  const root = path.resolve(options.root ?? '.');
  if (check) {
    const tags = ci ? releaseTags(process.env.GITHUB_EVENT_NAME, process.env.GITHUB_REF, process.env.PROBE_TAG) : [tag];
    const { version, issues } = checkProductVersion(root, ...tags);
    if (!issues.length) console.log(version);
    return issues;
  }
  const version = readProductVersion(root);
  console.log(linux ? linuxPackageVersion(version).version : version);
  return [];
});
