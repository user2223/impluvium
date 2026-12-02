import assert from 'node:assert/strict';
import test from 'node:test';
import { createRegistryTransport } from '../../../server/composables/browser-transport.ts';

test('request URLs reject every C0 control and DEL before dispatch', async () => {
  const calls = [];
  const transport = createRegistryTransport(async (url) => {
    calls.push(url);
    return 'accepted';
  });
  for (const code of [...Array.from({ length: 32 }, (_, index) => index), 0x7f]) {
    const character = String.fromCharCode(code);
    for (const url of [`/api/v1/a${character}b`, `/api/v1?q=a${character}b`]) {
      await assert.rejects(transport(url), /current origin/, `U+${code.toString(16)} must be rejected`);
    }
  }
  await assert.rejects(transport('/api/v1/a\\b'), /current origin/);
  assert.deepEqual(calls, []);
  for (const character of [' ', '~', '\u0080', 'ä', '😀']) {
    const url = `/api/v1/a${character}b`;
    assert.equal(await transport(url), 'accepted');
    assert.equal(calls.at(-1), url);
  }
});
