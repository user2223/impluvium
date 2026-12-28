// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { registryAnswer, registryBody, registryURL } from '../../../server/shared/api/request.ts';
import { registryRoutes } from '../../../server/shared/api/generated/routes.ts';
import { advanceSessionContext } from '../../../server/composables/session-context.ts';
import { loadRegistryWrapper } from './wrapper.mjs';
import { failureStatus, failureText } from '../../../server/shared/api/error.ts';

async function withFetch(dispatch, run) {
  const nativeFetch = globalThis.fetch;
  globalThis.fetch = dispatch;
  try {
    const { $registryFetch } = await loadRegistryWrapper();
    await run($registryFetch);
  } finally {
    globalThis.fetch = nativeFetch;
  }
}

test('the registry wrapper keeps JSON and empty answers distinct and rejects undeclared encodings', async () => {
  let response;
  await withFetch(async () => response, async (fetch) => {
    response = Response.json(null);
    assert.deepEqual(await fetch('GET /api/v1'), { status: 200, kind: 'json', headers: { 'Content-Type': 'application/json' }, body: null });
    response = new Response(null, { status: 204 });
    assert.deepEqual(await fetch('DELETE /api/v1/admin/tags/{id}', { params: { id: 'sample' } }), { status: 204, kind: 'empty', headers: {} });
    response = new Response(null, { status: 304, headers: { ETag: 'sample' } });
    assert.deepEqual(await fetch('GET /api/v1/object/{id}', { params: { id: 'sample' } }), {
      status: 304, kind: 'empty', headers: { ETag: 'sample', 'Cache-Control': null },
    });
    response = new Response('wrong encoding', { headers: { 'Content-Type': 'text/plain' } });
    await assert.rejects(fetch('GET /api/v1'), /Expected a JSON/);
    response = Response.json({}, { status: 201 });
    await assert.rejects(fetch('GET /api/v1'), /Undeclared.*201/);
    response = new Response(null, { status: 302, headers: { Location: '/sample' } });
    const redirect = await fetch('GET /api/v1/auth/oidc/callback', { query: { code: 'sample', state: 'sample' } });
    assert.equal(redirect.status, 302);
    assert.equal(redirect.headers.Location, '/sample');
    assert.equal(Object.hasOwn(redirect, 'body'), false);
    response = Response.error();
    await assert.rejects(fetch('GET /api/v1/auth/oidc/callback', { query: { code: 'sample', state: 'sample' } }), /Undeclared.*0/);
    response = new Response(null, { status: 302 });
    await assert.rejects(fetch('GET /api/v1/auth/oidc/callback', { query: { code: 'sample', state: 'sample' } }), /requires Location/);
  });
});

test('the registry wrapper decodes a pairing code lookup as plain text', async () => {
  let response;
  await withFetch(async (url, options) => {
    assert.equal(new URL(url, 'https://example.invalid').pathname, '/api/v1/client/auth/code');
    assert.equal(new URL(url, 'https://example.invalid').searchParams.get('code'), 'SAMPLE');
    assert.equal(options.method, 'GET');
    return response;
  }, async (fetch) => {
    const key = 'GET /api/v1/client/auth/code';
    const query = { code: 'SAMPLE' };
    for (const media of ['text/html; charset=utf-8', 'text/plain; charset=UTF-8']) {
      response = new Response('pending-client', { headers: { 'Content-Type': media } });
      const answer = await fetch(key, { query });
      assert.equal(answer.kind, 'text');
      assert.equal(answer.body, 'pending-client');
      assert.equal(answer.headers['Content-Type'], media);
    }
    response = Response.json('pending-client');
    await assert.rejects(fetch(key, { query }), /Expected a text registry response/);
  });
});

test('registry codecs produce bytes without mutating DTOs or normalising query representations', async () => {
  // No route repeats a key at the moment.
  const news = { ...registryRoutes['GET /api/v1/news'], query: { fields: [
    { name: 'tags', type: 'string-array', codec: 'repeated-key', representation: 'array', validation: 'array' },
    { name: 'search', type: 'string', codec: 'scalar', representation: 'string', validation: 'text' },
  ] } };
  assert.equal(registryURL(news, undefined, { tags: ['one & ü', 'two,three'], search: '?#' }), '/api/v1/news?tags=one+%26+%C3%BC&tags=two%2Cthree&search=%3F%23');
  assert.equal(registryURL(news, undefined, { tags: [] }), '/api/v1/news');
  assert.equal(registryURL(registryRoutes['GET /api/v1/store'], undefined, { query: 'one,two' }), '/api/v1/store?query=one%2Ctwo');
  assert.equal(registryURL(registryRoutes['GET /api/v1/object/{id}'], { id: 'a/b ?#ü' }), '/api/v1/object/a%2Fb%20%3F%23%C3%BC');
  assert.throws(() => registryURL(news, undefined, { tags: 'one,two' }), /repeated/);
  assert.throws(() => registryURL(news, undefined, { unknown: 'value' }), /Unexpected query/);
  assert.throws(() => registryURL(news, { id: 'unused' }), /Unexpected path/);
  assert.throws(() => registryURL(registryRoutes['GET /api/v1/object/{id}'], { id: '..' }), /Invalid path/);
  assert.throws(() => registryURL(registryRoutes['DELETE /api/v1/admin/token/{id}'], { id: 'bad' }), /Invalid parameter/);
  for (const [codec, input, expected, contentType] of [
    ['none', undefined, '', null],
    ['json', { name: 'ü' }, '{"name":"ü"}', 'application/json'],
    ['form', { logout_token: 'a+b &ü' }, 'logout_token=a%2Bb+%26%C3%BC', 'application/x-www-form-urlencoded'],
  ]) {
    const headers = new Headers();
    const body = registryBody(codec, input, headers);
    assert.equal(await new Response(body).text(), expected);
    assert.equal(headers.get('Content-Type'), contentType);
  }
  const headers = new Headers();
  const bytes = new Uint8Array([0, 255, 128]);
  assert.equal(registryBody('binary', bytes, headers), bytes);
  assert.equal(headers.get('Content-Type'), 'application/octet-stream');
  assert.deepEqual(new Uint8Array(await new Response(bytes).arrayBuffer()), bytes);
  const form = new FormData();
  form.append('image', new Blob(['sample']), 'sample.png');
  const multipartHeaders = new Headers();
  const multipart = registryBody('multipart', form, multipartHeaders);
  assert.equal(multipart, form);
  assert.equal(multipartHeaders.has('Content-Type'), false);
  const request = new Request('https://example.invalid', { method: 'POST', body: multipart });
  assert.match(request.headers.get('Content-Type'), /^multipart\/form-data; boundary=/);
  assert.match(await request.text(), /filename="sample.png"/);
  assert.throws(() => registryBody('none', {}, new Headers()), /no request body/);
  assert.throws(() => registryBody('multipart', {}, new Headers()), /FormData/);
  assert.throws(() => registryBody('binary', new ArrayBuffer(2), new Headers()), /Uint8Array/);
  assert.throws(() => registryBody('json', {}, new Headers({ 'Content-Type': 'text/plain' })), /owns Content-Type/);
});

