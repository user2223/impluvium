import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { run } from './smoke-process.mjs';

function number(text) {
  assert.match(text, /^\d+$/, 'expected a numeric user ID');
  const value = Number(text);
  assert.ok(value < 0xffffffff, 'user ID out of range');
  return value;
}

const contains = ([start, end], id) => id >= start && id < end;

export function reservedUidRanges(name, uid, passwd, subuid) {
  assert.ok(Number.isSafeInteger(uid) && uid > 0 && uid < 0xffffffff, 'builder must have a non-root UID');
  const records = subuid.split('\n').filter(line => line.trim() && !line.startsWith('#')).map(line => {
    const [owner, first, count, ...extra] = line.trim().split(':');
    assert.ok(owner && count && !extra.length, 'invalid subordinate UID entry');
    const start = number(first), end = start + number(count);
    assert.ok(start > 0 && start < end && end <= 0xffffffff, 'invalid subordinate UID range');
    return { owner, range: [start, end] };
  });
  const own = records.filter(({ owner }) => owner === name || owner === String(uid));
  assert.ok(own.length > 0, 'builder has no subordinate UIDs');
  const ranges = [[uid, uid + 1], ...own.map(({ range }) => range)].sort((a, b) => a[0] - b[0]);
  for (const [i, [start, end]] of ranges.entries()) {
    assert.ok(i === 0 || ranges[i - 1][1] <= start, 'builder UID ranges overlap');
    assert.ok(!records.some(record => !own.includes(record) && record.range[0] < end && start < record.range[1]),
      'builder shares a subordinate UID with another account');
  }
  const users = passwd.split('\n').filter(Boolean).map(line => line.split(':'));
  assert.ok(users.some(([user, , id]) => user === name && number(id) === uid), 'builder must be a local account');
  for (const [user, , id] of users) {
    if (user !== name) assert.ok(!ranges.some(range => contains(range, number(id))), 'builder UID range intersects a local account');
  }
  return ranges;
}

export async function builderScope(signal) {
  const [uid, gid, passwd, subuid] = await Promise.all([
    run('id', ['-u', 'builder'], { signal }), run('id', ['-g', 'builder'], { signal }),
    readFile('/etc/passwd', 'utf8'), readFile('/etc/subuid', 'utf8'),
  ]);
  const scope = { uid: number(uid), gid: number(gid), ranges: reservedUidRanges('builder', number(uid), passwd, subuid) };
  assert.ok(scope.gid > 0, 'builder must have a non-root GID');
  return scope;
}
