import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

const server = new URL('../../../server/', import.meta.url);
const sessionModule = new URL('composables/session-context.ts', server);
const { advanceSessionContext, confirmSessionContext, reportUnauthenticated } = await import(sessionModule);

const ada = { id: 'ada', admin: true };
const bob = { id: 'bob', admin: false };

/** Loads the watch with a browser that only records what happens. */
async function fixture(run) {
  const source = await readFile(new URL('composables/session-watch.ts', server), 'utf8');
  const request = 'data:text/javascript,export const $registryFetch = (...args) => globalThis.watchFetch(...args);';
  const code = `${stripTypeScriptTypes(source)
    .replace('"./session-context"', JSON.stringify(sessionModule.href))
    .replace('"../utils/coalesce.ts"', JSON.stringify(new URL('utils/coalesce.ts', server).href))
    .replace('"./request"', JSON.stringify(request))}\n// ${Math.random()}`;
  const state = { answer: null, requests: 0, went: [], route: '/admin/users?page=2', channels: [], user: { value: ada } };
  const document = new EventTarget();
  document.visibilityState = 'visible';
  class Channel extends EventTarget {
    constructor(name) {
      super();
      this.name = name;
      state.channels.push(this);
    }
    postMessage() {
      for (const channel of state.channels) if (channel !== this) channel.dispatchEvent(new Event('message'));
    }
    close() { state.channels.splice(state.channels.indexOf(this), 1); }
  }
  const globals = {
    document,
    BroadcastChannel: Channel,
    window: { location: { origin: 'https://app.example.test', assign: (path) => state.went.push(['load', path]), reload: () => state.went.push(['reload']) } },
    watchFetch: async (key) => {
      assert.equal(key, 'GET /api/v1/user');
      state.requests++;
      if (state.answer instanceof Error) throw state.answer;
      return { body: state.answer };
    },
    useRouter: () => ({
      get currentRoute() {
        return { value: { fullPath: state.route, query: Object.fromEntries(new URL(state.route, 'http://x').searchParams) } };
      },
      push: async (target) => { state.went.push(['page', target.path, target.query.redirect]); },
    }),
    useUser: () => state.user,
    useNuxtApp: () => ({ runWithContext: (callback) => callback() }),
  };
  const originals = Object.keys(globals).map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)]);
  for (const [name, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
  try {
    const watch = await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`);
    await run({ ...watch, state, document });
  } finally {
    advanceSessionContext();
    for (const [name, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  }
}

function show(state, account) {
  confirmSessionContext(account);
  state.user.value = account;
}

test('a window changes only when somebody else is signed in, or nobody', async () => {
  await fixture(async ({ checkSession, state }) => {
    show(state, ada);
    for (const unchanged of [ada, new Error('no answer')]) {
      state.answer = unchanged;
      await checkSession();
      assert.deepEqual(state.went, []);
      assert.equal(state.user.value, ada);
    }
    for (const other of [bob, { ...ada, admin: false }]) {
      state.answer = other;
      await checkSession();
      assert.deepEqual(state.went.splice(0), [['reload']]);
    }
    state.answer = null;
    await checkSession();
    assert.deepEqual(state.went.splice(0), [['page', '/auth/signin', '/admin/users?page=2']]);
    assert.equal(state.user.value, null);

    // The sign-in page stays, and goes on to its destination after a sign-in elsewhere.
    state.route = '/auth/signin?redirect=/library';
    await checkSession();
    assert.deepEqual(state.went, []);
    state.answer = ada;
    for (const [redirect, expected] of [['/library?page=2#top', '/library?page=2#top'], ['//evil.example', '/'], ['/\t/evil.example', '/'], ['/\\evil.example', '/'], ['https://evil.example', '/'], ['//', '/']]) {
      state.route = `/auth/signin?redirect=${encodeURIComponent(redirect)}`;
      await checkSession();
      assert.deepEqual(state.went.splice(0), [['load', expected]]);
    }

    // While this window signs in itself, the old cookie says nothing.
    state.user.value = undefined;
    const { requests } = state;
    await checkSession();
    assert.equal(state.requests, requests);
  });
});

test('an answer that comes after a sign-in in the same window is ignored', async () => {
  await fixture(async ({ checkSession, state }) => {
    show(state, ada);
    state.answer = null;
    const check = checkSession();
    advanceSessionContext();
    show(state, bob);
    await check;
    assert.deepEqual(state.went, []);
    assert.equal(state.user.value, bob);
  });
});

test('a change during a check leads to another one', async () => {
  await fixture(async ({ checkSession, state }) => {
    show(state, ada);
    state.answer = ada;
    const check = checkSession();
    // The first answer is on its way when the other window signs out.
    checkSession();
    queueMicrotask(() => { state.answer = null; });
    await check;
    assert.equal(state.requests, 2);
    assert.equal(state.user.value, null);
  });
});

test('other windows, a visible tab and a refused request start a check', async () => {
  await fixture(async ({ startSessionWatch, announceSessionChange, checkSession, state, document }) => {
    show(state, ada);
    state.answer = ada;
    const stop = startSessionWatch();
    const other = new BroadcastChannel('impluvium-session');
    for (const start of [
      () => other.postMessage('changed'),
      () => document.dispatchEvent(new Event('visibilitychange')),
      reportUnauthenticated,
    ]) {
      const before = state.requests;
      start();
      assert.equal(state.requests, before + 1);
      await checkSession();
    }
    let heard = 0;
    other.addEventListener('message', () => { heard++; });
    announceSessionChange();
    assert.equal(heard, 1);
    document.visibilityState = 'hidden';
    const before = state.requests;
    document.dispatchEvent(new Event('visibilitychange'));
    stop();
    document.visibilityState = 'visible';
    document.dispatchEvent(new Event('visibilitychange'));
    other.postMessage('changed');
    announceSessionChange();
    reportUnauthenticated();
    assert.equal(state.requests, before);
    assert.deepEqual([heard, state.channels], [1, [other]]);
  });
});