test('registry binary and stream answers are never shared or converted to JSON', async () => {
  let calls = 0;
  let pulls = 0;
  await withFetch(async () => {
    calls++;
    return new Response(new Uint8Array([0, 255, 128]), { headers: { 'Content-Type': 'application/octet-stream' } });
  }, async (fetch) => {
    const answers = await Promise.all([1, 2].map(() => fetch('GET /api/v1/object/{id}', { params: { id: 'sample' } })));
    assert.equal(calls, 2);
    assert.notEqual(answers[0].body, answers[1].body);
    assert.ok(answers.every((answer) => answer.kind === 'binary' && answer.body instanceof Blob));
  });
  const body = new ReadableStream({ pull() { pulls++; } }, { highWaterMark: 0 });
  await withFetch(async () => new Response(body, { headers: { 'Content-Type': 'image/svg+xml' } }), async (fetch) => {
    const result = await fetch('GET /api/v1/emoji/{codepoint}', { params: { codepoint: '1f600' } });
    assert.equal(result.kind, 'stream');
    assert.equal(result.body, body);
    assert.equal(pulls, 0);
    await result.body.cancel();
  });
});

test('registry requests keep session cancellation, reader deadlines and current-origin restrictions', async () => {
  const calls = [];
  await withFetch((url, options) => new Promise((resolve) => calls.push({ url, options, resolve })), async (fetch) => {
    const first = fetch('GET /api/v1');
    const rejected = assert.rejects(first, { name: 'AbortError' });
    advanceSessionContext();
    assert.equal(calls[0].options.signal.aborted, true);
    calls[0].resolve(Response.json({ stale: true }));
    await rejected;
    const controller = new AbortController();
    const second = fetch('GET /api/v1', { signal: controller.signal });
    const aborted = assert.rejects(second, { name: 'AbortError' });
    controller.abort();
    assert.equal(calls[1].options.signal.aborted, true);
    await aborted;
    const third = fetch('GET /api/v1', { timeout: 5 });
    await assert.rejects(third, { name: 'TimeoutError' });
    assert.equal(calls[2].options.signal.aborted, true);
    assert.equal(calls[0].options.credentials, 'same-origin');
    assert.equal(calls[0].options.redirect, 'manual');
    await assert.rejects(fetch('GET /api/v1', { baseURL: 'https://example.invalid' }), /Unsupported/);
    await assert.rejects(fetch('GET /api/v1', { timeout: -1 }), /non-negative/);
  });
});

test('registry failures expose status and safe presentation without an ofetch error class', async () => {
  let response;
  await withFetch(async () => response, async (fetch) => {
    response = Response.json({ code: 'not_found', message: 'The object was not found.', request_id: 'sample' }, { status: 404 });
    await assert.rejects(fetch('GET /api/v1'), (error) => {
      assert.equal(failureStatus(error), 404);
      assert.equal(failureText(error, 'fallback'), 'The object was not found.');
      return true;
    });
    response = new Response('<html>proxy details</html>', { status: 502, headers: { 'x-request-id': 'sample' } });
    await assert.rejects(fetch('GET /api/v1'), (error) => {
      assert.equal(failureStatus(error), 502);
      assert.equal(failureText(error, 'fallback'), 'The server returned an unexpected response (HTTP 502). Request id: sample.');
      return true;
    });
  });
  for (const error of [null, undefined, new TypeError('offline'), { status: 401 }, { response: { status: '401' } }]) {
    assert.equal(failureStatus(error), undefined);
    assert.equal(failureText(error, 'fallback'), 'fallback');
  }
});

test('registry failure reading retains catalog errors and does not trust foreign bodies', async () => {
  const route = registryRoutes['GET /api/v1'];
  await assert.rejects(registryAnswer(route, Response.json({ code: 'not_implemented', message: 'Not implemented.', request_id: 'sample' }, { status: 501 })),
    (error) => error.apiError?.code === 'not_implemented');
  await assert.rejects(registryAnswer(route, new Response('<html/>', { status: 502 })),
    (error) => error.apiError === undefined && error.response.status === 502);
});
