<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

# Reverse proxies for Connect

Keep the full `/api/v2/impluvium.v2.<Service>/<Method>` path when forwarding
unary POSTs. The server applies these limits to the complete HTTP body in
either codec. JSON whitespace, escape sequences and base64 expansion count
toward the limit. Transfer framing does not count. The server requires
identity content coding.

| Service | Methods | Request bytes | Success response bytes |
| --- | --- | ---: | ---: |
| AuthService | StartPairing, PollPairing, BeginSession, CompleteSession, RevokeSelf | 65,536 | 65,536 |
| DeviceService | ListDevices, RevokeDevice | 65,536 | 1,048,576 |
| LibraryService | ListLibrary, GetGame, ListVersions, GetVersion | 65,536 | 4,194,304 |
| DownloadService | OpenDownload, RefreshTicket | 65,536 | 2,097,152 |

`impluvium-server routes --json` exposes the same limits in the `connect`
inventory. Connect error bodies have a separate 65,536-byte budget. The
protocol specification also lists the [field sizes and element limits](../../engine/protocol/spec/limits.md#4-rpc-bodies)
that apply inside the body budget.

Both examples enforce the 65,536-byte request limit at the edge and use the
per-method response budgets for buffering. The protected server enforces the
total response wire size before it sends a success. Caddy's `response_buffers`
controls how much of the response it reads into memory before streaming. The
nginx `proxy_max_temp_file_size` directive bounds disk spill for each response.
Both proxies may stream beyond their buffering thresholds, so keep this
upstream restricted to the application. [Caddy buffering](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy#streaming)
and [nginx buffering](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_max_temp_file_size)
describe those settings.

Use the public TLS origin for `IMPLUVIUM_EXTERNAL_URL` and enter the edge
proxy's address or network in `IMPLUVIUM_TRUSTED_PROXIES`. These examples
assume a single proxy directly facing clients. They discard the incoming
`Forwarded` address chain and send the client address in `X-Forwarded-For`.
Replace the example upstream address with the application's private listener
address. [Server configuration](configuration.md)

## Caddy

Set `PUBLIC_HOST` in the Caddy environment to the public DNS name.
Set global or site timeouts appropriate to the deployment, including the
time allowed to read the request body. Keep the RPC response buffering
within the memory available at the expected concurrency.

```caddyfile
(impluvium_connect) {
    reverse_proxy 192.0.2.10:8080 {
        header_up -Forwarded
        header_up X-Forwarded-For {remote_host}
        response_buffers {args[0]}
        transport http {
            versions 1.1
            compression off
        }
    }
}

{$PUBLIC_HOST} {
    @rpc path /api/v2/*
    request_body @rpc {
        max_size 65536
    }

    @auth path /api/v2/impluvium.v2.AuthService/*
    handle @auth {
        import impluvium_connect 65536
    }
    @device path /api/v2/impluvium.v2.DeviceService/*
    handle @device {
        import impluvium_connect 1048576
    }
    @library path /api/v2/impluvium.v2.LibraryService/*
    handle @library {
        import impluvium_connect 4194304
    }
    @download path /api/v2/impluvium.v2.DownloadService/*
    handle @download {
        import impluvium_connect 2097152
    }

    handle {
        reverse_proxy 192.0.2.10:8080 {
            header_up -Forwarded
            header_up X-Forwarded-For {remote_host}
        }
    }
}
```

## nginx

Use this location inside the public TLS `server` block. Enable HTTP/2
there with `http2 on;`. Keep buffering and these limits scoped to Connect
so uploads, downloads and event streams can use their own contracts.
Keep response compression disabled for this location. On builds with the HTTP
gzip module, set `gzip off;` here if compression is enabled elsewhere.

```nginx
location ^~ /api/v2/ {
    client_max_body_size 64k;
    client_body_buffer_size 16k;
    client_body_temp_path /var/cache/nginx/connect-client 1 2;
    client_body_timeout 30s;

    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header Forwarded "";
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_request_buffering on;
    proxy_buffering on;
    proxy_temp_path /var/cache/nginx/connect-upstream 1 2;
    proxy_cache off;
    proxy_store off;
    proxy_next_upstream off;
    proxy_intercept_errors off;
    proxy_pass http://192.0.2.10:8080;

    location /api/v2/impluvium.v2.AuthService/ {
        proxy_max_temp_file_size 64k;
        proxy_pass http://192.0.2.10:8080;
    }
    location /api/v2/impluvium.v2.DeviceService/ {
        proxy_max_temp_file_size 1m;
        proxy_pass http://192.0.2.10:8080;
    }
    location /api/v2/impluvium.v2.LibraryService/ {
        proxy_max_temp_file_size 4m;
        proxy_pass http://192.0.2.10:8080;
    }
    location /api/v2/impluvium.v2.DownloadService/ {
        proxy_max_temp_file_size 2m;
        proxy_pass http://192.0.2.10:8080;
    }
}
```

Create the two temporary directories with write and traversal access for the
nginx worker account. Request bodies can spill into `connect-client` once
they exhaust the request buffer. Allow up to 64 KiB of temporary storage per
concurrent buffered request. Slow clients can cause upstream bodies to spill
into `connect-upstream` after the in-memory proxy buffers fill. Budget
`(64 KiB × concurrent Auth responses) + (1 MiB × concurrent Device responses)
+ (4 MiB × concurrent Library responses) + (2 MiB × concurrent Download
responses)`. Allow filesystem overhead and enough free inodes for the peak
concurrency. An upper bound for 100 concurrent Library calls is about 407 MiB
for both directions combined, before filesystem overhead. The temporary files
can contain credentials and should be accessible only to the proxy account.
[nginx temporary request files](https://nginx.org/en/docs/http/ngx_http_core_module.html#client_body_temp_path)
and [temporary upstream files](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_temp_path)
describe the paths.

Everything else, the web application and signing in included, needs a second location. Without
`X-Forwarded-For` all visitors look like one address and share one
[limit for signing in](start.md#the-first-administrator).

```nginx
location / {
    client_max_body_size 32m;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header Forwarded "";
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_pass http://192.0.2.10:8080;
}
```

Open pages keep a request to `/api/v1/events` running, over which the server tells them that something has
changed. It asks nginx not to buffer the answer and sends a comment every 25 seconds, so the usual timeout of a
minute does not end it. If another proxy holds the events back, the pages still load anew every 30 seconds.

## Errors generated at the edge

Pass the application's Connect error status, content type and body through
unchanged. The application returns `resource_exhausted` with a Connect JSON
body for an oversized request. The proxy can reject the same body with an
HTTP 413 before the application responds.

A proxy 413, 429 or 502 can carry an empty body or an HTML page. Clients treat
413 as a size failure and avoid retrying the same body. For 429 they honour
a valid decimal `Retry-After` value in seconds, up to 86,400, and otherwise
use backoff. For 502 they treat the server as unavailable and apply bounded
backoff. These responses, as well as malformed JSON or an unexpected content
type, preserve credentials. [Client error rules](../../engine/protocol/spec/errors.md#6-responses-without-a-valid-error-body)

## CI verification

Run the normal server Rust tests for direct HTTP/1.1 and HTTP/2 prior-knowledge
coverage. In the server job, add `--exclude impluvium-client` to the
`clippy-ratchet.mjs` command because Cargo also compiles the test client
workspace crate. Keep the regular server test baseline invocation.

The workspace dependency contract also needs a reviewed recapture for the
server HTTP transport and test dependencies. Capture both the publicly
reachable comparison base and the current source. Review the declaration
changes and resolved paths before updating the contract.
[Protocol contract recapture](../../tools/ci/README.md#rebuilding-the-compact-contract)

The protocol HTTP matrix is a prerequisite for the separate proxy test. Its
Linux job runs `engine/protocol/conformance/http/prepare-proxies.sh` to
prepare checksum-pinned Caddy 2.10.2 and nginx 1.28.0. Use its shared
`IMPLUVIUM_HTTP_PROXY_BIN_DIR` environment registration and add these
commands after binary preparation. The nginx test loads the location block
shown above with test listener and temporary paths. Each proxy runs over
loopback on an ephemeral port. The test needs neither a database nor a
container daemon.

```sh
mkdir -p /work/results/http/server-http
report=/work/results/http/server-http/tests.txt
cargo test --locked --offline -p server-http --lib -- \
    --ignored --exact connect::tests::proxy::reverse_proxy_wire_matrix \
    > "$report" 2>&1 || { cat "$report"; exit 1; }
cat "$report"
grep -q '^test result: ok\. 1 passed;' "$report"
```
