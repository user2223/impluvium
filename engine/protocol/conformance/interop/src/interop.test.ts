// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import test from "node:test";
import {
  create, fromBinary as protobufFromBinary, fromJsonString as protobufFromJsonString, toBinary, toJsonString,
} from "@bufbuild/protobuf";
import type { DescMessage, JsonValue, Message } from "@bufbuild/protobuf";
import { TimestampSchema } from "@bufbuild/protobuf/wkt";
import * as protocol from "impluvium-protocol";
import { checkCorpusCase, index, pinned } from "./corpus.js";
import type { CorpusCase, CorpusRecord, Failure, Reply, Success } from "./corpus.js";

const root = fileURLToPath(new URL("../../../../../", import.meta.url));
const peerPath: string = JSON.parse(readFileSync(new URL("./peer.json", import.meta.url), "utf8"));
const schemas = new Map<string, DescMessage>([["Timestamp", TimestampSchema]]);
for (const value of Object.values(protocol)) {
  if (typeof value === "object" && value !== null && "kind" in value && value.kind === "message") {
    const schema = value as DescMessage;
    schemas.set(schema.name, schema);
  }
}
function schemaFor(name: string): DescMessage {
  const schema = schemas.get(name);
  assert.ok(schema, `missing generated schema: ${name}`);
  return schema;
}

type Codec = "binary" | "json";
type Artifact = { message: string; codec: Codec; hex: string };
type Runtime = "Rust" | "TS";

// All reads share these entry points, including ordinary reads of writer artifacts.
const decoderCalls = { binary: 0, json: 0 };
const fromBinary: typeof protobufFromBinary = (schema, bytes, options) => {
  decoderCalls.binary += 1;
  return protobufFromBinary(schema, bytes, options);
};
const fromJsonString: typeof protobufFromJsonString = (schema, json, options) => {
  decoderCalls.json += 1;
  return protobufFromJsonString(schema, json, options);
};

function callsSince(before: typeof decoderCalls): typeof decoderCalls {
  return { binary: decoderCalls.binary - before.binary, json: decoderCalls.json - before.json };
}

function peer(requests: Artifact[]): Reply[] {
  const result: unknown = JSON.parse(execFileSync(peerPath, [], {
    cwd: root, input: JSON.stringify(requests), encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
  }));
  assert.ok(Array.isArray(result));
  assert.equal(result.length, requests.length);
  return result as Reply[];
}
function success(reply: Reply | undefined): Success {
  assert.ok(reply);
  assert.ok(reply.accepted, JSON.stringify(reply));
  assert.ok("view" in reply);
  return reply;
}
function artifact(message: string, codec: Codec, reply: Success): Artifact {
  return { message, codec, hex: codec === "binary" ? reply.wire : utf8Hex(reply.json) };
}
function utf8Hex(value: string): string {
  return Buffer.from(value, "utf8").toString("hex");
}
function write(message: string, codec: Codec, model: Message): Artifact {
  const schema = schemaFor(message);
  return { message, codec, hex: codec === "binary"
    ? protocol.bytesToHex(toBinary(schema, model)) : utf8Hex(toJsonString(schema, model)) };
}
function read(input: Artifact): Message {
  const schema = schemaFor(input.message);
  return input.codec === "binary" ? fromBinary(schema, protocol.bytesFromHex(input.hex), { readUnknownFields: false })
    : fromJsonString(schema, Buffer.from(input.hex, "hex").toString("utf8"), { ignoreUnknownFields: true });
}
function semantic(message: string, model: Message): unknown {
  return JSON.parse(protoJson(message, model));
}
function protoJson(message: string, model: Message): string {
  return toJsonString(schemaFor(message), model);
}
function readProtectedView(message: string, view: string): Message {
  return fromBinary(schemaFor(message), protocol.bytesFromHex(view));
}

