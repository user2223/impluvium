// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

// A built-in-only HTTP/2 sender for the server crate's proxy tests. It avoids
// adding a second HTTP client dependency to the protocol crate's feature graph.
import { connect } from 'node:http2';

const [origin, path, coding, framing, body] = process.argv.slice(2);
if (!origin || !path || !['identity', 'gzip'].includes(coding) || !['length', 'streaming'].includes(framing) || body === undefined) {
  throw new Error('usage: request-h2.mjs ORIGIN PATH CODING FRAMING BODY');
}
const session = connect(origin);
const timer = setTimeout(() => session.destroy(new Error('HTTP/2 request deadline exceeded')), 10_000);
try {
  const reply = await new Promise((resolve, reject) => {
    session.on('error', reject);
    const headers = {
      ':method': 'POST', ':path': path,
      'content-type': 'application/json', 'connect-protocol-version': '1',
      'content-encoding': coding,
    };
    if (framing === 'length') headers['content-length'] = String(Buffer.byteLength(body));
    const request = session.request(headers);
    let status;
    let contentType;
    let size = 0;
    const chunks = [];
    request.on('error', reject);
    request.on('response', fields => { status = fields[':status']; contentType = fields['content-type']; });
    request.on('data', chunk => {
      size += chunk.length;
      if (size > 65_536) request.destroy(new Error('response exceeded its budget'));
      else chunks.push(chunk);
    });
    request.on('end', () => resolve({ status, contentType, body: new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks)) }));
    request.end(body);
  });
  process.stdout.write(JSON.stringify(reply) + '\n');
} finally {
  clearTimeout(timer);
  session.close();
}
