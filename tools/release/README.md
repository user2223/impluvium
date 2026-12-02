# Linux release manifest

Run the tools with the repository's Node version. `--root` points to the checkout for the CI revision and defaults to the current directory. `--run` points to an independently collected CI run inventory. Collect the inventory for the selected run and attempt, verify the downloads against those CI records, and keep the inventory outside the artifact directory. The tools use that inventory as their source of provenance.

```sh
node tools/release/generate.mjs --artifacts downloads --run producer-run.json --output generated
node tools/release/check.mjs --artifacts delivery --run completed-run.json
```

For generation, `downloads` contains one directory per payload artifact. Each holds one regular file.

| Artifact | File |
| --- | --- |
| `server-image` | `server-image.tar` |
| `client-linux-deb` | a `.deb` file |
| `client-linux-rpm` | an `.rpm` file |
| `client-linux-appimage` | an `.AppImage` file |
| `third-party-licenses` | the license archive |
| `debug-symbols` | the symbol archive |

Use a new output directory for generation. It receives `release-manifest/release-manifest.json` and `sha256sums/SHA256SUMS` for separate upload. The completed `delivery` directory has the same six payload directories and both generated artifact directories. The checker reads this directory without changing it. The checksum list uses paths relative to that directory and covers the six payloads and the finished manifest.

The artifact and output paths must use real directory components. A concurrent rename can redirect a file open or write after path validation, and a directory swap restored before the second identity check can evade detection.

## Run inventory

The JSON inventory has `run_id` (a positive decimal string), `run_attempt` (a positive integer), `git_sha` (40 lowercase hex digits), `tag` (`null` for an ordinary run or the matching `v`-prefixed release tag), `conclusion`, and an `artifacts` array. Each artifact entry has `name`, `run_id`, and `run_attempt`. Each delivery entry also has `file` (a basename), `size` (positive byte count), and `sha256` (64 lowercase hex digits) for its downloaded file. Record the provenance of each artifact individually, including outputs from prior attempts if the CI listing includes them. Keep the inventory independent of the files passed to these tools. Object keys must be unique at every level of the inventory and manifest.

For generation, record the six payloads and use `null` while the run is in progress or `"success"` for a successful run. For verification, record all eight delivery artifacts and use `"success"`. Include the complete list of other CI outputs in the inventory. `protocol-schema-evidence`, `protocol-product-evidence`, and `server-image-evidence` are permitted in the inventory for the same attempt. `rust-image-smoke` is permitted with `"failure"`. Delivery requires a successful run.

## Manifest schema 1

The top-level fields are `schema` (the integer `1`), `version`, `tag`, `git_sha`, `ci`, `toolchains`, `image_digests`, `input_pins`, `artifacts`, `test_inputs`, and `planned_artifacts`. The product version comes from the workspace. `ci` contains `run_id` and `run_attempt`. The pin list supplies `toolchains` (`node`, `pnpm`, `rust_stable`, and `rust_nightly`), image digests, and the remaining version and checksum pins. Image and action pins are recorded by digest or commit, and download pins by version and checksum.

Each payload entry contains `name`, `kind`, `os`, `arch`, `file`, `size`, and `sha256`. The Linux target is `linux` and `x86_64`. The `test_inputs` array is reserved for test input records with `name`, `file`, `size`, and `sha256`. Linux sets it to an empty array. `planned_artifacts` lists `product-sources`, which the checker reports as planned. The current delivery contract accepts eight artifacts. The manifest uses generator-produced UTF-8 JSON with two-space indentation and a trailing newline. The checker verifies the exact manifest and checksum bytes against the delivery and run inventory.
