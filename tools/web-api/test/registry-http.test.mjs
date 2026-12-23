// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import test from 'node:test';
import { loadRegistryWrapper } from './wrapper.mjs';
import { signedMinimum } from './fixtures/signed-wire.ts';
import { registryMultipart } from '../../../server/shared/api/multipart.ts';

async function fixture(run, wrapperOptions) {
  const observed = [];
  let answer = { status: 200, headers: { 'Content-Type': 'application/json' }, body: '{}' };
  const server = createServer(async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    observed.push({ method: request.method, url: request.url, headers: request.headers, body: Buffer.concat(chunks) });
    response.writeHead(answer.status, answer.headers);
    response.end(answer.body);
  });
  await new Promise((accept, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', accept);
  });
  const nativeFetch = globalThis.fetch;
  try {
    const origin = `http://127.0.0.1:${server.address().port}`;
    globalThis.fetch = (url, options) => nativeFetch(new URL(url, origin), options);
    const { $registryFetch } = await loadRegistryWrapper(wrapperOptions);
    await run({ fetch: $registryFetch, observed, respond: (value) => { answer = value; } });
  } finally {
    globalThis.fetch = nativeFetch;
    server.closeAllConnections();
    await new Promise((accept, reject) => server.close((error) => error ? reject(error) : accept()));
  }
}

test('registry requests preserve encoded params, repeated-key queries and CSV wire strings over HTTP', async () => {
  await fixture(async ({ fetch, observed }) => {
    const params = { id: 'sample/with %2F?#ü' };
    await fetch('GET /api/v1/admin/company/{id}', { params });
    const query = { tags: ['one & ü', 'two,three'], search: 'Sample ?#' };
    await fetch('GET /api/v1/news', { query });
    await fetch('GET /api/v1/news', { query: { tags: [] } });
    await fetch('GET /api/v1/news', { query: { tags: ['one'] } });
    await fetch('GET /api/v1/store', { query: { tags: 'one,two & ü', platform: 'Windows,Linux' } });
    assert.equal(observed[0].url, '/api/v1/admin/company/sample%2Fwith%20%252F%3F%23%C3%BC');
    assert.equal(observed[1].url, '/api/v1/news?tags=one+%26+%C3%BC&tags=two%2Cthree&search=Sample+%3F%23');
    assert.equal(observed[2].url, '/api/v1/news');
    assert.equal(observed[3].url, '/api/v1/news?tags=one');
    assert.equal(observed[4].url, '/api/v1/store?tags=one%2Ctwo+%26+%C3%BC&platform=Windows%2CLinux');
    assert.deepEqual(params, { id: 'sample/with %2F?#ü' });
    assert.deepEqual(query.tags, ['one & ü', 'two,three']);
    await assert.rejects(fetch('GET /api/v1/news', { query: { tags: 'one,two' } }), /repeated/);
    await assert.rejects(fetch('GET /api/v1/store', { query: { tags: ['one', 'two'] } }), /representation/);
    await assert.rejects(fetch('GET /api/v1/admin/company/{id}', { params: { id: '..' } }), /Invalid path/);
    await assert.rejects(fetch('DELETE /api/v1/admin/token/{id}', { params: { id: 'bad-uuid' } }), /Invalid parameter/);
    assert.equal(observed.length, 5);
  });
});

