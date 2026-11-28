// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

// CI-only semantic check. Generated modules, DTOs and the real wrapper are roots.
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkBoundaries, sourceFiles } from './check-boundaries.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
export const wrapperFiles = ['server/shared/api/client.ts', 'server/shared/api/request.ts', 'server/composables/request.ts'];

export async function checkRegistryTypes(extraRoots = []) {
  await checkBoundaries();
  const generated = (await sourceFiles(join(root, 'server/shared/api/generated'))).filter((file) => file.endsWith('.ts'));
  if (generated.length !== 2) throw new Error('The registry client must export routes.ts and index.ts. Run cargo xtask api-routes.');
  const shapes = (await sourceFiles(join(root, 'server/shared/api/shapes'))).filter((file) => file.endsWith('.ts'));
  const roots = [...generated, ...shapes, ...wrapperFiles.map((file) => join(root, file)),
    join(root, 'tools/ci/fixtures/registry-api-types.ts'), ...extraRoots];
  const ts = createRequire(join(root, 'server/package.json'))('typescript');
  const program = ts.createProgram({
    rootNames: roots,
    options: {
      strict: true, noEmit: true, types: [], skipLibCheck: false,
      allowImportingTsExtensions: true,
      target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext,
      moduleResolution: ts.ModuleResolutionKind.Bundler,
      lib: ['lib.esnext.d.ts', 'lib.dom.d.ts', 'lib.dom.iterable.d.ts'],
    },
  });
  for (const file of roots) {
    if (!program.getSourceFile(file)) throw new Error(`Compiler omitted registry source: ${file}`);
  }
  const diagnostics = ts.getPreEmitDiagnostics(program);
  if (diagnostics.length) throw new Error(ts.formatDiagnosticsWithColorAndContext(diagnostics, {
    getCurrentDirectory: () => root,
    getCanonicalFileName: (file) => file,
    getNewLine: () => '\n',
  }));
  return `Strict registry check passed for ${generated.length} generated modules, ${shapes.length} DTO modules and all ${wrapperFiles.length} wrapper modules.`;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  checkRegistryTypes().then((message) => console.log(message))
    .catch((error) => { console.error(error.message); process.exitCode = 1; });
}
