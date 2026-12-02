// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkRegistryTypes } from '../check-registry-types.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const fixture = fileURLToPath(new URL('./fixtures/socket-consumer-types.mts', import.meta.url));

test('the strict registry program checks the socket consumers and snapshot fixture', async () => {
  assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);
});

for (const [name, path, before, after, consumer] of [
  ['notification socket path', 'generated/sockets.ts',
    '/api/v1/notifications/ws', '/api/v1/notifications/stream', /composables\/notifications\.ts/],
  ['notification JSON frame', 'generated/sockets.ts',
    'SocketMessages<S.SocketUnauthenticated, S.Notification>',
    'SocketMessages<S.SocketUnauthenticated, S.SystemData>', /composables\/notifications\.ts/],
  ['notification snapshot body', 'generated/routes.ts',
    'Exclude<S.NotificationList, undefined>', 'Exclude<S.SystemData, undefined>', /composables\/notifications\.ts/],
  ['RAM byte wire type', 'shapes/RamBytes.ts',
    'RamBytes = number', 'RamBytes = string', /composables\/admin-home\.ts/],
]) {
  test(`${name} changes fail the typed consumer and restoration passes`, async () => {
    const file = join(root, 'server/shared/api', path);
    const source = await readFile(file, 'utf8');
    assert.ok(source.includes(before));
    const mutated = new Map([[file, source.replaceAll(before, after)]]);
    await assert.rejects(checkRegistryTypes([fixture], mutated), consumer);
    assert.match(await checkRegistryTypes([fixture]), /Strict registry check passed/);
  });
}
