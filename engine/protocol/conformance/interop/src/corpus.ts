// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

export const data = new URL("../../../testdata/", import.meta.url);
export const index: { groups: { file: string; count: number; sha256: string }[]; assets: { file: string; sha256: string }[] } =
  JSON.parse(readFileSync(new URL("INDEX.json", data), "utf8"));

export function pinned(file: string): unknown {
  const entry = [...index.assets, ...index.groups].find((row) => row.file === file);
  assert.ok(entry, `missing corpus pin for ${file}`);
  const bytes = readFileSync(new URL(file, data));
  assert.equal(createHash("sha256").update(bytes).digest("hex"), entry.sha256, file);
  return JSON.parse(bytes.toString("utf8"));
}

export type Success = { accepted: true; view: string; wire: string; json: string; code?: string };
export type Failure = { accepted: false; reason: string; field: string };
export type Reply = Success | Failure;
export type CorpusCase = { id: string; operation: string; input: { message: string } };
export type CorpusRecord = {
  id: string;
  expected: { value: unknown } | { accepted: true } | { reason: string; field: string };
  result: Reply | { accepted: true };
};

type Fields = { name: string; type: string; repeated: boolean; map: boolean }[];
const schema = pinned("schema.json") as {
  messages: Record<string, { fields: Fields }>;
  enums: Record<string, Record<string, number>>;
};

function object(value: unknown): Record<string, unknown> {
  assert.ok(typeof value === "object" && value !== null && !Array.isArray(value));
  return value as Record<string, unknown>;
}

function rejectDuplicateJsonKeys(json: string): void {
  const scopes: (Set<string> | null)[] = [];
  const colon = /[\t\n\r ]*:/y;
  for (let i = 0; i < json.length; i += 1) {
    switch (json[i]) {
      case "{": scopes.push(new Set()); break;
      case "[": scopes.push(null); break;
      case "}":
      case "]": scopes.pop(); break;
      case '"': {
        const start = i;
        // Skip escaped quotes and delimiters inside strings.
        while (++i < json.length && json[i] !== '"') {
          if (json[i] === "\\") i += 1;
        }
        const keys = scopes.at(-1);
        colon.lastIndex = i + 1;
        if (keys && colon.test(json)) {
          // Resolve escapes in the key before the document parser can merge members.
          const key: string = JSON.parse(json.slice(start, i + 1));
          assert.ok(!keys.has(key), `duplicate JSON key ${JSON.stringify(key)}`);
          keys.add(key);
        }
        break;
      }
    }
  }
}

function parseProtoJson(json: string): unknown {
  rejectDuplicateJsonKeys(json);
  return JSON.parse(json, (_key: string, value: unknown, context?: { source: string }) => {
    // The schema has only integer numeric values. Check their original tokens
    // before a rounded JavaScript number can match a pinned value.
    if (typeof value === "number") {
      assert.ok(Number.isSafeInteger(value) && context?.source === String(value),
        "invalid integer token in ProtoJSON output");
    }
    return value;
  });
}

function timestamp(value: string): { seconds: string; nanos: number } {
  const match = /^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.(\d{3}(?:\d{3}){0,2}))?Z$/.exec(value);
  assert.ok(match && match[0] === value, `invalid Timestamp output: ${value}`);
  // Check the whole seconds against their calendar spelling to detect any
  // rollover. Parse the fraction separately to preserve every nanosecond.
  const whole = `${match[1]}Z`;
  const millis = Date.parse(whole);
  const seconds = millis / 1000;
  assert.ok(seconds >= -62_135_596_800 && seconds <= 253_402_300_799 &&
    new Date(millis).toISOString().slice(0, 19) === match[1], `invalid Timestamp output: ${value}`);
  return { seconds: String(seconds), nanos: Number((match[2] ?? "").padEnd(9, "0")) };
}

function text(value: unknown): string {
  assert.ok(typeof value === "string" && !/[\uD800-\uDFFF]/u.test(value), "expected a Unicode string");
  return value;
}

function integer(value: unknown, min: number, max: number): number {
  assert.ok(typeof value === "number" && Number.isInteger(value) && value >= min && value <= max,
    "expected an integer in range");
  return value;
}

function decimal(value: unknown, signed: boolean): string {
  assert.ok(typeof value === "string" && /^-?(0|[1-9][0-9]{0,19})$/.exec(value)?.[0] === value,
    "expected decimal integer text");
  const n = BigInt(value);
  const min = signed ? -(1n << 63n) : 0n;
  const max = (1n << (signed ? 63n : 64n)) - 1n;
  assert.ok(n >= min && n <= max && n.toString() === value, "expected canonical 64-bit integer text in range");
  return value;
}

