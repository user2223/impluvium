// SPDX-License-Identifier: 0BSD
import assert from 'node:assert/strict';
import { Buffer } from 'node:buffer';
import test from 'node:test';

const source = new URL('../../../engine/protocol/conformance/reference/src/', import.meta.url);
const [loader, transport, routes] = await Promise.all([
  import(new URL('loader.ts', source)),
  import(new URL('transport.ts', source)),
  import(new URL('get-routes.ts', source)),
]);
const index = await loader.readIndex();
const schema = await loader.loadAsset('schema.json', index);

function discoveryResponse(headers) {
  return transport.responseDecision({
    responseHex: Buffer.from(['HTTP/1.1 200 OK', ...headers, '', '{}'].join('\r\n')).toString('hex'),
    context: {
      purpose: 'discovery',
      successStatus: 200,
      contentType: 'application/json',
      successLimit: 65536,
    },
  }, schema, {});
}

test('reference response rejects a later content encoding before checking the content type', () => {
  assert.deepEqual(discoveryResponse([
    'Content-Type: text/plain',
    'Content-Encoding: identity',
    'content-encoding: gzip',
  ]), { reason: 'unsupported_content_encoding', keepCredentials: true });
});

for await (const entry of loader.groupCases('behavior-response-regressions', index)) {
  if (entry.operation === 'http-response') {
    test(entry.id, () => {
      assert.deepEqual(transport.responseDecision(entry.input, schema, {}), entry.expected);
    });
  }
}

test('reference response accepts repeated identity codings and matching content types', () => {
  assert.deepEqual(discoveryResponse([
    'Content-Type: application/json',
    'content-type:\tApplication/JSON; charset=utf-8',
    'Content-Encoding: identity',
    'content-encoding: Identity,\tidentity ',
  ]), { decision: 'accept', keepCredentials: true });
});

async function chunkFixture() {
  for await (const entry of loader.groupCases('behavior-001', index)) {
    if (entry.id === 'get.server.chunk.range') return entry.input;
  }
  throw new Error('Missing signed chunk request fixture');
}
const chunk = await chunkFixture();
const request = Buffer.from(chunk.requestHex, 'hex').toString('latin1');
const [, depot, version, manifestId, chunkId] = request.split(' ')[1].split('/');
const target = `/${depot}/${version}/${manifestId}/${chunkId}`;
const malformedPath = `/${depot}/${version}/short/${chunkId}`;
const outOfScope = `/${depot}/${version}/${'ff'.repeat(32)}/${chunkId}`;

for (const { name, path, claimsContext, expected } of [
  {
    name: 'an expired ticket',
    path: target,
    claimsContext: { now: { seconds: '1700003600', nanos: 0 } },
    expected: { status: 401, wireReason: 13 },
  },
  {
    name: 'a malformed path with a valid ticket',
    path: malformedPath,
    expected: { status: 404, wireReason: 0 },
  },
  {
    name: 'a manifest outside the ticket scope',
    path: outOfScope,
    expected: { status: 403, wireReason: 14 },
  },
  {
    name: 'an invalid ticket before checking a malformed path',
    path: malformedPath,
    claimsContext: { audience: '11111111-1111-1111-1111-111111111111' },
    expected: { status: 401, wireReason: 0 },
  },
]) {
  test(`reference chunk route handles ${name}`, () => {
    const input = {
      requestHex: Buffer.from(request.replace(target, path), 'latin1').toString('hex'),
      context: {
        ...chunk.context,
        ticketContext: { ...chunk.context.ticketContext, ...claimsContext },
      },
    };
    assert.deepEqual(routes.serverGet(input, schema), expected);
  });
}
