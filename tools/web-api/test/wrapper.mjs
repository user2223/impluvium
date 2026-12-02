import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { rootDirectory as root } from '../files.mjs';

export async function loadRegistryWrapper({ routeModule = 'server/shared/api/generated/routes.ts' } = {}) {
  const { stripTypeScriptTypes } = await import('node:module');
  const source = await readFile(join(root, 'server/composables/request.ts'), 'utf8');
  let code = stripTypeScriptTypes(source);
  for (const [specifier, file] of [
    ['../shared/api/generated/routes', routeModule],
    ['../shared/api/request', 'server/shared/api/request.ts'],
    ['./browser-transport', 'server/composables/browser-transport.ts'],
    ['./session-context', 'server/composables/session-context.ts'],
  ]) code = code.replaceAll(JSON.stringify(specifier), JSON.stringify(pathToFileURL(join(root, file)).href));
  return import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`);
}
