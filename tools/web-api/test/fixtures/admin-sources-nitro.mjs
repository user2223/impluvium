// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import { workingLibrarySource } from '../../../../server/server/internal/library/source.ts';
import { fsStats } from '../../../../server/server/internal/utils/files.ts';

async function loadNitroModule(path, bindings) {
  const file = new URL(`../../../../server/server/${path}`, import.meta.url);
  const source = await readFile(file, 'utf8');
  const code = stripTypeScriptTypes(source)
    .replace(/^import [\s\S]*? from "[^"\n]+";$/gm, '')
    .replace(/^export (?=const |function )/gm, '')
    .replace(/^export default /m, 'return ');
  return new Function(...Object.keys(bindings), code)(...Object.values(bindings));
}

export async function adminSourcesNitroFixture(rows = []) {
  const records = new Map(rows.map((record) => [record.id, record]));
  let nextId = 0;
  const prisma = {
    game: { count: async () => 0 },
    library: {
      findMany: async () => [...records.values()],
      create: async ({ data }) => {
        assert.ok(!records.has(data.id), 'The id must be unique');
        const row = { ...data, internal: true };
        records.set(row.id, row);
        return row;
      },
      findUnique: async ({ where }) => records.get(where.id),
      updateManyAndReturn: async ({ where, data }) => {
        const row = records.get(where.id);
        if (!row) return [];
        const updated = { ...row, ...data };
        records.set(row.id, updated);
        return [updated];
      },
    },
  };
  const libraryManager = await loadNitroModule('internal/library/index.ts', {
    prisma, workingLibrarySource, Shescape: class {},
  });
  const filesystem = ({ baseDir }, id) => ({
    id: () => id,
    listGames: async () => [],
    fsStats: () => fsStats(baseDir),
  });
  const bindings = {
    prisma,
    libraryManager,
    workingLibrarySource,
    defineEventHandler: (handler) => handler,
    aclManager: { allowSystemACL: async () => true },
    systemConfig: { getDropVersion: () => 'sample' },
    userStatsManager: { getUserStats: async () => ({ userCount: 0, activeSessions: 0 }) },
    type: () => ({ configure: () => undefined }),
    throwingArktype: undefined,
    createError: (details) => Object.assign(new Error(details.statusMessage), details),
    readDropValidatedBody: (request) => request.json(),
    LibraryBackend: { Filesystem: 'Filesystem', FlatFilesystem: 'FlatFilesystem' },
    libraryConstructors: { Filesystem: filesystem, FlatFilesystem: filesystem },
    randomUUID: () => `source-${++nextId}`,
  };
  const routes = new Map(await Promise.all([
    ['GET', '/api/v1/admin/home', 'api/v1/admin/home/index.get.ts'],
    ['GET', '/api/v1/admin/library/sources', 'api/v1/admin/library/sources/index.get.ts'],
    ['POST', '/api/v1/admin/library/sources', 'api/v1/admin/library/sources/index.post.ts'],
    ['PATCH', '/api/v1/admin/library/sources', 'api/v1/admin/library/sources/index.patch.ts'],
  ].map(async ([method, url, file]) => [`${method} ${url}`, await loadNitroModule(file, bindings)])));

  return {
    records,
    libraryManager,
    dispatch: async (path, init) => {
      const url = new URL(path, 'https://192.0.2.1');
      const request = new Request(url, init);
      const handler = routes.get(`${request.method} ${url.pathname}`);
      assert.ok(handler, `No handler for ${request.method} ${url.pathname}`);
      return Response.json(await handler(request));
    },
  };
}
