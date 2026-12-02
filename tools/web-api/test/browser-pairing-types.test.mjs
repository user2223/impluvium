// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkRegistryTypes } from '../check-registry-types.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const fixture = fileURLToPath(new URL('./fixtures/browser-pairing.ts', import.meta.url));
const consumer = /server\/composables\/pairing\.ts/;
const answers = /tools\/web-api\/test\/fixtures\/browser-pairing\.ts/;

test('browser pairing compiles and rejects registry contract mutations', async (t) => {
  assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);

  for (const [name, file, before, after, diagnostic] of [
    ['callback route', 'generated/routes', 'POST /api/v1/client/auth/callback', 'POST /api/v1/client/auth/other', consumer],
    ['claim query', 'generated/routes', 'never, S.PairingClientId, RequestBody<"none", never>', 'never, { clientId: string }, RequestBody<"none", never>', consumer],
    ['callback approval body', 'generated/routes', 'RequestBody<"json", S.PairingClientId>, Answer<200, "json", Exclude<S.PairingCallback, undefined>>', 'RequestBody<"json", { clientId: string }>, Answer<200, "json", Exclude<S.PairingCallback, undefined>>', consumer],
    ['code approval body', 'generated/routes', 'RequestBody<"json", S.PairingClientId>, Answer<204, "empty", never>', 'RequestBody<"json", { clientId: string }>, Answer<204, "empty", never>', consumer],
    ['code query', 'shapes/PairingCodeQuery', 'code: string,', 'value: string,', consumer],
    ['client metadata answer', 'shapes/PairingClient', 'name: string,', 'label: string,', answers],
    ['callback approval answer', 'shapes/PairingCallback', 'token: string,', 'credential: string,', answers],
    ['code approval status', 'generated/routes', 'RequestBody<"json", S.PairingClientId>, Answer<204, "empty", never>', 'RequestBody<"json", S.PairingClientId>, Answer<200, "empty", never>', answers],
    ['delivery mode', 'shapes/PairingMode', '"callback" | "code"', '"callback" | "code" | "other"', consumer],
  ]) {
    await t.test(name, async () => {
      const path = join(root, `server/shared/api/${file}.ts`);
      const source = await readFile(path, 'utf8');
      if (name.endsWith('query') || name.endsWith('body')) {
        assert.equal(source.split(before).length - 1, 1, 'Mutate only the selected request');
      } else {
        assert.ok(source.includes(before));
      }
      await assert.rejects(checkRegistryTypes([fixture], new Map([
        [path, source.replaceAll(before, after)],
      ])), diagnostic);
    });
  }

  assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);
});