type Fixture = { id: string; message: string; json: JsonValue; expected?: JsonValue; wire?: string };
const fixtures: Fixture[] = [
  { id: "uint64-max", message: "VersionSummary", json: {
    installSize: "18446744073709551615", manifestSize: "9007199254740993", descriptorRevision: "9007199254740992",
  } },
  { id: "uint64-zero", message: "VersionSummary", json: { installSize: "0" }, expected: {} },
  { id: "bytes-empty", message: "Envelope", json: { payload: "" }, expected: {} },
  { id: "bytes-nonempty", message: "Envelope", json: { payload: "AAH+/w==", signatures: [{ keyId: "AP8=", sig: "AQID" }] } },
  { id: "timestamp-min", message: "ServerEvent", json: { time: "0001-01-01T00:00:00Z" } },
  { id: "timestamp-max", message: "ServerEvent", json: { time: "9999-12-31T23:59:59.999999999Z" } },
  { id: "timestamp-before-epoch", message: "ServerEvent", json: { time: "1969-12-31T23:59:59.000000001Z" } },
  { id: "timestamp-epoch-present", message: "ServerEvent", json: { time: "1970-01-01T00:00:00Z" } },
  { id: "timestamp-absent", message: "ServerEvent", json: {} },
  { id: "message-present", message: "GetGameResponse", json: { game: {} } },
  { id: "message-absent", message: "GetGameResponse", json: {} },
  { id: "oneof-absent", message: "ServerEvent", json: {} },
  { id: "oneof-connected", message: "ServerEvent", json: { connected: { headSeq: "18446744073709551615" } } },
  { id: "oneof-heartbeat", message: "ServerEvent", json: { heartbeat: {} } },
  { id: "oneof-resync", message: "ServerEvent", json: { resyncRequired: { reason: "RESYNC_REASON_AHEAD" } } },
  { id: "oneof-session", message: "ServerEvent", json: { sessionEnded: { reason: "SESSION_END_REASON_REVOKED" } } },
  { id: "oneof-superseded", message: "ServerEvent", json: { superseded: {} } },
  { id: "oneof-library", message: "ServerEvent", json: { libraryChanged: { deleted: true } } },
  { id: "map-order-and-empty-values", message: "Command", json: { args: ["", "héllo"], env: { Z: "", A: "one", M: "two" } } },
  { id: "map-hints", message: "LaunchOption", json: { hints: { "test.z": "last", "test.a": "first" }, command: {} } },
  { id: "unknown-enum", message: "VersionSummary", json: { kind: 12345 } },
  { id: "typed-error-detail", message: "ErrorInfo", json: {
    reason: "ERROR_REASON_RATE_LIMITED", retryAfterSeconds: 30, metadata: { request_id: "synthetic-request" },
  } },
];
const signed = pinned("signed-inputs.json") as { goldenEnvelopes: Record<string, string> };
const payloadMessages: Record<string, string> = {
  manifest: "Manifest", descriptor: "ReleaseDescriptor", ticket: "DepotTicketClaims",
  session: "SessionProof", pairing: "PairingProof",
};
for (const [name, wire] of Object.entries(signed.goldenEnvelopes)) {
  const envelope = fromBinary(protocol.EnvelopeSchema, protocol.bytesFromHex(wire));
  fixtures.push({ id: `signed-${name}`, message: "Envelope", wire,
    json: JSON.parse(toJsonString(protocol.EnvelopeSchema, envelope)) as JsonValue });
  const message = payloadMessages[name];
  assert.ok(message);
  fixtures.push({ id: `payload-${name}`, message, wire: protocol.bytesToHex(envelope.payload),
    json: JSON.parse(toJsonString(schemaFor(message), fromBinary(schemaFor(message), envelope.payload))) as JsonValue });
}
assert.equal(fixtures.length, 32);

function withUnknownField(input: Artifact): Artifact {
  if (input.codec === "binary") return { ...input, hex: input.hex + "a01f01" };
  const json = Buffer.from(input.hex, "hex").toString("utf8");
  assert.ok(json.endsWith("}"));
  const separator = json === "{}" ? "" : ",";
  return { ...input, hex: utf8Hex(json.slice(0, -1) + separator + '"futureField":{"nested":[1,true,null]}}') };
}

