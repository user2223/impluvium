// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { COVER_LIMIT, fitted, shrinkPicture, WIDE_LIMIT } from '../../../server/utils/shrink-picture.ts';

test('a picture fits with its proportions and never grows', () => {
  for (const [width, height, limit, expected] of [
    [600, 900, COVER_LIMIT, [600, 900]],
    [300, 450, COVER_LIMIT, [300, 450]],
    [1200, 1800, COVER_LIMIT, [600, 900]],
    [4000, 3000, COVER_LIMIT, [600, 450]],
    [1000, 9000, COVER_LIMIT, [100, 900]],
    [100_000, 1, COVER_LIMIT, [600, 1]],
    [3840, 2160, WIDE_LIMIT, [1920, 1080]],
    [2000, 3000, WIDE_LIMIT, [720, 1080]],
  ]) {
    const { width: across, height: down } = fitted({ width, height }, limit);
    assert.deepEqual([across, down], expected, `${width} x ${height}`);
  }
});

/** Stands in for the browser. The picture has a size, and drawing gives a JPEG of the given bytes. */
function pretend(t, { width, height, bytes }) {
  const drawn = [];
  let closed = 0;
  const context = {
    fillRect() {},
    drawImage: (_, ...where) => drawn.push(where),
  };
  const canvas = {
    getContext: () => context,
    toBlob: (done, type, quality) => {
      assert.deepEqual([type, quality], ['image/jpeg', 0.82]);
      done(bytes === null ? null : new Blob([new Uint8Array(bytes)], { type }));
    },
  };
  for (const [name, value] of Object.entries({
    createImageBitmap: async () => ({ width, height, close: () => closed++ }),
    document: { createElement: () => canvas },
  })) {
    Object.defineProperty(globalThis, name, { configurable: true, value });
    t.after(() => delete globalThis[name]);
  }
  return { drawn, closed: () => closed };
}

test('only a picture that is too large is drawn again', async (t) => {
  const picture = (bytes) => new Blob([new Uint8Array(bytes)], { type: 'image/png' });
  const small = pretend(t, { width: 600, height: 900, bytes: 1 });
  const kept = picture(COVER_LIMIT.bytes);
  assert.equal(await shrinkPicture(kept, COVER_LIMIT), kept);
  assert.deepEqual(small.drawn, []);

  const smaller = await shrinkPicture(picture(COVER_LIMIT.bytes + 1), COVER_LIMIT);
  assert.deepEqual([smaller.type, smaller.size], ['image/jpeg', 1]);
  assert.deepEqual(small.drawn, [[0, 0, 600, 900]]);
  assert.equal(small.closed(), 2);

  // It has the right size already, and drawing it again would only add bytes.
  pretend(t, { width: 600, height: 900, bytes: COVER_LIMIT.bytes + 2 });
  const dense = picture(COVER_LIMIT.bytes + 1);
  assert.equal(await shrinkPicture(dense, COVER_LIMIT), dense);

  const large = pretend(t, { width: 1200, height: 1800, bytes: 9 });
  assert.equal((await shrinkPicture(picture(1), COVER_LIMIT)).type, 'image/jpeg');
  assert.deepEqual(large.drawn, [[0, 0, 600, 900]]);

  const broken = pretend(t, { width: 1200, height: 1800, bytes: null });
  await assert.rejects(shrinkPicture(picture(1), COVER_LIMIT), /could not be written/);
  assert.equal(broken.closed(), 1);
});
