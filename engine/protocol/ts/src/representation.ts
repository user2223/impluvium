// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

/** Convert an unsigned 64-bit value to its lossless decimal representation. */
export function uint64ToDecimal(value: bigint): string {
  if (typeof value !== "bigint") {
    throw new TypeError("Expected a bigint");
  }
  if (value < 0n || value > 0xffff_ffff_ffff_ffffn) {
    throw new RangeError("Value is outside uint64");
  }
  return value.toString(10);
}

/** Read canonical unsigned decimal text without passing through Number. */
export function uint64FromDecimal(value: string): bigint {
  if (/^(0|[1-9][0-9]{0,19})$/.exec(value)?.[0] !== value) {
    throw new TypeError("Expected canonical uint64 decimal text");
  }
  const result = BigInt(value);
  uint64ToDecimal(result);
  return result;
}

/** Refuse precision loss when a consumer explicitly needs a JS number. */
export function uint64ToSafeNumber(value: bigint): number {
  uint64ToDecimal(value);
  if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new RangeError("Value is not a safe JavaScript integer");
  }
  return Number(value);
}

/** Hex is for diagnostics and explicitly separate DTOs, never ProtoJSON bytes. */
export function bytesToHex(value: Uint8Array): string {
  return Array.from(value, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function bytesFromHex(value: string): Uint8Array {
  if (/^(?:[0-9a-f]{2})*$/.exec(value)?.[0] !== value) {
    throw new TypeError("Expected lowercase, even-length hex text");
  }
  return Uint8Array.from({ length: value.length / 2 }, (_, index) =>
    Number.parseInt(value.slice(index * 2, index * 2 + 2), 16));
}
