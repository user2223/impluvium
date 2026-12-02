<!--
SPDX-FileCopyrightText: 2026 the impluvium contributors
SPDX-License-Identifier: 0BSD
-->

# Linux HTTP contracts

`cases.rs` is the shared response table. The client library test executable
includes this directory directly. Each row runs with an explicit
Content-Length, without Content-Length, and with a fragmented streaming body,
over HTTP/1.1 and HTTP/2. The response body yields between frames. The observed
protocol must match the selected protocol.

The same table runs directly and behind Caddy and nginx. Direct and proxy
listeners use TLS with an ephemeral synthetic root, intermediate and leaf.
HTTP/2 over TLS uses ALPN. The direct matrix also exercises h2c prior
knowledge. Proxy-to-origin traffic uses HTTP/1.1 with buffering disabled.
Listeners use loopback and ephemeral ports.

There are two readers:

- The actual generated Connect client uses `Http::rpc` and the production
  `ProtectedTransport`. A probe outside the guard counts successful transport
  returns separately from entry into Connect's body/JSON/binary/error decoder.
  Rejected inputs must leave both counters at zero. Valid successes and checked
  RPC errors cross that boundary once. Known error details are checked and
  decoded separately, including a known revocation reason in the final detail
  slot. The probe also checks the length of the replacement body.
- `Http::get` drives the product GET ingress and its response limits. Fixture
  objects carry the same payloads as the generated RPCs and use the public
  protocol decoders to check their schemas. Separate discovery rows drive
  `Binding::discovery` and `CheckedBody::discovery` with valid JSON, an invalid
  product identifier and malformed JSON.

The two stacks under test are the product's two HTTP paths: the Connect
transport and the download/GET path. Both use the bounded Hyper ingress,
including the transport with the public name `ReqwestTransport`; reqwest is not
used on any product path, because its HTTP/1 header count limit cannot enforce
the required raw byte limit for each head, including informational heads.

The HTTP/2 boundary regression asserts the exact `headers_too_large` diagnostic
on both public paths and distinguishes overflow from unrelated stream errors.

The matrix observes each parsed head at ingress before the response guard runs.
It checks status, protocol, content coding and the presence and value of
Content-Length on both callers, including rejected responses. It also checks
the generated client's replacement body length after the guard.

Both readers make a valid follow-up request after every table entry. The table
covers exact byte/string/element/detail-count boundaries, element floods below
the byte budget, malformed wire/JSON, wrong types, singular duplicates, split
messages, JSON aliases and escaped keys, unknown extensions, hostile error
wrappers and details, invalid timestamps, excessive nesting, metadata overflow,
malformed revocation reasons, 413/429/502 HTML errors,
API redirects and wrong Content-Encoding on successes and errors. Existing
generated-client unit counterexamples detect removal of the guard or moving it
after decoding. Existing oneof cases use ServerEvent, since the RPC response
schemas have no oneof. Existing parser tests retain raw HTTP/1 informational
heads and exact HTTP/1 and HTTP/2 header boundaries. The oversized success and
error bodies extend valid payloads past the byte limit. In streaming modes the
origin holds the response open so a cap enforced only at EOF fails the test.

`reachable_environment_proxy_receives_no_request` repeats the direct table in
a child with all six uppercase/lowercase proxy variables set and both bypass
variables empty. The child reaches synthetic HTTPS and cleartext origins.
A reachable listener remains open in the parent and must receive no connection.

`chunk_redirects_recheck_each_target_on_both_http_versions` counts TCP accepts
and requests
for five redirects, rejection of the sixth, scheme/host/port changes, resource
changes and a target missing from the approved endpoint set. A foreign listener
must remain untouched. Existing transport vectors additionally cover HTTPS
downgrades and URL normalization.

## Trust and credentials

