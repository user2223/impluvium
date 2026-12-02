// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import assert from "node:assert/strict";
import test from "node:test";
import {
  uint64FromDecimal, uint64ToDecimal, uint64ToSafeNumber, bytesFromHex, bytesToHex,
} from "../src/representation.ts";

test("uint64 decimal conversions preserve boundaries and unsafe integers", () => {
  for (const value of [0n, 1n, 9007199254740991n, 9007199254740993n, 18446744073709551615n]) {
    assert.equal(uint64FromDecimal(uint64ToDecimal(value)), value);
  }
  for (const value of ["", "01", "-1", "+1", "1.0", "1e3", " 1", "1\n", "18446744073709551616"]) {
    assert.throws(() => uint64FromDecimal(value));
  }
  for (const value of [-1n, 18446744073709551616n]) {
    assert.throws(() => uint64ToDecimal(value), RangeError);
  }
});

test("conversion to Number explicitly rejects loss of precision", () => {
  assert.equal(uint64ToSafeNumber(9007199254740991n), Number.MAX_SAFE_INTEGER);
  assert.equal(uint64ToSafeNumber(0n), 0);
  assert.throws(() => uint64ToSafeNumber(9007199254740992n), RangeError);
  assert.throws(() => uint64ToSafeNumber(-1n), RangeError);
});

test("JavaScript callers must supply a bigint for uint64 output conversions", () => {
  for (const value of [NaN, 1.5, 1, Infinity, "1", null, undefined]) {
    assert.throws(() => uint64ToDecimal(value), TypeError);
    assert.throws(() => uint64ToSafeNumber(value), TypeError);
  }
});

test("hex helpers preserve empty bytes and every byte value", () => {
  const all = Uint8Array.from({ length: 256 }, (_, index) => index);
  for (const value of [new Uint8Array(), all]) {
    assert.deepEqual(bytesFromHex(bytesToHex(value)), value);
  }
  for (const value of ["a", "AA", "gg", "0x00", "00\n"]) {
    assert.throws(() => bytesFromHex(value), TypeError);
  }
});
