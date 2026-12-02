// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { readFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { callbackResponseType, compiler, createProgram, formatDiagnostics, inferHandlerResponseSource } from './compiler.mjs';
import { rootDirectory as root } from './files.mjs';
import { comparisonTypes, responseComparator, responseMismatch } from './nitro-comparison.mjs';
import { nitroOnlyRoutes, readNitroInventory, registryHandlers, registryInventoryFile } from './nitro-inventory.mjs';

// Callback types cannot describe H3 status, headers or body writes. The real
// handler tests in test/transport-nitro.test.mjs exercise these answers.
const transportChecks = new Map([
  ['GET /api/v1/auth/oidc/callback', '302:redirect'],
  ['GET /api/v1/emoji/{codepoint}', '200:stream'],
  ['GET /api/v1/object/{id}', '200:binary,304:empty'],
]);
const pairing = 'GET /api/v1/client/auth';
const pairingDifference = 'Nitro pending-client metadata types three capability configurations as objects; the registry admits JSON values and an optional trackPlaytime key.';

// The SPA server tests exercise these send paths with captured frames.
const socketPayloads = new Map([
  ['/api/v1/task', 'TaskMessage'],
  ['/api/v1/notifications/ws', 'NotificationModel'],
  ['/api/v1/admin/system-data/ws', 'SystemData'],
]);

export function checkedSockets(registry) {
  for (const path of Object.keys(registry.websockets)) {
    if (!socketPayloads.has(path)) throw new Error(`Registry socket has no Nitro payload check: ${path}`);
  }
  for (const path of socketPayloads.keys()) {
    if (!Object.hasOwn(registry.websockets, path)) throw new Error(`Stale Nitro socket payload check: ${path}`);
  }
  return [...socketPayloads];
}

export function registryReplyProbe(key, index) {
  const reply = `Reply${index}`;
  return [
    `type ${reply} = Body<RegistryRouteMap[${JSON.stringify(key)}]["answers"]>;`,
    ...(key === pairing ? [
      `type Capabilities${index} = ${reply}["capabilities"];`,
      `type SupportedCapabilities${index} = { peerAPI?: WireJsonValue; userStatus?: WireJsonValue; cloudSaves?: WireJsonValue; trackPlaytime?: WireJsonValue };`,
      `type NitroPairing${index} = Omit<${reply}, "capabilities"> & { capabilities: { peerAPI?: object; userStatus?: object; cloudSaves?: object } };`,
    ] : []),
  ];
}

export const bodyOfAnswer = 'type Body<A> = A extends { kind: "empty" } ? undefined : A extends { body: infer B } ? B : never;';

export function compareRegistryReply(key, index, compare, aliases, actual) {
  const expected = aliases.get(`Reply${index}`);
  const differences = compare(expected, actual);
  if (key !== pairing) return differences;
  if (!differences.length) return ['Remove the obsolete pairing capability limitation.'];
  return [
    ...compare(aliases.get(`SupportedCapabilities${index}`), aliases.get(`Capabilities${index}`))
      .map((difference) => `Registry capabilities ${difference}`),
    ...compare(aliases.get(`NitroPairing${index}`), actual),
  ];
}

