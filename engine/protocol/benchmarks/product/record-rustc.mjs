#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import { spawnSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';

const [compiler, ...args] = process.argv.slice(2);
if (compiler !== process.env.IMPLUVIUM_BENCH_RUSTC) {
  throw new Error('Cargo invoked a different compiler');
}
const result = spawnSync(compiler, args, { stdio: 'inherit' });
appendFileSync(process.env.IMPLUVIUM_BENCH_RUSTC_LOG, JSON.stringify({
  args, status: result.status,
}) + '\n');
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
