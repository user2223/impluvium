import { spawn } from 'node:child_process';

// Use private process groups so timeout and cancellation can signal the whole
// command. runc containers also get an explicit kill/delete in the namespace.
export function launch(command, args, options = {}) {
  const child = spawn(command, args, { detached: true, stdio: ['ignore', 'pipe', 'pipe'], ...options });
  let stdout = '', stderr = '';
  const append = (text, chunk) => (text + chunk).slice(-128 * 1024);
  child.stdout?.setEncoding('utf8');
  child.stderr?.setEncoding('utf8');
  if (options.stdio?.[1] !== 'pipe') child.stdout?.on('data', chunk => { stdout = append(stdout, chunk); });
  child.stderr?.on('data', chunk => { stderr = append(stderr, chunk); });
  let done = false;
  const result = new Promise(resolve => {
    child.on('error', error => { done = true; resolve({ error }); });
    child.on('close', (code, signal) => { done = true; resolve({ code, signal, stdout, stderr }); });
  });
  function signal(name) {
    if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
    try {
      process.kill(-child.pid, name);
    } catch (error) {
      if (error.code !== 'ESRCH') throw error;
    }
  }
  return { child, result, signal, get done() { return done; }, get stderr() { return stderr; } };
}

export async function deadline(promise, ms, label, signal) {
  signal?.throwIfAborted();
  let timer;
  let cancel;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(`${label} timed out`)), ms);
      cancel = () => reject(signal.reason);
      signal?.addEventListener('abort', cancel, { once: true });
    })]);
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', cancel);
  }
}

export async function stop(task, ms = 5_000) {
  task.signal('SIGTERM');
  try {
    return await deadline(task.result, ms, 'process shutdown');
  } catch {
    task.signal('SIGKILL');
    return await deadline(task.result, ms, 'process kill');
  }
}

export async function command(program, args, { ms = 30_000, signal, ...options } = {}) {
  signal?.throwIfAborted();
  const task = launch(program, args, options);
  try {
    const result = await deadline(task.result, ms, program, signal);
    signal?.throwIfAborted();
    if (result.error) throw result.error;
    return result;
  } finally {
    if (!task.done) await stop(task);
  }
}

export function succeeded(result, label) {
  if (result.code !== 0) {
    console.error(result.stderr?.trim() || result.error?.message || '');
    throw new Error(`${label} failed (${result.signal ?? result.code ?? 'spawn error'})`);
  }
  return result.stdout?.trim();
}

export async function run(program, args, options) {
  return succeeded(await command(program, args, options), program);
}

export function cancellation(input) {
  const controller = new AbortController();
  input?.once('end', () => controller.abort(new Error('smoke supervisor closed the control pipe')));
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    process.on(signal, () => controller.abort(new Error(`cancelled by ${signal}`)));
  }
  return controller.signal;
}
