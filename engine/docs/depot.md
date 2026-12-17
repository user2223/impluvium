<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Depot test fixture

`impluvium_testkit::depot::Server` serves HTTP/1.1 on an ephemeral loopback
port. Supply in-memory chunks grouped by manifest ID, synthetic ticket
verification keys, and a fixed verification time. The fixture verifies the
ticket and manifest scope before looking up the chunk. Successful requests
return the exact chunk or the requested single byte range with the headers
defined in the [depot HTTP spec](../protocol/spec/tickets.md#7-depot-http-api).
A Range field that fails the single satisfiable byte range check returns
HTTP 416 with `Content-Range: bytes */<chunk size>`.

Fault rules are one-shot. Startup faults match by one-based request index
before the method and ticket checks. For other faults, the first matching rule
in script order is consumed after the ticket, path, manifest scope and chunk
lookup succeed. Match by request index, chunk ID, or manifest and chunk IDs
with an optional authenticated ticket subject. Every dispatched request counts
toward the index, including rejected requests.

Concurrent requests can arrive in either order. When several manifests share
a chunk, key the rule by both manifest and chunk IDs. Add the ticket subject
when requests for the same manifest and chunk come from different subjects.
Send requests sequentially when asserting indexes or targeting a particular
request among identical requests. The request log records method, path,
authenticated ticket subject and all Range field values in dispatch order.

| Fault | Trigger | Observable effect |
|---|---|---|
| Stall | `Fault::Stall` | Sends the success headers and leaves the body pending even when the client half-closes. The connection stays open until `Server::release_stalls` is called or the server shuts down. |
| Stall after a prefix | `Fault::StallAfterPrefix` | Sends the success headers and all but the last body byte before waiting for release. |
| Connection reset | `Fault::Reset` | Aborts TCP before the response headers. |
| Truncated body | `Fault::Truncate` | Advertises the expected length, sends all but the last byte, then closes the response. |
| Overlong body | `Fault::Overlong` | Appends one zero byte and advertises the resulting length. |
| Bit flip | `Fault::BitFlip` | Flips the low bit of the first response byte while preserving the original length and ETag. |
| Unauthorized | `StatusFault::Unauthorized` | HTTP 401 with the invalid-token challenge. A naturally expired ticket also carries `TICKET_EXPIRED`. |
| Forbidden | `StatusFault::Forbidden` | HTTP 403 with `TICKET_SCOPE`. |
| Missing chunk | `StatusFault::NotFound` | HTTP 404. |
| Changed source | `StatusFault::LibraryChanged` | HTTP 409 with `LIBRARY_CHANGED`. |
| Rate limited | `StatusFault::RateLimited` | HTTP 429 with `RATE_LIMITED` and a seven-second retry hint. |
| Internal error | `StatusFault::Internal` | HTTP 500 with a request ID in the error detail. |
| Server starting | `StatusFault::ServerStarting` | HTTP 503 with `SERVER_STARTING` and `Retry-After: 7`. |
| Throttled service | `StatusFault::RateLimitedUnavailable` | HTTP 503 with `RATE_LIMITED` and a seven-second retry hint in both the header and error detail. |
| Insufficient storage | `StatusFault::InsufficientStorage` | HTTP 507 with a `resource_exhausted` error body. |
| Forbidden redirect | `Fault::ForbiddenRedirect` | HTTP 307 whose target is outside the depot route. |
