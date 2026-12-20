import path from 'node:path';
import { tmpdir } from 'node:os';
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { cli, stringOption } from './common.mjs';

await cli(import.meta.url, `Usage: node tools/ci/check-logging-clippy.mjs --root DIR
Run the isolated, compiler-backed logging lint fixture against the engine rules.
Exit: 0 passed, 1 diagnostic mismatch, 2 input or execution error.`, { root: stringOption }, options => {
  const root = path.resolve(options.root ?? '.');
  const fixture = path.join(root, 'tools/ci/test/fixtures/logging-clippy');
  const temp = mkdtempSync(path.join(tmpdir(), 'logging-clippy-'));
  try {
    for (const file of ['Cargo.toml', 'fixture.rs']) copyFileSync(path.join(fixture, file), path.join(temp, file));
    // Resolve against the workspace lock file. Offline resolution without a lock file refuses yanked versions
    // that the workspace still locks; cargo drops the entries the fixture does not use.
    copyFileSync(path.join(root, 'Cargo.lock'), path.join(temp, 'Cargo.lock'));
    const text = readFileSync(path.join(temp, 'fixture.rs'), 'utf8');
    const expected = new Map(text.split('\n').flatMap((line, index) => {
      const match = /\/\/ (disallowed_(?:macros|methods)) (\S+)$/.exec(line);
      return match ? [[`${index + 1}:clippy::${match[1]}`, match[2]]] : [];
    }));
    const result = spawnSync('cargo', ['clippy', '--offline', '--manifest-path', path.join(temp, 'Cargo.toml'),
      '--message-format=json', '--', '-D', 'warnings'], {
      cwd: root, encoding: 'utf8', env: { ...process.env, CLIPPY_CONF_DIR: path.join(root, 'engine/crates') },
    });
    if (result.error) throw result.error;
    const diagnostics = result.stdout.split('\n').filter(Boolean).map(line => JSON.parse(line))
      .filter(item => item.reason === 'compiler-message' && item.message.level === 'error');
    const matched = new Set();
    const unexpected = [];
    for (const { message } of diagnostics) {
      const primary = message.spans.find(span => span.is_primary);
      let site = primary;
      while (site && path.basename(site.file_name) !== 'fixture.rs') site = site.expansion?.span;
      const key = `${site?.line_start}:${message.code?.code}`;
      const rule = expected.get(key);
      if (!rule) unexpected.push(message.message);
      else if (message.message.includes('`' + rule + '`')) matched.add(key);
    }
    if (!result.status || !expected.size || unexpected.length || matched.size !== expected.size) {
      const missing = [...expected].filter(([key]) => !matched.has(key));
      return [`Missing Clippy diagnostics: ${JSON.stringify(missing)}`,
        `Unexpected compiler errors: ${JSON.stringify(unexpected)}`, result.stderr.trim()];
    }
    return [];
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});
