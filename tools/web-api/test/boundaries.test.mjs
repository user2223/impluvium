// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import assert from 'node:assert/strict';
import test from 'node:test';
import { checkBoundaries, checkImportBoundary, moduleImports, finalConsumers, sourceDirectories, consumerManifestDirectory, readConsumerManifests } from '../check-boundaries.mjs';

test('the removed API is forbidden for every source, and the registry remains available to Nitro', () => {
  const final = 'server/shared/api/generated/routes.ts';
  const removed = 'server/shared/api/transition/generated/routes.ts'; // Removed API fixture input.
  for (const file of [final, 'server/pages/Example.vue', 'server/server/middleware/00.spa.ts']) {
    assert.throws(() => checkImportBoundary(file, removed), /Removed API reference/);
  }
  assert.doesNotThrow(() => checkImportBoundary('server/server/middleware/00.spa.ts', final));
  assert.throws(() => checkImportBoundary('server/app.vue', 'server/server/api/v1/index.get.ts'), /Backend import/);
});

test('import scanning covers type, value, re-export and dynamic imports', () => {
  assert.deepEqual(moduleImports(`
    import type * as S from "../shapes";
    import { apiRoutes } from "./transition/generated/routes";
    export * from "./routes";
    export { Value } from "./value";
    import("./dynamic");
    import "./side-effect";
    // import "./comment";
  `), ['../shapes', './transition/generated/routes', './routes', './value', './dynamic', './side-effect']);
});

test('repository API imports are closed and isolated', async () => {
  assert.ok(await checkBoundaries() > 2);
});

test('removed API paths and tooling references fail the boundary', async () => {
  await fixture(async ({ root, put, remove }) => {
    await put('server/composables/transition-request.ts'); // Removed API fixture input.
    await assert.rejects(checkBoundaries(root), /Removed API path/);
    await remove('server/composables/transition-request.ts'); // Removed API fixture input.
    await put('tools/web-api/test/wrapper.mjs', 'import { compiler } from "../transition/compiler.mjs";');
    await assert.rejects(checkBoundaries(root), /Removed API import.*wrapper/);
    await remove('tools/web-api/test/wrapper.mjs');
    await put('.gitea/workflows/ci.yml', 'run: node tools/web-api/transition/generate.mjs');
    await assert.rejects(checkBoundaries(root), /Removed API reference.*ci\.yml/);
  });
});

test('tooling TypeScript imports and executable test-loader paths cannot name the removed API', async () => {
  await fixture(async ({ root, put, remove }) => {
    const contract = 'tools/ci/fixtures/registry-api-types.ts';
    const loader = 'tools/web-spa/test/contract-loader.mjs';
    await put(contract, 'import type { Dto } from "../../../server/shared/api/transition/generated/dtos";');
    await assert.rejects(checkBoundaries(root), /Removed API reference.*registry-api-types/);
    await remove(contract);
    await put(loader, 'readFile(new URL("../../web-api/transition/generate.mjs", import.meta.url));');
    await assert.rejects(checkBoundaries(root), /Removed API file reference.*contract-loader/);
    await put(loader, 'readFile(new URL("./fixtures/sample.json", import.meta.url));');
    await checkBoundaries(root);
  });
});

