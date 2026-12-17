<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Chunk sources

`impluvium_engine::source::Source` accepts a manifest ID, chunk ID, hash
algorithm, expected length and the operation's cancellation token. One fetch
buffers at most the expected payload length and returns exactly that many
bytes on success. A source may be shared across concurrent fetches. The
transfer pipeline checks the chunk hash before writing any returned bytes.

`impluvium_client::source::HttpSource` fetches whole chunks through the direct
Hyper transport. It uses the shared platform verifier, configured user roots,
response head limits, identity content coding and depot redirect rules.
Response fields cannot increase the byte budget. The adapter counts the body
bytes even when a `Content-Length` is present. The protocol advertises an
`ETag` for a chunk. The transfer pipeline uses the ID from the manifest to
verify the hash.

The initial ticket comes from a verified `OpenDownload` response for the
source's trust context. The source intersects the authenticated depot endpoints
with the current configured origins and defaults to allowing only the server
origin. The source checks the allowlist and trust state before dialing and
again after the sender is ready. An origin update or renewal waits for any
dial already started and for authenticated connections to close, including
the HTTP/2 writer after cancellation or timeout. The source follows at most
five redirect hops, each to an approved endpoint on the original depot origin
with both chunk route identifiers intact and a valid `Location` field. Depot
GETs send only the depot ticket.
The caller's renewal callback returns a verified `RefreshTicket` reply for
the original version on the same trust context. An `OpenDownload` reply
requires constructing a new source with its own endpoints. A pinned trust
stop prevents further credential use. An unavailable platform verifier
prevents construction of the underlying HTTP transport.

Each connection has a 10-second setup limit and a 30-second limit for the
final response head. A response body has a 30-second idle limit that resets
when payload bytes arrive. State lock admission and ticket renewal each
have a 30-second limit. Concurrent fetches share a pending renewal result
and bound their own wait. The callback runs with the session lock released,
so origin updates can proceed. Cancellation interrupts a pending renewal.
The transfer pipeline owns retry counts, backoff, jitter, the overall
no-progress limit and proactive refresh at half the ticket lifetime.

| Result | Condition |
|---|---|
| `Retryable` with `Connection` | Connection failure or reset. |
| `Retryable` with `ConnectTimeout`, `HeaderTimeout` or `IdleTimeout` | The corresponding request deadline elapsed. |
| `Retryable` with `AdmissionTimeout` or `RenewalTimeout` | The state lock deadline or renewal deadline elapsed. |
| `Retryable` with `LengthMismatch` | The chunk exceeded its budget, ended early or completed at the wrong length. The pipeline applies its integrity retry budget. |
| `Retryable` with `RateLimited` | 429, or 503 with a checked `RATE_LIMITED` reason. |
| `Retryable` with `ServerStarting` | 503 with a checked `SERVER_STARTING` reason. |
| `Retryable` with `Unavailable` | Checked transient errors such as `unavailable`, or malformed or missing checked bodies on 502, 503 or 504. |
| `Retryable` with `InvalidResponse` | An unexpected success status without a checked error body, or a malformed error body without a specific status fallback. |
| `TicketRenewalNeeded` | A checked `unauthenticated` response, including `TICKET_EXPIRED`, invokes the callback once and retries the GET. This result is returned if the retried GET is still unauthenticated or the callback reports that it needs a ticket. |
| `CredentialRenewalNeeded` | The callback reports that it needs API credentials. |
| `ReopenDownload` | Checked `TICKET_SCOPE`, or the renewal callback returned an `OpenDownload` reply. |
| `Permanent(AccessDenied)` | A checked `permission_denied` response without a reopen action. |
| `NotFound` | A checked `not_found` response. |
| `LibraryChanged` | Checked `LIBRARY_CHANGED`, or renewal reports a different manifest set. Either result stops all later fetches on this source. |
| `Permanent` | Invalid request, forbidden redirect, trust failure or another non-retryable response. |
| `Cancelled` | The operation's cancellation token was set during or before the fetch. |

A retryable HTTP status uses a single valid integer `Retry-After` header of
at most 86,400 seconds when present. Rate limiting can also carry a checked
nonzero delay in `ErrorInfo`, used when the header has no valid delay. Oversized heads,
forbidden redirects and unsupported content coding take precedence over
error status and body classification. A malformed 401 body leaves the
ticket and API credentials untouched. Checked error codes and reasons take
precedence over HTTP status fallback.

See the [depot HTTP API](../protocol/spec/tickets.md#7-depot-http-api),
[transport rules](../protocol/spec/transport.md) and
[error body rules](../protocol/spec/errors.md#6-responses-without-a-valid-error-body).