async function checkNitro() {
  const inventory = await readNitroInventory(root);
  const registry = JSON.parse(await readFile(join(root, registryInventoryFile), 'utf8'));
  const routes = registryHandlers(inventory, registry);
  const sockets = checkedSockets(registry);
  const probe = join(root, 'server/server/registry-response-probe.ts');
  const source = [
    'import type { RegistryRouteMap } from "../shared/api/generated/routes";',
    'import type { RegistrySocketMap } from "../shared/api/generated/sockets";',
    'import type { TaskLog, TaskMessage } from "./internal/tasks";',
    'import type { SystemData } from "./internal/system-data";',
    'import type { NotificationModel } from "../prisma/client/models";',
    'import type { TaskLog as WireTaskLog } from "../shared/api/shapes/TaskLog";',
    comparisonTypes,
    bodyOfAnswer,
    ...routes.flatMap(([key, handler], index) => handler.kind === 'websocket' || transportChecks.has(key)
      ? [] : registryReplyProbe(key, index)),
    ...sockets.flatMap(([path, type], index) => [
      `type SocketReply${index} = RegistrySocketMap[${JSON.stringify(path)}]["serverToClient"]["json"];`,
      `type NitroSocket${index} = ${type};`,
    ]),
    'type NitroTaskLog = typeof TaskLog.infer;',
    'type ExpectedTaskLog = WireTaskLog;',
  ].join('\n');

  const typescript = compiler(root);
  const virtual = new Map([[probe, source]]);
  const handlerFiles = new Map();
  for (const [key, route] of routes) {
    if (route.kind === 'websocket' || transportChecks.has(key)) continue;
    const file = join(root, route.file);
    const text = await readFile(file, 'utf8');
    const inferred = inferHandlerResponseSource(typescript, file, text);
    if (text === inferred) {
      handlerFiles.set(key, file);
    } else {
      // Keep the annotation checked on the original handler. The sibling
      // probe has the same module resolution and exposes its inferred result.
      const copy = file.replace(/\.ts$/, '.response-probe.ts');
      virtual.set(copy, inferred);
      handlerFiles.set(key, copy);
    }
  }
  const { ts, program, checker } = createProgram(root, virtual);
  const diagnostics = ts.getPreEmitDiagnostics(program);
  if (diagnostics.length) throw new Error(formatDiagnostics(ts, diagnostics));
  const probeFile = program.getSourceFile(probe);
  const aliases = new Map(probeFile.statements.filter(ts.isTypeAliasDeclaration)
    .map((node) => [node.name.text, checker.getTypeAtLocation(node)]));
  const compare = responseComparator(ts, checker, aliases);
  const problems = [];

  for (const [index, [key, route]] of routes.entries()) {
    if (route.kind === 'websocket') continue;
    const transport = transportChecks.get(key);
    if (transport) {
      const signature = registry.routes[key].answers.map(({ status, kind }) => `${status}:${kind}`).join(',');
      if (signature !== transport) problems.push(responseMismatch(key, ['The tested transport answer changed.']));
      continue;
    }
    const handler = program.getSourceFile(handlerFiles.get(key));
    if (!handler) throw new Error(`Nitro handler was not loaded: ${route.file}`);
    const actual = callbackResponseType(ts, checker, handler);
    const differences = compareRegistryReply(key, index, compare, aliases, actual);
    if (differences.length) problems.push(responseMismatch(key, differences));
  }

  for (const [index, [path]] of sockets.entries()) {
    const differences = compare(aliases.get(`SocketReply${index}`), aliases.get(`NitroSocket${index}`));
    if (differences.length) problems.push(responseMismatch(`GET ${path}`, differences));
  }
  const logDifferences = compare(aliases.get('ExpectedTaskLog'), aliases.get('NitroTaskLog'));
  if (logDifferences.length) problems.push(responseMismatch('GET /api/v1/task (log lines)', logDifferences));

  for (const key of [...transportChecks.keys(), pairing]) {
    if (!Object.hasOwn(registry.routes, key)) problems.push(`Stale Nitro comparison entry: ${key}`);
  }
  if (problems.length) throw new Error(problems.join('\n\n'));

  console.log(`Nitro answer limits for ${pairing} — ${pairingDifference}`);
  for (const [key, reason] of nitroOnlyRoutes(inventory, routes)) {
    console.log(`Nitro answer limits for ${key} — ${reason}`);
  }
  console.log(`Checked Nitro return shapes against the final registry and socket DTOs for ${routes.length - transportChecks.size} routes. Three transport contracts use real-handler wire tests.`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  checkNitro().catch((error) => { console.error(error.message); process.exitCode = 1; });
}
