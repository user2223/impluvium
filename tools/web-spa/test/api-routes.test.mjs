import assert from 'node:assert/strict';
import test from 'node:test';
import { matchesApiRoute } from '../../../server/server/utils/spa-routes.ts';
import { readNitroInventory } from '../../web-api/nitro-inventory.mjs';
import { rootDirectory as root } from '../../web-api/files.mjs';

test('API misses stay errors and encoded API parameters remain owned by Nitro', () => {
  for (const path of ['/api', '/api/v1/unknown-handler']) assert.equal(matchesApiRoute(path, 'GET'), false);
  assert.equal(matchesApiRoute('/api/v1/object/a%2Fb%20c', 'GET'), true);
  assert.equal(matchesApiRoute('/api/v1/user', 'HEAD'), true);
  assert.equal(matchesApiRoute('/api/v1/user', 'DELETE'), false);
  assert.equal(matchesApiRoute('/api/v1/task', 'GET'), true);
  assert.equal(matchesApiRoute('/api/v1/auth/oidc/callback', 'GET'), true);
});

test('the SPA gate retains every Nitro API handler, including classified routes and sockets', async () => {
  const { handlers } = await readNitroInventory(root);
  for (const route of handlers.filter(({ path }) => path.startsWith('/api/'))) {
    const path = route.path.replace(/\{\w+\}/g, 'sample%2Fid');
    const method = route.method === '*' ? 'POST' : route.method;
    assert.ok(matchesApiRoute(path, method), method + ' ' + path);
  }
  assert.ok(matchesApiRoute('/api/v1/user/superlevel', 'GET'));
  assert.ok(!matchesApiRoute('/api/v1/user/superlevel', 'PROPFIND'));
  assert.ok(matchesApiRoute('/api/v1/client/auth/code/ws', 'GET'));
  assert.ok(matchesApiRoute('/api/v1/client/saves/game/slot/push', 'POST'));
  assert.ok(!matchesApiRoute('/api/v1/client/saves/game/slot/push', 'GET'));
  assert.ok(!matchesApiRoute('/api/v1/client/saves/game//push', 'POST'));
  assert.ok(!matchesApiRoute('/api/v1/client/unknown', 'GET'));
});

test('HEAD honors registry flags and Nitro HEAD handlers without falling through socket paths', async () => {
  const { handlers } = await readNitroInventory(root);
  const getOnly = ['/api/v1/client/auth', ...handlers.filter(({ kind }) => kind === 'websocket').map(({ path }) => path)];
  assert.equal(getOnly.length, 5);
  for (const path of getOnly) {
    assert.equal(matchesApiRoute(path, 'GET'), true, path);
    assert.equal(matchesApiRoute(path, 'HEAD'), false, path);
    assert.equal(matchesApiRoute(path + '/', 'HEAD'), false, path);
  }
  assert.equal(matchesApiRoute('/api/v1/notifications/sample', 'HEAD'), true);
  assert.equal(matchesApiRoute('/api/v1/object/sample', 'HEAD'), true);
  assert.equal(matchesApiRoute('/api/v1/client/game/sample', 'HEAD'), true);
});