function bytes(value: unknown, representation: "corpus" | "json"): string {
  const spelling = text(value);
  if (representation === "corpus") {
    assert.equal(/^(?:[0-9a-f]{2})*$/.exec(spelling)?.[0], spelling, "invalid corpus hex");
    return spelling;
  }
  // Producers emit standard padded Base64. The re-encoding checks the alphabet,
  // padding and pad bits before the permissive Node decoder can hide them.
  const decoded = Buffer.from(spelling, "base64");
  assert.equal(decoded.toString("base64"), spelling, "invalid Base64 output");
  return decoded.toString("hex");
}

function scalar(type: string, value: unknown, representation: "corpus" | "json"): unknown {
  if (Object.hasOwn(schema.messages, type)) return observation(type, value, representation);
  const enumeration = schema.enums[type];
  if (enumeration !== undefined) {
    if (representation === "json" && typeof value === "string") {
      assert.ok(Object.hasOwn(enumeration, value), `unknown enum spelling ${value}`);
      return enumeration[value];
    }
    if (representation === "corpus" && typeof value === "object" && value !== null) {
      assert.equal(typeof object(value).unknownName, "string");
      // The wire projection represents unknown enum names by the first unused
      // int32 value. The raw projection is also checked against the actual name.
      let sentinel = -2147483648;
      while (Object.values(enumeration).includes(sentinel)) sentinel += 1;
      return sentinel;
    }
    const number = integer(value, -0x80000000, 0x7fffffff);
    if (representation === "json") {
      assert.ok(!Object.values(enumeration).includes(number), "known enum output must use its name");
    }
    return number;
  }
  switch (type) {
    case "bytes": return bytes(value, representation);
    case "string": return text(value);
    case "bool":
      assert.ok(typeof value === "boolean", "expected a boolean");
      return value;
    case "uint32": return integer(value, 0, 0xffffffff);
    case "int32": return integer(value, -0x80000000, 0x7fffffff);
    case "uint64": return decimal(value, false);
    case "int64": return decimal(value, true);
    default: assert.fail(`unsupported corpus field type: ${type}`);
  }
}

function defaultScalar(type: string): string | boolean | number {
  if (type === "bytes" || type === "string") return "";
  if (type === "uint64" || type === "int64") return "0";
  return type === "bool" ? false : 0;
}

function observation(message: string, value: unknown, representation: "corpus" | "json"): unknown {
  if (message === "Timestamp" && representation === "json") {
    assert.ok(typeof value === "string");
    return timestamp(value);
  }
  const fields = schema.messages[message]?.fields;
  assert.ok(fields, `missing corpus schema for ${message}`);
  const input = object(value);
  const keys = new Set(Object.keys(input));
  const output: Record<string, unknown> = {};
  for (const field of fields) {
    const key = representation === "corpus" ? field.name : field.name.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());
    const present = keys.delete(key);
    const fieldValue = input[key];
    if (field.map) {
      const entries = representation === "corpus" ? fieldValue : present ? Object.entries(object(fieldValue)) : [];
      assert.ok(Array.isArray(entries), `${message}.${key}`);
      const values = Object.fromEntries(entries.map((entry: unknown): [string, string] => {
        assert.ok(Array.isArray(entry) && entry.length === 2, `${message}.${key}`);
        return [text(entry[0]), text(entry[1])];
      }));
      assert.equal(Object.keys(values).length, entries.length, `duplicate map key in ${message}.${key}`);
      output[field.name] = values;
    } else if (field.repeated) {
      const entries = present ? fieldValue : [];
      assert.ok(Array.isArray(entries), `${message}.${key}`);
      output[field.name] = entries.map((entry: unknown) => scalar(field.type, entry, representation));
    } else if (present) {
      output[field.name] = scalar(field.type, fieldValue, representation);
    } else if (!Object.hasOwn(schema.messages, field.type)) {
      output[field.name] = defaultScalar(field.type);
    }
  }
  assert.deepEqual([...keys], [], `${message} has unaccounted output fields`);
  return output;
}

export function checkCorpusCase(
  fixture: CorpusCase,
  record: CorpusRecord,
  decodeTs: (message: string, view: string) => string,
): void {
  const { id, input: { message } } = fixture;
  const { expected, result } = record;
  assert.equal(record.id, id);
  if ("reason" in expected) {
    assert.deepEqual(result, { accepted: false, ...expected }, id);
    return;
  }
  if (fixture.operation.endsWith("precheck")) {
    assert.deepEqual(expected, { accepted: true }, id);
    assert.deepEqual(result, { accepted: true }, id);
    return;
  }
  assert.ok("value" in expected, id);
  assert.ok(result.accepted && "json" in result, `${id}: expected a decoded Rust result`);
  const fixed = observation(message, expected.value, "corpus");
  assert.deepEqual(observation(message, parseProtoJson(result.json), "json"), fixed, `${id} (Rust)`);
  assert.deepEqual(observation(message, parseProtoJson(decodeTs(message, result.view)), "json"), fixed, `${id} (TS)`);
}
