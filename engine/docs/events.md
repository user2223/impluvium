<!--
SPDX-FileCopyrightText: 2026 the impluvium contributors
SPDX-License-Identifier: 0BSD
-->

# Operation events, version 1

The operation has a bounded discrete event channel and a watch channel for
the latest progress. The event channel keeps notices in order and applies
backpressure while the consumer is reading. Cancellation wakes a producer
waiting for capacity. The terminal result has a reserved slot and is also
returned by `join`, which can close the event receiver and wait without
draining notices. A consumer that reads through completion sees exactly one
`result`, followed by the end of the stream.

The caller supplies a Tokio runtime handle and keeps the runtime alive until
`join` returns. File work runs on that handle's blocking pool with bounded
active and queued jobs. Admission reports `blocking_queue_full` when the
limit is reached. The operation token is checked before admission, before
starting a queued job and between blocking steps. Owned blocking jobs are
joined before completion, including after cancellation or panic. If an
operation would succeed, its first unobserved job error becomes the terminal
failure. A caller that receives a job error can handle it and retry. Other
associated work must be joined by the operation before returning.

## JSON Lines

Each CLI record on stdout is one UTF-8 JSON object with `"v":1` and a string
`type`. A consumer can ignore unknown event types and fields within the same
version. Child output goes to logs and CLI diagnostics go to stderr.

| Type | Additional fields |
| --- | --- |
| `phase`, `stalled` | `phase` |
| `warning` | `code`, `message` |
| `retrying` | `attempt`, `code` |
| `conflict_kept` | `path`, `rest_path` |
| `locally_modified` | `path` |
| `disk_full`, `auth_required`, `steam_pending` | None |
| `setup_step` | `id`, `status` |
| `run_started` | `run_id` |
| `run_exited` | `run_id`, nullable `exit_code` |
| `progress` | `phase`, `network_bytes`, `written_bytes`, `verified_bytes`, `network_total`, `write_total`, `verify_total`, `files_done`, `files_total`, `bytes_per_second` |
| `result` | `ok`, `code`, `message`, `resumable`, `retryable`, nullable `hint` |

Progress has no more than one update per 250 ms. A newer update replaces the
previous value. The subscription returns owned snapshots that a consumer can
keep while waiting for the next update. Unknown totals and unavailable rates
are null. A total of zero is valid. Consumers compute a fraction only with
a positive total.
The optional `bytes_per_second` is the producer's smoothed rate. Counters
whose range exceeds the JSON interoperable integer range, including
`attempt` and all progress quantities, use canonical unsigned decimal strings.
Exit codes small enough to be JSON numbers use numbers.

## Result codes

`resumable` means the operation has durable state that a subsequent invocation
can continue. `retryable` identifies an error that can clear or has a
caller action, and `hint` names that action. A competing marker or lock can
defer work before resumable state exists.

| Code | Meaning or action |
| --- | --- |
| `ok` | Work and its required durability barriers completed. |
| `busy` | A conflicting lock is held. Retry later. |
| `change_deferred` | Another publication owns the marker. It can proceed after that writer recovers. |
| `change_interrupted` | A matching or read-visible publication is incomplete. Resume with the responsible writer. |
| `no_pending_change` | The requested recovery has no open marker. |
| `cancelled`, `interrupted` | The operation stopped or the platform interrupted a step. |
| `disk_full` | Free storage and retry the operation. |
| `blocking_queue_full` | The bounded file-work queue is full. Retry after work drains. |
| `task_failed` | A supervised task panicked or failed to join. |
| `invalid_metadata`, `unsupported_format`, `size_limit` | The local record could not be used. Unrecognized or incomplete records stay in place. |
| `binding_mismatch`, `identity_changed` | The checked state or object disagrees with its binding. |
| `game_already_owned` | Another operation or installation already owns this instance and game in the library. |
| `epoch_overflow` | The library epoch cannot advance. |
| `invalid_envelope`, `unsupported_symlink` | Protocol validation or the target symlink policy rejected the input. |
| `stale_revision`, `revision_conflict`, `manifest_changed_for_version` | The descriptor disagrees with known release state. |
| `auth_required` | Authenticate before retrying. |
| `steam_pending` | Complete the pending action in Steam. |

Other platform failures retain their normalized codes, such as
`not_found`, `permission_denied`, `already_exists`, `not_available`,
`invalid_input`, `not_a_directory`, `is_a_directory`,
`directory_not_empty`, `cross_device`, `multiple_links` and `io`.

| CLI exit | Outcome |
| --- | --- |
| 0 | Success |
| 1 | Other operation failure |
| 2 | Invalid CLI usage |
| 3 | External action pending |
| 4 | Authentication required |
| 5 | Cancelled, deferred or interrupted publication, or another resumable result |
| 75 | Busy |
