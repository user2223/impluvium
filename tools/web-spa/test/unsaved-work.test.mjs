// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { mayLoseWork, useUnsavedWork } from '../../../server/composables/unsaved-work.ts';

/** A page with its guard. What it asks is recorded, and `agrees` answers. */
function browser(t) {
  const state = { asked: [], agrees: false, user: { value: { id: 'ada' } }, window: new EventTarget() };
  state.window.confirm = (question) => {
    state.asked.push(question);
    return state.agrees;
  };
  const page = {};
  for (const [name, value] of Object.entries({
    window: state.window,
    useUser: () => state.user,
    onBeforeRouteLeave: (guard) => { page.leave = guard; },
    onMounted: (run) => { page.mount = run; },
    onUnmounted: (run) => { page.unmount = run; },
  })) {
    Object.defineProperty(globalThis, name, { configurable: true, value });
    t.after(() => delete globalThis[name]);
  }
  const visit = (question, isUnsaved) => {
    useUnsavedWork({ isUnsaved, question });
    return { ...page };
  };
  const unload = () => !state.window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
  return { state, visit, unload };
}

test('unsaved work is asked about before the page goes and before signing out', (t) => {
  const { state, visit, unload } = browser(t);
  assert.equal(mayLoseWork(), true, 'no page has any');
  let unsaved = false;
  const page = visit('Leave?', () => unsaved);
  page.mount();
  assert.deepEqual([page.leave(), mayLoseWork(), unload()], [true, true, false]);
  assert.deepEqual(state.asked, []);

  unsaved = true;
  assert.deepEqual([page.leave(), mayLoseWork(), unload()], [false, false, true]);
  state.agrees = true;
  assert.deepEqual([page.leave(), mayLoseWork()], [true, true]);
  assert.deepEqual(state.asked, ['Leave?', 'Leave?', 'Leave?', 'Leave?']);

  // Signing out has asked already, and an ended session cannot save any more.
  state.user.value = null;
  assert.equal(page.leave(), true);
  assert.equal(state.asked.length, 4);
});

test('a page that is gone asks nothing, and the next one keeps its own question', (t) => {
  const { state, visit, unload } = browser(t);
  const first = visit('First?', () => true);
  first.mount();
  const second = visit('Second?', () => true);
  second.mount();
  first.unmount();
  assert.equal(mayLoseWork(), false);
  assert.deepEqual(state.asked, ['Second?']);
  second.unmount();
  assert.deepEqual([mayLoseWork(), unload()], [true, false]);
  assert.deepEqual(state.asked, ['Second?']);
});