function assertFixedWire(fixture: Fixture, input: Artifact, context: string): void {
  if (fixture.wire !== undefined && input.codec === "binary") {
    assert.equal(input.hex, fixture.wire, `${fixture.id}: ${context}`);
  }
}

function receive(
  reader: Runtime,
  cases: readonly Fixture[],
  inputs: Artifact[],
  output: Codec,
): (Artifact | Failure)[] {
  const guarded = peer(inputs);
  return cases.map((fixture, index) => {
    const reply = guarded[index]!;
    if (!reply.accepted) return reply;
    const fixed = fixture.expected ?? fixture.json;
    if (reader === "Rust") {
      assert.deepEqual(JSON.parse(reply.json), fixed, fixture.id);
      assertFixedWire(fixture, artifact(fixture.message, "binary", reply), "Rust reader re-encoded binary");
      return artifact(fixture.message, output, reply);
    }
    const protectedModel = readProtectedView(fixture.message, reply.view);
    assert.deepEqual(semantic(fixture.message, protectedModel), fixed, `${fixture.id} (protected TS)`);
    assertFixedWire(fixture, write(fixture.message, "binary", protectedModel), "protected TS re-encoded binary");
    return write(fixture.message, output, protectedModel);
  });
}

function receiveMatrix(reader: Runtime, cases: readonly Fixture[], inputs: Artifact[], output: Codec): Artifact[] {
  return receive(reader, cases, inputs, output).map((result, index) => {
    assert.ok("hex" in result, JSON.stringify(result));
    if (reader === "TS") {
      // Verify the ordinary codec on the writer's artifact after acceptance.
      const fixture = cases[index]!;
      const original = read(inputs[index]!);
      assert.deepEqual(semantic(fixture.message, original), fixture.expected ?? fixture.json,
        `${fixture.id} (TS codec)`);
      assertFixedWire(fixture, write(fixture.message, "binary", original), "TS codec re-encoded binary");
    }
    return result;
  });
}

const runtimes = ["Rust", "TS"] as const;
const codecs = ["binary", "json"] as const;
for (const writer of runtimes) {
  for (const reader of runtimes) {
    for (const saved of codecs) {
      for (const roundTrip of codecs) {
        test(`${writer} → ${reader}: save ${saved}, receiver round-trips ${roundTrip} (32 fixtures)`, () => {
          const seeds: Artifact[] = fixtures.map((fixture) => ({
            message: fixture.message,
            codec: fixture.wire === undefined ? "json" : "binary",
            hex: fixture.wire ?? utf8Hex(JSON.stringify(fixture.json)),
          }));
          const written = writer === "Rust"
            ? peer(seeds).map((reply, index) => artifact(fixtures[index]!.message, saved, success(reply)))
            : seeds.map((seed) => write(seed.message, saved, read(seed)));
          for (const [i, input] of written.entries()) {
            assertFixedWire(fixtures[i]!, input, `${writer} writer emitted binary`);
          }
          const reencoded = receiveMatrix(reader, fixtures, written, roundTrip);
          if (saved !== roundTrip) receiveMatrix(reader, fixtures, reencoded, roundTrip);

          const general = fixtures.filter((fixture) => fixture.wire === undefined);
          const extended = written.filter((_, i) => fixtures[i]!.wire === undefined).map(withUnknownField);
          receiveMatrix(reader, general, extended, roundTrip);
        });
      }
    }
  }
}

const shards = index.groups.filter(({ file }) => file.startsWith("profile-") ||
  file === "diagnostic-profile.json" || file === "large-limits-000.json");