test('a removed imported DTO file breaks import closure and restoration passes', async () => {
  const { mkdir, mkdtemp, rm, writeFile } = await import('node:fs/promises');
  const { tmpdir } = await import('node:os');
  const { join } = await import('node:path');
  const root = await mkdtemp(join(tmpdir(), 'registry-imports-'));
  const generated = join(root, 'server/shared/api/generated');
  const shapes = join(root, 'server/shared/api/shapes');
  try {
    await mkdir(generated, { recursive: true });
    await mkdir(shapes, { recursive: true });
    await mkdir(join(root, 'server/composables'), { recursive: true });
    await mkdir(join(root, consumerManifestDirectory), { recursive: true });
    await writeFile(join(root, consumerManifestDirectory, 'sample.json'), JSON.stringify({ area: 'sample', consumers: [] }));
    for (const name of ['request.ts', 'browser-transport.ts']) {
      await writeFile(join(root, 'server/composables', name), 'export {};');
    }
    await writeFile(join(generated, 'routes.ts'), 'import type * as S from "../shapes";\nexport type Info = S.ServerInfo;\n');
    await writeFile(join(shapes, 'index.ts'), 'export type { ServerInfo } from "./ServerInfo";\n');
    const dto = join(shapes, 'ServerInfo.ts');
    await writeFile(dto, 'export type ServerInfo = { name: string };\n');
    await checkBoundaries(root);
    await rm(dto);
    await assert.rejects(checkBoundaries(root), /Missing imported module/);
    await writeFile(dto, 'export type ServerInfo = { name: string };\n');
    await checkBoundaries(root);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

async function fixture(run) {
  const { mkdir, mkdtemp, rm, symlink, writeFile } = await import('node:fs/promises');
  const { tmpdir } = await import('node:os');
  const { dirname, join } = await import('node:path');
  const root = await mkdtemp(join(tmpdir(), 'api-boundaries-'));
  const put = async (file, source = 'export {};') => {
    await mkdir(dirname(join(root, file)), { recursive: true });
    await writeFile(join(root, file), source);
  };
  try {
    for (const file of [
      'server/composables/request.ts',
      'server/composables/browser-transport.ts', 'server/shared/api/client.ts',
    ]) await put(file);
    for (const file of finalConsumers) await put(file);
    await put(`${consumerManifestDirectory}/sample.json`, JSON.stringify({ area: 'sample', consumers: [...finalConsumers] }));
    await run({
      root, put,
      remove: (file) => rm(join(root, file)),
      link: (target, file) => symlink(join(root, target), join(root, file)),
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

test('every UI directory and the application entry enforce the final consumer allowlist', async () => {
  for (const name of [...sourceDirectories.filter((directory) => directory !== 'server').map((directory) => `${directory}/Example.vue`), 'app.vue']) {
    await fixture(async ({ root, put }) => {
      await put(`${consumerManifestDirectory}/sample.json`, JSON.stringify({ area: 'sample', consumers: [] }));
      await put(`server/${name}`, 'import { $registryFetch } from "~/composables/request";');
      await assert.rejects(checkBoundaries(root), /not allowlisted/);
    });
  }
});

test('all supported aliases resolve registry imports and reject removed references, including dynamic imports and re-exports', async () => {
  for (const prefix of ['~/', '@/', '~~/', '@@/', '#shared/']) {
    const final = `${prefix}${prefix === '#shared/' ? '' : 'shared/'}api/client`;
    const transition = `${prefix}${prefix === '#shared/' ? '' : 'shared/'}api/transition/client`;
    await fixture(async ({ root, put }) => {
      for (const consumer of finalConsumers) {
        await put(consumer, `export * from "${final}";`);
        await checkBoundaries(root);
        await put(consumer, `import("${transition}");`);
        await assert.rejects(checkBoundaries(root), /Removed API reference/);
        await put(consumer);
      }
      await put('server/pages/Example.vue', `import("${final}");`);
      await assert.rejects(checkBoundaries(root), /not allowlisted/);
    });
  }
});

test('unrecognised aliases cannot hide API paths', async () => {
  for (const specifier of ['~api/client', '#api/client', '$root/shared/api/client', '@shared/api/client', '@api/client', '#shared-api/client']) {
    await fixture(async ({ root, put }) => {
      await put('server/pages/Example.vue', `import "${specifier}";`);
      await assert.rejects(checkBoundaries(root), /Unsupported API alias/);
    });
  }
});

test('missing adapters fail even when nothing imports them', async () => {
  for (const adapter of ['request.ts', 'browser-transport.ts']) {
    await fixture(async ({ root, remove }) => {
      await checkBoundaries(root);
      await remove(`server/composables/${adapter}`);
      await assert.rejects(checkBoundaries(root), /ENOENT/);
    });
  }
});

test('relative imports, neutral bridges and Nuxt auto-imports obey the same boundaries', async () => {
  await fixture(async ({ root, put }) => {
    await put('server/pages/Example.vue', 'export * from "../composables/request";');
    await assert.rejects(checkBoundaries(root), /not allowlisted/);
    await put('server/pages/Example.vue', '$registryFetch("GET /api/v1");');
    await assert.rejects(checkBoundaries(root), /not allowlisted/);
    await put('server/pages/Example.vue');
    await put('server/components/ApplicationLogo.vue', '$apiFetch("GET /api/v1");');
    await assert.rejects(checkBoundaries(root), /Removed API reference/);
    await put('server/components/ApplicationLogo.vue');
    await put('server/shared/api/error.ts', 'export * from "./client";');
    await assert.rejects(checkBoundaries(root), /namespace crossing/);
  });
});


test('literal template and CommonJS imports cannot bypass boundaries', async () => {
  await fixture(async ({ root, put }) => {
    await put('server/pages/Example.vue', 'import(`~/shared/api/client`);');
    await assert.rejects(checkBoundaries(root), /not allowlisted/);
    await put('server/pages/Example.vue', 'require("@@/shared/api/transition/client");');
    await assert.rejects(checkBoundaries(root), /Removed API reference/);
  });
});

test('import-like log strings are ignored while escaped module specifiers are resolved', async () => {
  assert.deepEqual(moduleImports('console.log(`Failed to import from ${data}`); const text = "import \\\"./hidden\\\"";'), []);
  await fixture(async ({ root, put }) => {
    await put('server/pages/Example.vue', 'import "\\u007e/composables/requ\\u0065st";');
    await assert.rejects(checkBoundaries(root), /not allowlisted/);
  });
});

test('JavaScript extensions and extensionless imports resolve to source before checking permissions', async () => {
  for (const extension of ['', '.js', '.mjs', '.cjs']) {
    await fixture(async ({ root, put }) => {
      await put('server/pages/Example.vue', `export * from "~/composables/request${extension}";`);
      await assert.rejects(checkBoundaries(root), /not allowlisted/);
      await put('server/pages/Example.vue');
      await put('server/components/ApplicationLogo.vue', `import "~/composables/transition-request${extension}";`);
      await assert.rejects(checkBoundaries(root), /Removed API reference/);
    });
  }
  for (const [extension, source] of [['.js', '.ts'], ['.js', '.tsx'], ['.js', '.vue'], ['.mjs', '.mts'], ['.cjs', '.cts'], ['', '.vue']]) {
    await fixture(async ({ root, put }) => {
      await put(`server/utils/legacy${source}`, 'export * from "~/composables/transition-request";');
      await put('server/components/ApplicationLogo.vue', `import * as legacy from "~/utils/legacy${extension}";`);
      await assert.rejects(checkBoundaries(root), /Removed API reference/);
    });
  }
});

test('template interpolation expressions recursively expose dynamic imports', async () => {
  const target = '~/shared/api/transition/generated/routes'; // Removed API fixture input.
  const sources = [
    'const text = `${(await import("~/shared/api/transition/generated/routes")).apiRoutes}`;',
    'const text = `outer ${`inner ${(await import("~/shared/api/transition/generated/routes")).apiRoutes}`}`;',
    'const text = `${({ text: "}", /* } */ routes: (await import("~/shared/api/transition/generated/routes")).apiRoutes }).routes}`;',
  ];
  for (const source of sources) {
    assert.deepEqual(moduleImports(source), [target]);
    await fixture(async ({ root, put }) => {
      await put('server/components/ApplicationLogo.vue', source);
      await assert.rejects(checkBoundaries(root), /Removed API reference/);
    });
  }
  assert.deepEqual(moduleImports('const text = `import("./text") \\${import("./escaped")}`;'), []);
});

test('a binding named from does not hide the module specifier', async () => {
  assert.deepEqual(moduleImports(`
    import type { RegistryOptions as from } from "~/shared/api/client";
    import from from "./default";
    export { from as options } from "./forward";
  `), ['~/shared/api/client', './default', './forward']);
  await fixture(async ({ root, put }) => {
    await put('server/pages/Example.vue', 'import type { RegistryOptions as from } from "~/shared/api/client";');
    await assert.rejects(checkBoundaries(root), /not allowlisted/);
  });
});

test('final consumers cannot reach transition exports through re-export chains', async () => {
  for (const bridge of [
    'export { $apiFetch as legacy } from "~/composables/transition-request";',
    'export * from "~/composables/transition-request";',
    'export * as legacy from "~/composables/transition-request";',
    'import { $apiFetch as legacy } from "~/composables/transition-request"; export { legacy };',
    'import { $apiFetch as from } from "~/composables/transition-request"; export { from as legacy };',
    'import * as legacy from "~/composables/transition-request"; export { legacy };',
    'import { $apiFetch as fetch } from "~/composables/transition-request"; export const legacy = fetch;',
    'import { $apiFetch as fetch } from "~/composables/transition-request"; const legacy = fetch; export default legacy;',
    'import type { ApiOptions } from "~/shared/api/transition/client"; export type Legacy = ApiOptions;',
  ]) {
    await fixture(async ({ root, put }) => {
      await put('server/utils/legacy.ts', bridge);
      await put('server/utils/forward.ts', 'export * from "./legacy.js";');
      await put('server/components/ApplicationLogo.vue', 'import * as bridge from "~/utils/forward";');
      await assert.rejects(checkBoundaries(root), /Removed API reference/);

    });
  }
});

test('unallowlisted consumers cannot reach final exports through approved consumers', async () => {
  for (const bridge of [
    'export { RegistryOptions as Options } from "~/shared/api/client";',
    'export * from "~/shared/api/client";',
    'import type { RegistryOptions as Options } from "~/shared/api/client"; export type { Options };',
  ]) {
    await fixture(async ({ root, put }) => {
      await put('server/components/ApplicationLogo.vue', bridge);
      await put('server/layouts/default.vue', 'export * from "~/components/ApplicationLogo.vue";');
      await put('server/pages/Example.vue', 'import type { Options } from "~/layouts/default.vue";');
      await assert.rejects(checkBoundaries(root), /not allowlisted/);
    });
  }
});

test('cyclic re-export chains terminate and removed imports fail', async () => {
  await fixture(async ({ root, put }) => {
    await put('server/utils/first.ts', 'export * from "./second";');
    await put('server/utils/second.ts', 'export * from "./first";');
    await put('server/components/ApplicationLogo.vue', 'import * as bridge from "~/utils/first";');
    await checkBoundaries(root);
    await put('server/utils/second.ts', 'export * from "./first"; export * from "~/composables/transition-request";');
    await assert.rejects(checkBoundaries(root), /Removed API reference/);

  });
});

test('exporting a call result does not forward the imported API binding', async () => {
  for (const declaration of [
    'export const result = fetch("GET /api/v1");',
    'const result = fetch("GET /api/v1"); export { result };',
    'export default fetch("GET /api/v1");',
  ]) {
    await fixture(async ({ root, put }) => {
      await put('server/components/ApplicationLogo.vue', `import { $registryFetch as fetch } from "~/composables/request"; ${declaration}`);
      await put('server/utils/result.ts', 'import * as result from "~/components/ApplicationLogo.vue";');
      await checkBoundaries(root);
    });
  }
});

test('an area manifest authorizes only its listed files and is reloaded on every check', async () => {
  await fixture(async ({ root, put, remove }) => {
    await put('server/pages/Example.vue', '$registryFetch("GET /api/v1");');
    await assert.rejects(checkBoundaries(root), /not allowlisted/);
    await put(`${consumerManifestDirectory}/additional.json`, JSON.stringify({ area: 'additional', consumers: ['server/pages/Example.vue'] }));
    await checkBoundaries(root);
    await put('server/pages/Other.vue', '$registryFetch("GET /api/v1");');
    await assert.rejects(checkBoundaries(root), /not allowlisted.*Other/);
    await remove('server/pages/Other.vue');
    await put('server/pages/Example.vue', 'import "~/shared/api/transition/client";');
    await assert.rejects(checkBoundaries(root), /Removed API reference/);
    await remove(`${consumerManifestDirectory}/additional.json`);
    await put('server/pages/Example.vue', '$registryFetch("GET /api/v1");');
    await assert.rejects(checkBoundaries(root), /not allowlisted/);
  });
});

test('consumer manifests reject malformed schemas and mismatched area names', async () => {
  for (const manifest of [null, [], {}, { area: 'other', consumers: [] },
    { area: 'additional', consumers: 'all' }, { area: 'additional', consumers: [], extra: true }]) {
    await fixture(async ({ root, put }) => {
      await put(`${consumerManifestDirectory}/additional.json`, JSON.stringify(manifest));
      await assert.rejects(readConsumerManifests(root), /Invalid final consumer manifest/);
    });
  }
  await fixture(async ({ root, put }) => {
    await put(`${consumerManifestDirectory}/additional.json`, '{');
    await assert.rejects(readConsumerManifests(root), SyntaxError);
  });
});

test('consumer manifests reject invalid filenames, directories and an empty manifest directory', async () => {
  for (const name of ['Additional.json', 'additional.txt', 'additional.json/nested.json']) {
    await fixture(async ({ root, put }) => {
      await put(`${consumerManifestDirectory}/${name}`, '{}');
      await assert.rejects(readConsumerManifests(root), /Invalid final consumer manifest/);
    });
  }
  await fixture(async ({ root, remove }) => {
    await remove(`${consumerManifestDirectory}/sample.json`);
    await assert.rejects(readConsumerManifests(root), /Missing final consumer manifests/);
  });
});

test('consumer manifests reject duplicate ownership within and across areas', async () => {
  await fixture(async ({ root, put }) => {
    const file = 'server/pages/Example.vue';
    await put(file);
    await put(`${consumerManifestDirectory}/additional.json`, JSON.stringify({ area: 'additional', consumers: [file, file] }));
    await assert.rejects(readConsumerManifests(root), /Duplicate final consumer/);
    await put(`${consumerManifestDirectory}/additional.json`, JSON.stringify({ area: 'additional', consumers: [file] }));
    await put(`${consumerManifestDirectory}/other.json`, JSON.stringify({ area: 'other', consumers: [file] }));
    await assert.rejects(readConsumerManifests(root), /Duplicate final consumer/);
  });
});

test('consumer manifests reject a symlink spelling of a source owned by another area', async () => {
  await fixture(async ({ root, put, link }) => {
    const source = 'server/pages/Example.vue';
    await put(source);
    await put('server/shared/placeholder.ts');
    await put(`${consumerManifestDirectory}/additional.json`, JSON.stringify({ area: 'additional', consumers: [source] }));
    await checkBoundaries(root);
    await link(source, 'server/pages/Alias.vue');
    await link('server/pages', 'server/shared/Alias');
    for (const consumer of ['server/pages/Alias.vue', 'server/shared/Alias/Example.vue']) {
      await put(`${consumerManifestDirectory}/other.json`, JSON.stringify({ area: 'other', consumers: [consumer] }));
      await assert.rejects(readConsumerManifests(root), /Final consumer path uses a symlink/);
    }
  });
});

test('consumer manifests require canonical UI source paths and existing files', async () => {
  for (const file of [null, 1, '../Example.vue', '/server/pages/Example.vue', 'server/pages/../Example.vue',
    'server//pages/Example.vue', 'server/pages/./Example.vue', 'server/pages/*.vue', 'server/pages/[bad*]/index.vue',
    'server/pages/Example.vue ', 'server\\pages\\Example.vue', 'server/server/handler.ts',
    'server/shared/api/client.ts', 'server/pages/Example.json']) {
    await fixture(async ({ root, put }) => {
      await put(`${consumerManifestDirectory}/additional.json`, JSON.stringify({ area: 'additional', consumers: [file] }));
      await assert.rejects(readConsumerManifests(root), /Invalid final consumer path/);
    });
  }
  await fixture(async ({ root, put }) => {
    const files = [
      'server/pages/sample/[id]/index.vue',
      'server/pages/sample/groups/[id].vue',
      'server/pages/sample/authorize/[id].vue',
    ];
    await put(`${consumerManifestDirectory}/additional.json`, JSON.stringify({ area: 'additional', consumers: files }));
    await assert.rejects(readConsumerManifests(root), /Missing final consumer/);
    for (const file of files) await put(file, '$registryFetch("GET /api/v1");');
    await checkBoundaries(root);
  });
});
