import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = name => readFileSync(new URL(`../../../docs/admin/${name}.md`, import.meta.url), 'utf8');

test('the legacy cutover creates a separate Rust instance and preserves the legacy rollback pair', () => {
  const cutover = read('image').split('\n## Switch from the legacy image\n')[1];
  assert.match(cutover, /an empty PostgreSQL database and a separate, empty DATA directory/);
  assert.match(cutover, /refuses a database with the legacy Prisma schema before running migrations/);
  assert.match(cutover, /Keep the legacy image\s+and its configuration with matching backups of its database and DATA/);
  assert.match(read('upgrades'), /\(image\.md#switch-from-the-legacy-image\)/);
});

test('the restore instructions select the client by the archive writer, including on PostgreSQL 16', () => {
  const restore = read('backup').split('\n## Restoring\n')[1];
  assert.match(restore, /Use `pg_restore` 18 or the image's own `pg_restore`/);
  assert.match(restore, /regardless of the database\s+server version/);
  assert.match(restore, /uses `pg_dump` 18 even against PostgreSQL 16/);
  assert.match(restore, /`pg_dump_version` in `manifest\.json` and use a `pg_restore` from the same major version or a newer one/);
  assert.doesNotMatch(restore, /at least the version of the database server/);
});

test('the proxy example reaches the server on its container network without publishing HTTP', () => {
  const image = read('image');
  const run = image.match(/^docker run\b[\s\S]*?^```/m)?.[0];
  assert.match(run, /--name impluvium --network impluvium\b/);
  assert.doesNotMatch(run, /(?:^|\s)(?:--publish(?:-all)?|-p|-P)(?=\s|=|\d)/);
  assert.match(image, /same container network and forward to `http:\/\/impluvium:8080`/);
  assert.match(image, /bind the published server port to the host loopback address/);
});
