// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { checkRegistryTypes } from '../check-registry-types.mjs';

test('the strict registry program accepts the wrapper and rejects a deliberate type error', async () => {
  assert.match(await checkRegistryTypes(), /all 3 wrapper modules/);
  const fixture = join(dirname(fileURLToPath(import.meta.url)), 'fixtures/registry-type-error.ts');
  await assert.rejects(checkRegistryTypes([fixture]), /registry-type-error.ts/);
});
