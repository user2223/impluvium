import { cli, required, stringOption } from '../ci/common.mjs';
import { checkRelease } from './delivery.mjs';

await cli(import.meta.url, `Usage: node tools/release/check.mjs [--root DIR] --artifacts DIR --run FILE
Verify all Linux delivery artifacts against an independent successful CI run inventory without writing files.
See tools/release/README.md for the directory and run inventory formats.`, {
  root: stringOption, artifacts: stringOption, run: stringOption,
}, async options => {
  required(options, 'artifacts', 'run');
  console.log(await checkRelease({ root: options.root ?? '.', artifacts: options.artifacts, runFile: options.run }));
  return [];
});
