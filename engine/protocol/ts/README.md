<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Protocol TypeScript package

This private workspace package supplies generated protobuf-es messages and
service descriptions to protocol test tools. The root export includes every
generated schema and the representation helpers; individual generated modules
are also available through `impluvium-protocol/generated/*`.

Use protobuf-es for binary and ProtoJSON conversion: bytes become Base64 and
64-bit integers become decimal strings in ProtoJSON. `uint64FromDecimal`,
`uint64ToDecimal` and `uint64ToSafeNumber` make lossless representation changes
explicit. `bytesFromHex` and `bytesToHex` serve diagnostics and separately
specified DTOs. These helpers do not authenticate or validate protocol messages.

The Rust protocol crate owns the security implementation and protected input
path. This package supplies no signer, ticket service or security validator.
Web UI DTOs use the server's ts-rs bridge.

In a prepared container, install from the root lock with the directory filter
documented in `../../../pnpm-workspace.yaml`, then run `typecheck`, `build` and
`test`. The sibling `../conformance/interop` package tests both runtimes and
the shared raw corpus. Generated files are checked in; normal consumers do not
run generators. Changes to the schema use the common generation and drift check
described in `../README.md`.
