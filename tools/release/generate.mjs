import { cli, required, stringOption } from '../ci/common.mjs';
import { generateRelease } from './delivery.mjs';

await cli(import.meta.url, `Usage: node tools/release/generate.mjs [--root DIR] --artifacts DIR --run FILE --output DIR
Generate the manifest and checksum artifacts in a new output directory.
Use the artifact directory and independent CI run inventory described in tools/release/README.md.`, {
  root: stringOption, artifacts: stringOption, run: stringOption, output: stringOption,
}, async options => {
  required(options, 'artifacts', 'run', 'output');
  await generateRelease({ root: options.root ?? '.', artifacts: options.artifacts, runFile: options.run, output: options.output });
  return [];
});
