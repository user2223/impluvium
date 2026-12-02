// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import assert from "node:assert/strict";
import test from "node:test";
import { checkCorpusCase, pinned } from "../src/corpus.ts";

function pinnedCase(file, id) {
  const shard = pinned(file);
  const fixture = shard.cases.find((entry) => entry.id === id);
  assert.ok(fixture, id);
  const expected = fixture.expected.$value === undefined ? fixture.expected : shard.values[fixture.expected.$value];
  return { fixture, expected };
}

function record({ fixture, expected }, json) {
  return { id: fixture.id, expected, result: { accepted: true, view: "", wire: "", json } };
}

function assertInvalidOutput(vector, valid, invalid, reason) {
  checkCorpusCase(vector.fixture, record(vector, valid), () => valid);
  assert.throws(() => checkCorpusCase(vector.fixture, record(vector, invalid), () => valid), reason, "Rust output");
  assert.throws(() => checkCorpusCase(vector.fixture, record(vector, valid), () => invalid), reason, "TS output");
}

const packed = pinnedCase("profile-009.json", "binary.scalar.packed-mixed");
const protoJson = '{"manifestFormats":[1,2,3,4]}';

test("an accepted scan cannot be counted as a skipped rejection", () => {
  const rejected = { accepted: false, reason: "malformed_wire", field: "" };
  assert.throws(() => checkCorpusCase(packed.fixture, { ...record(packed, protoJson), result: rejected }, () => {
    assert.fail("TS decoder was called after a rejection");
  }), /expected a decoded Rust result/);
});

test("each runtime must preserve the pinned repeated values in wire order", () => {
  const valid = record(packed, protoJson);
  checkCorpusCase(packed.fixture, valid, () => protoJson);
  assert.throws(() => checkCorpusCase(packed.fixture, record(packed, "{}"), () => "{}"), /\(Rust\)/);
  assert.throws(() => checkCorpusCase(packed.fixture, valid, () => '{"manifestFormats":[4,3,2,1]}'), /\(TS\)/);
});

test("serializer output cannot hide earlier values behind duplicate JSON keys", () => {
  for (const discarded of ["99", "1.0000000000000000001"]) {
    const duplicate = `{"manifestFormats":[${discarded}],"manifestFormats":[1,2,3,4]}`;
    assertInvalidOutput(packed, protoJson, duplicate, /duplicate JSON key/);
  }

  const games = [{ name: 'quoted "name": { }' }, { name: "second" }];
  const list = {
    fixture: { id: "nested-games", operation: "scan-binary", input: { message: "ListLibraryResponse" } },
    expected: { value: { games } },
  };
  const valid = JSON.stringify({ games });
  const escaped = valid.replace('"name":', String.raw`"na\u006de":"discarded","name":`);
  assertInvalidOutput(list, valid, escaped, /duplicate JSON key/);
});

test("Timestamp output must represent a real UTC calendar instant at protobuf precision", () => {
  const epoch = pinnedCase("profile-006.json", "binary.timestamp.default");
  for (const spelling of ["1969-12-31T24:00:00Z", "1970-01-01T00:00:00.0Z", "1970-01-01T00:00:00Z\n",
    "1970-02-30T00:00:00Z", "0000-01-01T00:00:00Z", "1970-01-01T00:00:60Z",
    "1970-01-01T00:00:00.0000000001Z", "1970-01-01T01:00:00+01:00"]) {
    assertInvalidOutput(epoch, '"1970-01-01T00:00:00Z"', JSON.stringify(spelling), /invalid Timestamp output/);
  }
  for (const [spelling, seconds, nanos] of [
    ["0001-01-01T00:00:00Z", "-62135596800", 0],
    ["2020-02-29T00:00:00.123Z", "1582934400", 123000000],
    ["1969-12-31T23:59:59.000001Z", "-1", 1000],
    ["9999-12-31T23:59:59.999999999Z", "253402300799", 999999999],
  ]) {
    const vector = { ...epoch, expected: { value: { seconds, nanos } } };
    const json = JSON.stringify(spelling);
    checkCorpusCase(vector.fixture, record(vector, json), () => json);
  }
});

test("bytes output must use standard padded Base64", () => {
  const empty = pinnedCase("profile-000.json", "binary.releasedescriptor.default");
  for (const spelling of ["%%%", "\n", "=", "A"]) {
    assertInvalidOutput(empty, '{"manifestId":""}', JSON.stringify({ manifestId: spelling }), /invalid Base64 output/);
  }
  const nonempty = { ...empty, expected: { value: { ...empty.expected.value, manifest_id: "fb" } } };
  for (const spelling of ["+w", "-w==", "+w=", "+w===", "+x==", "+w==\n"]) {
    assertInvalidOutput(nonempty, '{"manifestId":"+w=="}', JSON.stringify({ manifestId: spelling }), /invalid Base64 output/);
  }
});

test("integer tokens cannot round to a pinned value", () => {
  for (const spelling of ["1.0000000000000000001", "1e0", "1.0"]) {
    assertInvalidOutput(packed, protoJson, `{"manifestFormats":[${spelling},2,3,4]}`, /invalid integer token/);
  }
  assertInvalidOutput(packed, protoJson, '{"manifestFormats":[4294967296,2,3,4]}', /integer in range/);
});

test("ProtoJSON scalars and map entries must match their declared types", () => {
  const empty = pinnedCase("profile-000.json", "binary.releasedescriptor.default");
  for (const json of ['{"revision":0}', '{"revision":"00"}', '{"revision":"-0"}',
    '{"revision":"18446744073709551616"}']) {
    assertInvalidOutput(empty, "{}", json, /decimal integer text|64-bit integer text in range/);
  }
  assertInvalidOutput(empty, "{}", '{"kind":2147483648}', /integer in range/);
  assertInvalidOutput(empty, "{}", '{"kind":"UNKNOWN"}', /unknown enum spelling/);
  const game = { ...empty, expected: { value: { ...empty.expected.value, kind: 1 } } };
  assertInvalidOutput(game, '{"kind":"RELEASE_KIND_GAME"}', '{"kind":1}', /known enum output must use its name/);
  assertInvalidOutput(empty, "{}", '{"displayName":""}', /unaccounted output fields/);
  assertInvalidOutput(empty, "{}", '{"gameId":"\\ud800"}', /expected a Unicode string/);

  const command = { fixture: { id: "command-map", operation: "scan-binary", input: { message: "Command" } },
    expected: { value: { env: [["TITLE", "🎮"]] } } };
  assertInvalidOutput(command, '{"env":{"TITLE":"🎮"}}', '{"env":{"TITLE":0}}', /expected a Unicode string/);
  const connected = { fixture: { id: "connected-boolean", operation: "scan-binary", input: { message: "Connected" } },
    expected: { value: { resumed: false } } };
  assertInvalidOutput(connected, "{}", '{"resumed":0}', /expected a boolean/);
});