assert.equal(shards.reduce((sum, shard) => sum + shard.count, 0), 3625);
for (const shard of shards) {
  test(`protected raw corpus: ${shard.file} (${shard.count} cases)`, () => {
    const fixed = pinned(shard.file) as {
      cases: (CorpusCase & { expected: { $value?: string; value?: unknown } })[];
      values?: Record<string, object>;
    };
    const records = JSON.parse(execFileSync(peerPath, ["--corpus", shard.file], {
      cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
    })) as CorpusRecord[];
    assert.equal(records.length, shard.count);
    assert.equal(fixed.cases.length, shard.count);
    const before = { ...decoderCalls };
    let expectedTsDecodes = 0;
    for (const [i, fixture] of fixed.cases.entries()) {
      const expectation = fixture.expected.$value === undefined
        ? fixture.expected : fixed.values?.[fixture.expected.$value];
      assert.ok(expectation, fixture.id);
      if (Object.hasOwn(expectation, "value")) expectedTsDecodes += 1;
      checkCorpusCase(fixture, records[i]!, (message, view) => protoJson(message, readProtectedView(message, view)));
    }
    assert.deepEqual(callsSince(before), { binary: expectedTsDecodes, json: 0 });
  });
}

test("the guarded TS receiver never decodes duplicate inputs", () => {
  const duplicates: Artifact[] = [
    { message: "ListLibraryRequest", codec: "binary", hex: "08010801" },
    { message: "ListLibraryRequest", codec: "json", hex: utf8Hex('{"pageSize":1,"page_size":1}') },
  ];
  const fixture: Fixture = { id: "page-size", message: "ListLibraryRequest", json: { pageSize: 1 } };
  function assertNoDecode(run: () => void): void {
    const before = { ...decoderCalls };
    run();
    assert.deepEqual(callsSince(before), { binary: 0, json: 0 }, "duplicate input reached protobuf-es");
  }
  for (const input of duplicates) {
    const reject = () => {
      assert.deepEqual(receive("TS", [fixture], [input], input.codec), [{
        accepted: false, reason: "duplicate_field", field: "ListLibraryRequest.page_size",
      }]);
    };
    assertNoDecode(reject);
    assert.throws(() => assertNoDecode(() => {
      // Simulate a premature raw read whose result or error is ignored.
      try {
        read(input);
      } catch {
        // The guard still supplies the correct final diagnostic.
      }
      reject();
    }), /duplicate input reached protobuf-es/);

    const hex = input.codec === "binary" ? "0801" : utf8Hex('{"pageSize":1}');
    const control: Artifact = { ...input, hex };
    const beforeGuarded = { ...decoderCalls };
    const [accepted] = receive("TS", [fixture], [control], input.codec);
    assert.ok(accepted && "hex" in accepted);
    assert.deepEqual(callsSince(beforeGuarded), { binary: 1, json: 0 });
    assert.equal(accepted.codec, input.codec);
    const beforeRaw = { ...decoderCalls };
    assert.deepEqual(semantic(accepted.message, read(accepted)), fixture.json);
    assert.deepEqual(callsSince(beforeRaw),
      input.codec === "binary" ? { binary: 1, json: 0 } : { binary: 0, json: 1 });
  }
  // A serializer round trip conceals the duplicated field.
  assert.equal(protocol.bytesToHex(toBinary(protocol.ListLibraryRequestSchema,
    fromBinary(protocol.ListLibraryRequestSchema, protocol.bytesFromHex(duplicates[0]!.hex)))), "0801");
});