test('unsigned decimal boundaries survive the real wrapper and HTTP JSON encoding', async () => {
  await fixture(async ({ fetch, observed, respond }) => {
    const stats = { freeSpace: '9007199254740993', totalSpace: '18446744073709551615' };
    const source = { id: 'sample', name: 'Sample', backend: 'Filesystem', options: { sentinels: Object.values(stats) }, working: true, fsStats: stats };
    respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify([source]) });
    const answer = await fetch('GET /api/v1/admin/library/sources');
    assert.deepEqual(answer.body[0].fsStats, stats);
    assert.equal(typeof answer.body[0].fsStats.totalSpace, 'string');
    assert.equal(BigInt(answer.body[0].fsStats.freeSpace), 9007199254740993n);
    assert.equal(BigInt(answer.body[0].fsStats.totalSpace), 18446744073709551615n);
    respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(source) });
    await fetch('POST /api/v1/admin/library/sources', { body: { name: source.name, backend: source.backend, options: source.options } });
    assert.deepEqual(JSON.parse(observed[1].body.toString()).options.sentinels, ['9007199254740993', '18446744073709551615']);
    assert.match(observed[1].body.toString(), /"9007199254740993"/);
    assert.match(observed[1].body.toString(), /"18446744073709551615"/);
  });
});

test('an explicit signed-field fixture carries i64 minimum through the real wrapper over HTTP', async () => {
  await fixture(async ({ fetch, observed, respond }) => {
    respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(signedMinimum) });
    const result = await fetch('POST /api/v1/test/signed', { body: signedMinimum });
    assert.equal(observed[0].body.toString(), '{"value":"-9223372036854775808"}');
    assert.deepEqual(result.body, signedMinimum);
    assert.equal(typeof result.body.value, 'string');
    assert.equal(BigInt(result.body.value), -9223372036854775808n);
  }, { routeModule: 'tools/web-api/test/fixtures/signed-wire.ts' });
});

test('settings sections and nullable fields preserve missing, null and value over HTTP', async () => {
  await fixture(async ({ fetch, observed, respond }) => {
    const settings = { generalSettings: { serverName: 'Sample', mLogoObjectId: null }, store: { showGamePanelTextDecoration: false } };
    respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(settings) });
    const patches = [{}, { generalSettings: { serverName: 'Sample', mLogoObjectId: null } },
      { generalSettings: { serverName: 'Sample', mLogoObjectId: 'logo' } }];
    for (const body of patches) await fetch('PATCH /api/v1/admin/settings', { body });
    const [missing, cleared, set] = observed.map(({ body }) => JSON.parse(body.toString()));
    assert.equal(Object.hasOwn(missing, 'generalSettings'), false);
    assert.equal(Object.hasOwn(cleared, 'generalSettings'), true);
    assert.equal(Object.hasOwn(cleared.generalSettings, 'mLogoObjectId'), true);
    assert.equal(cleared.generalSettings.mLogoObjectId, null);
    assert.equal(set.generalSettings.mLogoObjectId, 'logo');
    const current = await fetch('GET /api/v1/settings');
    assert.equal(current.body.generalSettings.mLogoObjectId, null);
    for (const options of [{}, { selected: null }, { selected: 'value' }]) {
      const source = { id: 'sample', name: 'Sample', backend: 'Filesystem', options, working: true };
      respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(source) });
      const answer = await fetch('PATCH /api/v1/admin/library/sources', { body: { id: source.id, name: source.name, options } });
      const sent = JSON.parse(observed.at(-1).body.toString()).options;
      assert.equal(Object.hasOwn(sent, 'selected'), Object.hasOwn(options, 'selected'));
      assert.deepEqual(sent, options);
      assert.equal(Object.hasOwn(answer.body.options, 'selected'), Object.hasOwn(options, 'selected'));
      assert.deepEqual(answer.body.options, options);
      assert.equal(Object.hasOwn(answer.body, 'fsStats'), false);
    }
  });
});

