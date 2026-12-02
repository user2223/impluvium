import assert from 'node:assert/strict';
import test from 'node:test';
import { loadRegistryWrapper } from '../../web-api/test/wrapper.mjs';

test('the registry deadline aborts a hanging response body and leaves no timer', async () => {
  const { $registryFetch } = await loadRegistryWrapper();
  const { fetch, setTimeout, clearTimeout } = globalThis;
  const timers = new Map();
  let id = 0;
  globalThis.setTimeout = (callback, delay) => {
    const key = ++id;
    timers.set(key, { callback, delay });
    return key;
  };
  globalThis.clearTimeout = (key) => { timers.delete(key); };
  let signal;
  let dispatches = 0;
  let startRead;
  const reading = new Promise((resolve) => { startRead = resolve; });
  globalThis.fetch = async (_url, options) => {
    dispatches++;
    signal = options.signal;
    return {
      status: 200,
      headers: new Headers({ 'Content-Type': 'application/json' }),
      json() {
        startRead();
        return new Promise((_, reject) => {
          signal.addEventListener('abort', () => reject(signal.reason), { once: true });
        });
      },
    };
  };
  try {
    const failure = assert.rejects($registryFetch('GET /api/v1', { timeout: 15000 }), { name: 'TimeoutError' });
    await reading;
    assert.equal(dispatches, 1);
    assert.equal(signal.aborted, false);
    assert.equal(timers.size, 1);
    const [timer] = timers.values();
    assert.equal(timer.delay, 15000);
    timer.callback();
    await failure;
    assert.equal(signal.aborted, true);
    assert.equal(dispatches, 1);
    assert.equal(timers.size, 0);
  } finally {
    Object.assign(globalThis, { fetch, setTimeout, clearTimeout });
  }
});
