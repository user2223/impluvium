// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

// CI-only semantic check. Every generated file and every DTO is an explicit root.
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkBoundaries, sourceFiles } from './check-boundaries.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
try {
  await checkBoundaries();
  const generated = (await sourceFiles(join(root, 'server/shared/api/generated'))).filter((file) => file.endsWith('.ts'));
  if (generated.length !== 2) throw new Error('The registry client must export routes.ts and index.ts. Run cargo xtask api-routes.');
  const shapes = (await sourceFiles(join(root, 'server/shared/api/shapes'))).filter((file) => file.endsWith('.ts'));
  const ts = createRequire(join(root, 'server/package.json'))('typescript');
  const program = ts.createProgram({
    rootNames: [...generated, ...shapes],
    options: {
      strict: true, noEmit: true, types: [], skipLibCheck: false,
      target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext,
      moduleResolution: ts.ModuleResolutionKind.Bundler,
      lib: ['lib.esnext.d.ts', 'lib.dom.d.ts', 'lib.dom.iterable.d.ts'],
    },
  });
  for (const file of [...generated, ...shapes]) {
    if (!program.getSourceFile(file)) throw new Error(`Compiler omitted generated source: ${file}`);
  }
  const diagnostics = ts.getPreEmitDiagnostics(program);
  if (diagnostics.length) throw new Error(ts.formatDiagnosticsWithColorAndContext(diagnostics, {
    getCurrentDirectory: () => root,
    getCanonicalFileName: (file) => file,
    getNewLine: () => '\n',
  }));
  console.log(`Strict registry client check passed for ${generated.length} generated modules and ${shapes.length} DTO modules.`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