test('typed multipart retains duplicate file names and bytes through the real wrapper over HTTP', async () => {
  await fixture(async ({ fetch, observed, respond }) => {
    respond({ status: 204, headers: {}, body: '' });
    const firstBytes = Buffer.from([0, 255, 128]);
    const secondBytes = Buffer.from([42, 254, 0, 10]);
    const form = registryMultipart('POST /api/v1/admin/game/image', {
      files: [
        { name: 'same', filename: 'first.png', content: new Blob([firstBytes]) },
        { name: 'same', filename: 'second.png', content: new Uint8Array(secondBytes) },
      ],
      id: 'sample',
    });
    const answer = await fetch('POST /api/v1/admin/game/image', { body: form });
    assert.equal(answer.status, 204);
    assert.equal(Object.hasOwn(answer, 'body'), false);
    const { body, headers } = observed[0];
    const received = await new Response(body, {
      headers: { 'Content-Type': headers['content-type'] },
    }).formData();
    const files = received.getAll('same');
    assert.deepEqual(files.map((file) => file.name), ['first.png', 'second.png']);
    assert.deepEqual(await Promise.all(files.map(async (file) => Buffer.from(await file.arrayBuffer()))),
      [firstBytes, secondBytes]);
    assert.equal(received.get('id'), 'sample');
  });
});

test('all registry request codecs reach HTTP with their declared content types and exact bytes', async () => {
  await fixture(async ({ fetch, observed, respond }) => {
    await fetch('GET /api/v1');
    const body = { mName: 'Sample & ü' };
    await fetch('PATCH /api/v1/admin/game/{id}', { params: { id: 'sample' }, body });
    await fetch('POST /api/v1/auth/oidc/logout', { body: { logout_token: 'a+b &ü' } });
    const form = new FormData();
    form.append('image', new Blob(['sample-upload'], { type: 'image/png' }), 'sample.png');
    await fetch('POST /api/v1/admin/settings/logo', { body: form });
    const bytes = new Uint8Array([0, 255, 128, 1]);
    await fetch('POST /api/v1/object/{id}', { params: { id: 'sample' }, body: bytes });
    await fetch('POST /api/v1/object/{id}', { params: { id: 'sample' }, body: new Blob([bytes], { type: 'image/png' }) });
    respond({ status: 204, headers: {}, body: '' });
    await fetch('POST /api/v1/auth/signout');
    assert.deepEqual(observed.map(({ method }) => method), ['GET', 'PATCH', 'POST', 'POST', 'POST', 'POST', 'POST']);
    assert.equal(observed[0].body.length, 0);
    assert.equal(observed[0].headers['content-type'], undefined);
    assert.equal(observed[1].headers['content-type'], 'application/json');
    assert.equal(observed[1].body.toString(), JSON.stringify(body));
    assert.equal(observed[2].headers['content-type'], 'application/x-www-form-urlencoded');
    assert.equal(observed[2].body.toString(), 'logout_token=a%2Bb+%26%C3%BC');
    assert.match(observed[3].headers['content-type'], /^multipart\/form-data; boundary=/);
    assert.match(observed[3].body.toString(), /filename="sample.png"/);
    assert.match(observed[3].body.toString(), /sample-upload/);
    assert.equal(observed[4].headers['content-type'], 'application/octet-stream');
    assert.deepEqual(observed[4].body, Buffer.from(bytes));
    assert.equal(observed[5].headers['content-type'], 'image/png');
    assert.deepEqual(observed[5].body, Buffer.from(bytes));
    assert.equal(observed[6].body.length, 0);
    assert.equal(observed[6].headers['content-type'], undefined);
    assert.equal(form.get('image').name, 'sample.png');
    await assert.rejects(fetch('GET /api/v1', { body: {} }), /no request body/);
    await assert.rejects(fetch('POST /api/v1/object/{id}', { params: { id: 'sample' }, body: {} }), /Uint8Array/);
    await assert.rejects(fetch('GET /api/v1', { method: 'POST' }), /Unsupported/);
    await assert.rejects(fetch('POST /api/v1/admin/settings/logo', { body: form, headers: { 'Content-Type': 'application/json' } }), /owns Content-Type/);
    assert.equal(observed.length, 7);
  });
});