test("the protected TS reader drops display enums and retains content enums", () => {
  for (const codec of codecs) {
    const display = withUnknownField({ message: "GameSummary", codec,
      hex: codec === "binary" ? "180118ffffffffffffffffff011802" : utf8Hex('{"platforms":[1,-1,2]}') });
    const content = withUnknownField({ message: "VersionSummary", codec,
      hex: codec === "binary" ? "20b960" : utf8Hex('{"kind":12345}') });
    assert.deepEqual(semantic("GameSummary", read(display)), { platforms: ["PLATFORM_LINUX", -1, "PLATFORM_WINDOWS"] });
    assert.deepEqual(semantic("VersionSummary", read(content)), { kind: 12345 });
    const cases: Fixture[] = [
      { id: "display-platforms", message: "GameSummary", json: { platforms: ["PLATFORM_LINUX", "PLATFORM_WINDOWS"] } },
      { id: "content-kind", message: "VersionSummary", json: { kind: 12345 } },
    ];
    for (const output of codecs) {
      for (const reader of runtimes) {
        const encoded = receive(reader, cases, [display, content], output);
        for (const [i, artifact] of encoded.entries()) {
          assert.ok("hex" in artifact, JSON.stringify(artifact));
          assert.equal(artifact.codec, output);
          assert.deepEqual(semantic(artifact.message, read(artifact)), cases[i]!.json);
        }
      }
    }
  }
});

test("generated representations expose bigint, byte arrays, presence and oneof selection", () => {
  const event = create(protocol.ServerEventSchema, {
    seq: 18446744073709551615n, prevSeq: 9007199254740993n,
    epoch: Uint8Array.of(0, 255), time: create(TimestampSchema),
    payload: { case: "heartbeat", value: {} },
  });
  assert.equal(typeof event.seq, "bigint");
  assert.ok(event.epoch instanceof Uint8Array);
  assert.deepEqual(JSON.parse(toJsonString(protocol.ServerEventSchema, event)), {
    seq: "18446744073709551615", prevSeq: "9007199254740993", epoch: "AP8=",
    time: "1970-01-01T00:00:00Z", heartbeat: {},
  });
  const roundtrip = fromBinary(protocol.ServerEventSchema, toBinary(protocol.ServerEventSchema, event));
  assert.equal(roundtrip.seq, 18446744073709551615n);
  assert.equal(roundtrip.prevSeq, 9007199254740993n);
  assert.equal(roundtrip.payload.case, "heartbeat");
  assert.ok(roundtrip.time);
  assert.equal(create(protocol.ServerEventSchema).time, undefined);
  assert.equal(create(protocol.ServerEventSchema).payload.case, undefined);
});

test("typed ErrorInfo crosses the Connect wrapper after the complete protected read", () => {
  const fixture = fixtures.find(({ id }) => id === "typed-error-detail")!;
  const seed: Artifact = { message: "ErrorInfo", codec: "json", hex: utf8Hex(JSON.stringify(fixture.json)) };
  const rust = artifact("ErrorInfo", "binary", success(peer([seed])[0]));
  const ts = write("ErrorInfo", "binary", read(seed));
  for (const detail of [rust, ts]) {
    const wrapper = { code: "resource_exhausted", message: "Try later", details: [
      { type: "example.future.Detail", value: "" },
      { type: "impluvium.v2.ErrorInfo", value: Buffer.from(detail.hex, "hex").toString("base64") },
    ] };
    const reply = success(peer([{ message: "ConnectError", codec: "json", hex: utf8Hex(JSON.stringify(wrapper)) }])[0]);
    assert.equal(reply.code, "resource_exhausted");
    assert.deepEqual(JSON.parse(reply.json), fixture.json);
    assert.deepEqual(semantic("ErrorInfo", fromBinary(protocol.ErrorInfoSchema,
      protocol.bytesFromHex(reply.view))), fixture.json);
    const raw = JSON.stringify(wrapper);
    const invalid = [{
      hex: utf8Hex(raw.slice(0, -1) + ',"co\\u0064e":"internal"}'), reason: "duplicate_json_key",
    }, {
      hex: utf8Hex(JSON.stringify({ ...wrapper, details: [...wrapper.details,
        { type: "example.future.Detail", value: "%" }] })), reason: "invalid_base64",
    }];
    for (const { hex, reason } of invalid) {
      assert.deepEqual(peer([{ message: "ConnectError", codec: "json", hex }])[0], {
        accepted: false, reason, field: "",
      });
    }
  }
});