`pki.rs` generates all TLS keys at runtime using the already pinned certificate
generator. There are no real keys, imported certificate corpora or checked-in
private keys. Each of twelve trust cases starts a new process with an isolated
CA file and an empty CA directory before creating the platform verifier:
system CA, app CA, foreign CA, missing CA, expired leaf, wrong DNS name, IP SAN,
missing IP SAN, empty store, empty store with app CA, complete chain and missing
intermediate. A successful case reaches both public paths. A rejected handshake
must deliver no HTTP headers. A store with no roots fails with the typed shared
TLS initialization error before either path can connect. No AIA server is used
to repair an incomplete chain.

The credential integration tests exercise a verified physical API connection
and authenticated, signed OpenDownload responses. OpenDownload-only and
local-only approval both reject before depot contact. Both approvals permit
one depot request with the exact ticket. The access token appears only on the
OpenDownload requests. The same sequence checks HTTP/1.1 and HTTP/2 depot
requests, including local approval removal. The TLS API peer omits ALPN while the
HTTP/2 depot advertises h2, so cleartext prior knowledge must not alter either
selection. Malformed error responses
retain the pin and credential source; a new explicitly verified connection can
make the next successful request. The GOAWAY test retains a reachable listener
until the failed authenticated calls finish, exposing unintended reconnects.

Native Windows trust remains unavailable. The Linux tests of the typed Windows
failure and Windows path profile remain required, as do cross builds. Native
computer/user stores, normal user CA import, app roots, missing/foreign roots,
expiry, DNS/IP matching, AIA/chain handling, empty stores, redirects, direct
operation, response protection and credential release require native acceptance
before Windows activation. That acceptance must reject detected leaf revocation
while tolerating unknown status under the specified native policy. Linux's
platform verifier in this path does not check revocation or OCSP. These Linux
tests make no claim of native Windows acceptance.

## Build-container execution

The ordinary client suite expects 58 tests and zero doctests. The protocol
server and combined profiles expect 143 tests and three doctests. The protocol
core expects 125 tests and three doctests. The client and server each have one
proxy test selected separately by CI.

The existing Linux Rust job adds one blocking step. It installs a Caddy 2.10.2
release binary checked with SHA-512 and builds nginx 1.28.0 from a SHA-256-pinned
source archive using the job's compiler and OpenSSL. Both processes run in the
job container with runtime-generated certificate files and dynamic origin ports.
The direct test server uses the pinned `tokio-rustls` Linux dev dependency.

The proxy tests are ignored during the ordinary feature matrix and explicitly
required by the new step. Missing binaries, startup errors, missing test names
and failing cases all fail that step. Its client test runs both codecs, both
front-end protocols and all three origin framings behind both proxies. Its
server test runs the real protected Connect server behind both proxies over
HTTP/1.1 and h2c, with and without Content-Length, malformed JSON, wrong coding,
oversized input and valid recovery requests. The server's decode and handler
counters must not change on rejection. The HTTP/2 sender uses only Node's
built-in modules, already available in the job; it reports observed status,
content type and bounded response bytes. Logs are retained under the existing
product evidence upload.

```sh
bash engine/protocol/conformance/http/prepare-proxies.sh /tmp/impluvium-http-tools
export IMPLUVIUM_HTTP_PROXY_BIN_DIR=/tmp/impluvium-http-tools/bin
cargo test --locked --offline -p impluvium-client --lib
cargo test --locked --offline -p impluvium-client --lib -- --ignored --exact contract::reverse_proxy_contract_matrix
cargo test --locked --offline -p impluvium-protocol --features server --lib -- --ignored --exact connect::server::tests::reverse_proxy_request_guard
```

Tool archives and extracted sources stay outside the repository. The Caddy
archive checksum can be compared with the [official image build record](https://hub.docker.com/layers/library/caddy/2.10.2/images/sha256-d8c17a862962def15cde69863a3a463f25a2664942eafd7bdbf050e9c3116b83);
the nginx archive checksum is recorded by the [FreeBSD port update](https://lists.freebsd.org/archives/dev-commits-ports-main/2025-May/148243.html).
Neither upstream source nor binary is vendored or relicensed under `engine/`.
