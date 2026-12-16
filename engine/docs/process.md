<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: 0BSD -->

# Linux process primitives

The supervisor runs in a dedicated process. One thread sets
`PR_SET_CHILD_SUBREAPER`, resets `SIGCHLD` to its default disposition and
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
