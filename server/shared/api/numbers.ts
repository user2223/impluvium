// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { parseI64, parseU64 } from "./dec64.ts";

/** Wire integers are validated before arithmetic; derived totals may exceed u64. */
export function sumU64(values: Iterable<string>): bigint {
  let total = 0n;
  for (const value of values) total += parseU64(value);
  return total;
}

export function subtractU64(left: string, right: string): bigint {
  return parseU64(left) - parseU64(right);
}

export function sumI64(values: Iterable<string>): bigint {
  let total = 0n;
  for (const value of values) total += parseI64(value);
  return total;
}

export function subtractI64(left: string, right: string): bigint {
  return parseI64(left) - parseI64(right);
}

function integer(value: string | bigint): bigint {
  return typeof value === "bigint"
    ? value
    : value.startsWith("-")
      ? parseI64(value)
      : parseU64(value);
}

/** Intl formats bigint directly, including signed wire values and derived counts. */
export function formatCount(
  value: string | bigint,
  locales?: Intl.LocalesArgument,
): string {
  return new Intl.NumberFormat(locales).format(integer(value));
}

/** Convert only a checked, bounded display integer, never a wire count or size. */
export function displayNumber(value: bigint, min: bigint, max: bigint): number {
  const limit = BigInt(Number.MAX_SAFE_INTEGER);
  if (min > max || min < -limit || max > limit || value < min || value > max) {
    throw new RangeError("Display integer is outside its safe bounds");
  }
  return Number(value);
}

/** A rounded, clamped display percentage. Empty totals display zero. */
export function percentage(
  part: string | bigint,
  total: string | bigint,
  decimalPlaces = 2,
): number {
  if (
    !Number.isInteger(decimalPlaces) ||
    decimalPlaces < 0 ||
    decimalPlaces > 6
  ) {
    throw new RangeError("Percentage precision must be between zero and six");
  }
  const numerator = integer(part);
  const denominator = integer(total);
  if (denominator <= 0n || numerator <= 0n) return 0;
  if (numerator >= denominator) return 100;
  const scale = 10n ** BigInt(decimalPlaces);
  const rounded = (numerator * 100n * scale + denominator / 2n) / denominator;
  return displayNumber(rounded, 0n, 100n * scale) / Number(scale);
}

/** Binary units with two decimal places, rounded using integer arithmetic. */
export function formatByteSize(bytes: string | bigint): string {
  const value = integer(bytes);
  const sign = value < 0n ? "-" : "";
  const magnitude = value < 0n ? -value : value;
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] as const;
  let unit = 0;
  let divisor = 1n;
  while (magnitude >= divisor * 1024n && unit < units.length - 1) {
    divisor *= 1024n;
    unit++;
  }
  if (unit === 0) return `${sign}${magnitude} B`;
  const rounded = (magnitude * 100n + divisor / 2n) / divisor;
  return `${sign}${rounded / 100n}.${(rounded % 100n).toString().padStart(2, "0")} ${units[unit]}`;
}