test('registry answers distinguish JSON null, empty statuses, redirects, binary and streams over HTTP', async () => {
  await fixture(async ({ fetch, observed, respond }) => {
    const info = { appName: 'impluvium', version: 'sample', gitRef: '#sample', external: 'https://example.invalid', serverName: 'Sample', mLogoObjectId: null };
    respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(info) });
    assert.deepEqual(await fetch('GET /api/v1'), { status: 200, kind: 'json', headers: { 'Content-Type': 'application/json' }, body: info });
    respond({ status: 200, headers: { 'Content-Type': 'application/json; charset=utf-8' }, body: 'null' });
    const jsonNull = await fetch('GET /api/v1');
    assert.equal(jsonNull.kind, 'json');
    assert.equal(jsonNull.body, null);
    respond({ status: 204, headers: {}, body: '' });
    assert.deepEqual(await fetch('DELETE /api/v1/admin/tags/{id}', { params: { id: 'sample' } }), { status: 204, kind: 'empty', headers: {} });
    respond({ status: 304, headers: { ETag: 'sample', 'Cache-Control': 'private' }, body: '' });
    const notModified = await fetch('GET /api/v1/object/{id}', { params: { id: 'sample' } });
    assert.deepEqual(notModified, { status: 304, kind: 'empty', headers: { ETag: 'sample', 'Cache-Control': 'private' } });
    respond({ status: 302, headers: { Location: '/redirect-target', 'Set-Cookie': 'session=sample' }, body: '' });
    const redirect = await fetch('GET /api/v1/auth/oidc/callback', { query: { code: 'sample', state: 'sample' } });
    assert.equal(redirect.kind, 'redirect');
    assert.equal(redirect.status, 302);
    assert.equal(redirect.headers.Location, '/redirect-target');
    assert.equal(Object.hasOwn(redirect, 'body'), false);
    assert.ok(observed.every(({ url }) => url !== '/redirect-target'));
    respond({ status: 200, headers: { 'Content-Type': 'image/png', ETag: 'binary' }, body: Buffer.from([0, 255, 128]) });
    const binary = await fetch('GET /api/v1/object/{id}', { params: { id: 'sample' } });
    assert.equal(binary.kind, 'binary');
    assert.equal(binary.headers.ETag, 'binary');
    assert.ok(binary.body instanceof Blob);
    assert.deepEqual(new Uint8Array(await binary.body.arrayBuffer()), new Uint8Array([0, 255, 128]));
    respond({ status: 200, headers: { 'Content-Type': 'image/svg+xml' }, body: '<svg/>' });
    const stream = await fetch('GET /api/v1/emoji/{codepoint}', { params: { codepoint: '1f600' } });
    assert.equal(stream.kind, 'stream');
    assert.ok(stream.body instanceof ReadableStream);
    assert.equal(await new Response(stream.body).text(), '<svg/>');
    respond({ status: 201, headers: { 'Content-Type': 'application/json' }, body: '{}' });
    await assert.rejects(fetch('GET /api/v1'), /Undeclared.*201/);
    respond({ status: 200, headers: { 'Content-Type': 'text/html' }, body: '<html/>' });
    await assert.rejects(fetch('GET /api/v1'), /Expected a JSON/);
    respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: '{}' });
    const jsonFile = await fetch('GET /api/v1/object/{id}', { params: { id: 'sample' } });
    assert.equal(jsonFile.kind, 'binary');
    assert.equal(await jsonFile.body.text(), '{}');
    respond({ status: 200, headers: {}, body: Buffer.from([0, 255]) });
    await assert.rejects(fetch('GET /api/v1/object/{id}', { params: { id: 'sample' } }), /Expected a binary/);
    respond({ status: 200, headers: { 'Content-Type': 'application/json' }, body: '' });
    await assert.rejects(fetch('GET /api/v1'), SyntaxError);
    respond({ status: 501, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ code: 'not_implemented', message: 'Not implemented.', request_id: 'sample' }) });
    await assert.rejects(fetch('GET /api/v1'), (error) => error.apiError?.code === 'not_implemented');
  });
});
