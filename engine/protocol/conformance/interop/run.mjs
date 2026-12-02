// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../../", import.meta.url));
function run(command, args) {
  const result = spawnSync(command, args, { cwd: root, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

const build = spawnSync("cargo", ["build", "--locked", "--offline", "-p", "impluvium-protocol",
  "--example", "protocol-interop", "--message-format=json"], { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
if (build.error) throw build.error;
process.stderr.write(build.stderr);
if (build.status !== 0) {
  process.stderr.write(build.stdout);
  process.exit(build.status ?? 1);
}
const artifacts = build.stdout.trim().split("\n").map((line) => JSON.parse(line));
const executable = artifacts.find((item) => item.reason === "compiler-artifact" &&
  item.target.name === "protocol-interop" && item.executable)?.executable;
if (typeof executable !== "string") throw new Error("Cargo did not report the interop peer executable");
// Cargo's reported path also works with a container-specific target directory.
writeFileSync(new URL("./dist/peer.json", import.meta.url), JSON.stringify(executable));
run(process.execPath, ["--test", "engine/protocol/conformance/interop/dist/interop.test.js",
  "engine/protocol/conformance/interop/test/corpus.test.mjs"]);
