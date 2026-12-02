import { readFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { checkBoundaries } from '../web-api/check-boundaries.mjs';
import { filesBelow, rootDirectory } from '../web-api/files.mjs';
import { readNitroInventory, registryHandlers, registryInventoryFile } from '../web-api/nitro-inventory.mjs';

try {
  const args = process.argv.slice(2);
  if (args.length !== 0 && (args.length !== 2 || args[0] !== '--root')) {
    throw new Error('Usage: node tools/ci/check-api-routes.mjs [--root DIRECTORY]');
  }
  const root = args.length ? resolve(args[1]) : rootDirectory;
  await checkBoundaries(root);
  const inventory = await readNitroInventory(root);
  const registry = JSON.parse(await readFile(join(root, registryInventoryFile), 'utf8'));
  const directory = join(root, 'server/shared/api/generated');
  const files = (await filesBelow(directory)).map((file) => file.slice(directory.length + 1));
  if (JSON.stringify(files) !== JSON.stringify(['index.ts', 'inventory.json', 'routes.ts', 'sockets.ts'])) {
    throw new Error('Generated registry file set differs. Run cargo xtask api-routes.');
  }
  const matched = registryHandlers(inventory, registry);
  console.log(`${inventory.handlers.length} Nitro handlers and ${inventory.redirectRules.length} redirect rule checked; ${matched.length} registry routes and sockets matched.`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
