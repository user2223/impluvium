// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { parseTaskActions, readTaskError } from '../../../server/utils/task-presentation.ts';
import { parseTaskLog } from '../../../server/utils/parseTaskLog.ts';

test('stored task error titles and descriptions are narrowed independently', () => {
  const details = { title: 'Import failed', description: 'The game could not be imported' };
  assert.deepEqual(readTaskError({ ...details, cause: null }), details);
  assert.deepEqual(readTaskError({ title: 'Error' }), { title: 'Error', description: undefined });
  assert.deepEqual(readTaskError({ description: 'Missing manifest' }), { title: undefined, description: 'Missing manifest' });
  assert.deepEqual(readTaskError({ title: ['Error'], description: 'Failed' }), {
    title: undefined, description: 'Failed',
  });
  assert.deepEqual(readTaskError({ title: 'Error', description: { reason: 'Unexpected format' } }), {
    title: 'Error', description: undefined,
  });
  for (const value of [undefined, null, false, 0, 'error', [details], {}, {
    title: ['Error'], description: { reason: 'Unexpected format' },
  }]) assert.equal(readTaskError(value), undefined);
});

test('stored task actions expose only labels with valid application links', () => {
  assert.deepEqual(parseTaskActions([
    'View game:/admin/library/game',
    'View log:/admin/task/game?time=12:30',
    'stored action', 'Empty:', ':/admin', 'Script:javascript:alert(1)',
    'External://192.0.2.1', 'Escaped:/\\192.0.2.1',
  ]), [
    { name: 'View game', link: '/admin/library/game' },
    { name: 'View log', link: '/admin/task/game?time=12:30' },
  ]);
});

test('task logs decode string and legacy numeric levels and tolerate malformed history', () => {
  const log = { time: 'now', msg: 'Running', level: 'info', prefix: 'Library' };
  assert.deepEqual(parseTaskLog(JSON.stringify(log)), log);
  assert.deepEqual(parseTaskLog(JSON.stringify({ ...log, level: 30 })), log);
  assert.deepEqual(parseTaskLog(JSON.stringify({ ...log, level: 99 })), { ...log, level: '99' });
  assert.deepEqual(parseTaskLog('{"timestamp":"then","message":"Started"}'), {
    time: 'then', msg: 'Started', level: '',
  });
  const { prefix, ...unprefixed } = log;
  assert.deepEqual(parseTaskLog(JSON.stringify({ ...log, prefix: null })), unprefixed);
  assert.deepEqual(parseTaskLog('{"msg":"Import failed","level":"error"}'), {
    time: '', msg: 'Import failed', level: 'error',
  });
  assert.deepEqual(parseTaskLog('{"time":"now","msg":false,"level":"info","prefix":"Library"}'), {
    time: 'now', msg: '', level: 'info', prefix: 'Library',
  });
  assert.deepEqual(parseTaskLog('{"level":"info"}'), { time: '', msg: '', level: 'info' });
  for (const value of [undefined, '{bad JSON', 'null', '[]', '{"level":null}']) {
    assert.deepEqual(parseTaskLog(value), { time: '', msg: '', level: '' });
  }
});
