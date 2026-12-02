import path from 'node:path';
import { InputError, problem, read } from './common.mjs';

export const pinFile = 'tools/ci/versions.env';

export function readPins(root) {
  const values = {};
  for (const [index, line] of read(path.join(root, pinFile)).split('\n').entries()) {
    if (!line.trim() || line.trimStart().startsWith('#')) continue;
    const match = /^([A-Z][A-Z_0-9]*)=([A-Za-z0-9_./:@+%-][A-Za-z0-9_./:@+%~-]*)$/.exec(line);
    if (!match || Object.hasOwn(values, match[1])) {
      throw new InputError(problem(pinFile, index + 1, 'expected a unique literal NAME=value assignment'));
    }
    values[match[1]] = match[2];
  }
  return values;
}

export function archivePin(values, name) {
  const version = values[name + '_VERSION'], url = values[name + '_URL'], sha256 = values[name + '_SHA256'];
  if (!/^(?:v?\d+\.\d+\.\d+(?:[-+][\w.-]+)?|\d{8}|[A-F0-9]{8})$/.test(version ?? '') ||
      !/^https:\/\/[a-zA-Z0-9.-]+\/[A-Za-z0-9_./%+-]+$/.test(url ?? '') ||
      !url.split('/').slice(3).join('/').includes(version) || !/^[a-f0-9]{64}$/.test(sha256 ?? '')) {
    return undefined;
  }
  return { version, url, sha256 };
}
