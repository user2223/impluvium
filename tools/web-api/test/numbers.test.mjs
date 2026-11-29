// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { displayNumber, formatByteSize, formatCount, percentage, subtractI64, subtractU64, sumI64, sumU64 } from '../../../server/shared/api/numbers.ts';
import { formatBytes } from '../../../server/utils/format-bytes.ts';

test('counts format signed and unsigned wire boundaries without converting to number', () => {
  assert.equal(formatCount('18446744073709551615', 'en-US'), '18,446,744,073,709,551,615');
  assert.equal(formatCount('9007199254740993', 'en-US'), '9,007,199,254,740,993');
  assert.equal(formatCount('-9223372036854775808', 'en-US'), '-9,223,372,036,854,775,808');
  assert.equal(formatCount('0', 'en-US'), '0');
  assert.throws(() => formatCount('01'), TypeError);
  assert.throws(() => formatCount('18446744073709551616'), RangeError);
});

test('count totals and byte differences retain low bits and may exceed a wire integer', () => {
  assert.equal(sumU64(['18446744073709551615', '9007199254740993']), 18455751272964292608n);
  assert.equal(sumU64([]), 0n);
  assert.equal(subtractU64('9007199254740993', '9007199254740992'), 1n);
  assert.equal(subtractU64('0', '1'), -1n);
  assert.equal(sumI64(['-9223372036854775808', '-1']), -9223372036854775809n);
  assert.equal(sumI64([]), 0n);
  assert.equal(subtractI64('-9223372036854775808', '9223372036854775807'), -18446744073709551615n);
  assert.throws(() => sumI64(['9223372036854775808']), RangeError);
  assert.throws(() => sumU64(['-1']), TypeError);
});

test('byte formatting rounds with bigint through both public helpers', () => {
  for (const [input, expected] of [
    ['0', '0 B'], ['1023', '1023 B'], ['1024', '1.00 KiB'], ['1030', '1.01 KiB'],
    ['1048576', '1.00 MiB'], ['9007199254740993', '8.00 PiB'],
    ['18446744073709551615', '16.00 EiB'], ['-9223372036854775808', '-8.00 EiB'],
  ]) {
    assert.equal(formatByteSize(input), expected);
    assert.equal(formatBytes(input), expected);
    assert.equal(formatBytes(BigInt(input)), expected);
  }
  assert.equal(formatBytes(1030), '1.01 KiB');
  assert.equal(formatBytes(0.5), '0.5 B');
  assert.equal(formatBytes(1024 ** 4), '1.00 TiB');
});

test('percentages use exact ratios before bounded display conversion', () => {
  assert.equal(percentage('9007199254740993', '18446744073709551615', 6), 0.048828);
  assert.equal(percentage(1n, 3n), 33.33);
  assert.equal(percentage(2n, 3n), 66.67);
  assert.equal(percentage(1n, 0n), 0);
  assert.equal(percentage(0n, 1n), 0);
  assert.equal(percentage(-1n, 10n), 0);
  assert.equal(percentage(11n, 10n), 100);
  assert.throws(() => percentage(1n, 2n, 7), RangeError);
  assert.throws(() => percentage('1e3', '2000'), TypeError);
  assert.equal(displayNumber(100n, 0n, 100n), 100);
  assert.throws(() => displayNumber(101n, 0n, 100n), RangeError);
  assert.throws(() => displayNumber(9007199254740993n, 0n, 18446744073709551615n), RangeError);
});
