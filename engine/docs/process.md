<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Linux process primitives

The supervisor runs in a dedicated process. One thread sets
`PR_SET_CHILD_SUBREAPER`, ensures `SIGCHLD` preserves waitable statuses and
spawns the main child in a new process group. The thread drops the standard
child handle and starts the PID-returning `wait4(-1)` loop only after
`spawn` returns. It retries interrupted waits and detaches trace-stopped
children on the tracer thread. Each terminal status is consumed once. The
run drains when the main child has exited and the kernel reports that there
are no children left. This includes orphans adopted after a double fork or
session change.

The main pidfd is opened immediately after spawn. A descendant snapshot
follows parent links in procfs and checks each candidate against live
pidfds. The owner retains successful bindings for its lifetime. A snapshot
can miss a short-lived process or one hidden by procfs permissions. It
assumes a procfs view of the supervisor's PID namespace.

Run records bind the boot ID, PID and procfs start time to an exclusive
lifetime lock. Keep the lock file in a private directory on a local file
system. The guard checks the file system through the held directory
descriptor before opening the lock. NFS, SMB/CIFS, AFS, OCFS2 and FUSE yield
`not_available`.

Every cooperating impluvium process takes the lifetime lock and leaves its
lock file in place. The acquiring process explicitly unlocks when the guard
drops, so a descriptor inherited by a child cannot keep the lock held until
`exec`. Under this model, the guard guarantees mutual exclusion
and record identity. A replaced lock or reused PID never authorizes
signalling a foreign process. Signalling uses the original held pidfd. A
stale record, replaced or non-regular lock entry, or missing live binding
yields `identity_changed`. Start times have tick resolution, so signalling
requires the original binding even if persisted identity fields match.

A process running as the same user can ignore the lock and swap a name
between an identity check and the following name-based operation. Such
swaps are outside the guarantee. The guard compares names with the
descriptors it holds and stops publication, cleanup or signalling when it
detects an identity mismatch.

The public Linux launch entry returns `not_available` before creating a
child. The internal primitives cover child ownership and process identity.
Guarantees about whole-tree containment or recovery after supervisor death
require additional evidence.

## Atomic start gate

Arm one gate in the dedicated supervisor before spawning the stub. The stub
waits for `go` on its standard input pipe and exits if the writer closes
without sending it. Release on the prepared stub owns the pipe write. It
publishes `may_have_started` under the run guard and confirms the file and
directory durability barriers before making the transition. The run record
requires this start state. A failure after durable publication can leave a
record for a stub that never ran the target.

The TERM, INT and HUP handlers use lock-free atomics to move `Armed` to
`Aborted` immediately and preserve the winning signal. The supervisor makes
one `Armed` to `Released` compare-and-exchange on the same thread that writes
`go`. If the handler wins, it wakes the wait owner. An owner already waiting
for exit closes the `go` writer so the stub sees EOF. If release wins, the
state stays `Released` even if writing the pipe fails. The supervisor uses
Rust's default SIGPIPE handling for pipe errors.

After release, the handlers count deliveries and wake the owner through a
nonblocking eventfd. The SIGCHLD handler wakes the same descriptor for child
status changes. The owner polls it when idle, reaps with `wait4(-1, WNOHANG)`,
and forwards the original signal numbers to the recorded main process through
its held pidfd. This includes signals handled between the transition and the
pipe write. Each wait pass services the pending deliveries observed at its
start before returning a child status. Forwarding visits all signal kinds in
turn, so continued delivery of one kind leaves room for the others. Each
delivery stays pending until the pidfd send succeeds. Keep the run guard
through the wait loop so a failed delivery can be retried.

Linux can coalesce standard signals before delivery. Pending deliveries of
different signal numbers have no arrival-order guarantee. The guard restores
the former dispositions and its owner's signal mask on drop. The wake
descriptor stays valid for the process lifetime so an in-flight handler can
finish safely, and closes on exec. Other threads must block the covered
signals, including SIGCHLD, during installation and restoration. SIGKILL and
SIGSTOP remain under kernel control. Whole-tree forwarding and stop escalation
belong to the full supervisor.
