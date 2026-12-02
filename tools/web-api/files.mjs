import { readdir } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const rootDirectory = resolve(dirname(fileURLToPath(import.meta.url)), '../..');

export async function filesBelow(directory) {
  const entries = await readdir(directory, { withFileTypes: true }).catch((error) => {
    if (error.code === 'ENOENT') return [];
    throw error;
  });
  return (await Promise.all(entries.map((entry) => entry.isDirectory()
    ? filesBelow(join(directory, entry.name)) : [join(directory, entry.name)]))).flat().sort();
}
