// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire, stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const root = new URL('../../../', import.meta.url);

test('the production depot schema validates the raw upload fixture with an arbitrary chunk key', async () => {
  const require = createRequire(new URL('server/package.json', root));
  const [{ type }, { configure }, routeSource, validatorSource, manifestSource] = await Promise.all([
    import(pathToFileURL(require.resolve('arktype')).href),
    import(pathToFileURL(require.resolve('arktype/config')).href),
    readFile(new URL('server/server/api/v1/admin/depot/upload.post.ts', root), 'utf8'),
    readFile(new URL('server/server/arktype.ts', root), 'utf8'),
    readFile(new URL('fixtures/depot-manifest.json', import.meta.url), 'utf8'),
  ]);
  const config = validatorSource.match(/export (const throwingArktype = configure\([\s\S]*?\);)/)?.[1];
  const schema = routeSource.match(/const UploadManifest = [\s\S]*?(?=\r?\nexport default)/)?.[0];
  assert.ok(config && schema);
  const validate = new Function('type', 'configure',
    `${stripTypeScriptTypes(`${config}\n${schema}`)}\nreturn UploadManifest;`,
  )(type, configure);

  const body = JSON.parse(`{"gameId":"game","versionName":"Version","fileList":["game"],"manifest":${manifestSource}}`);
  assert.deepEqual(Object.keys(validate(body).manifest.chunks), ['length']);
  const invalid = structuredClone(body);
  invalid.manifest.chunks.length.files[0].length = 'seven';
  assert.throws(() => validate(invalid), /length/);
});
