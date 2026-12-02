"""Own and reap the rootless worker and any detached descendants."""

import ctypes
import os
import signal
import sys
import time

RECEIPT_FD = 3
PR_SET_CHILD_SUBREAPER = 36
# Include clone children with nonstandard exit signals in the orphan wait.
WAIT_ALL = 0x40000000
CLEANUP_SECONDS = 10


def kill_child(pid):
    # Only the single-threaded supervisor reaps these direct children. A
    # child that exits between enumeration and signaling still owns its PID.
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def reap_descendants():
    children_path = f"/proc/self/task/{os.getpid()}/children"
    end = time.monotonic() + CLEANUP_SECONDS
    residual = False
    while True:
        try:
            reaped, _ = os.waitpid(-1, os.WNOHANG | WAIT_ALL)
        except ChildProcessError:
            # The kernel adopts descendants before their parent is waitable.
            # Only ECHILD proves teardown, even if a /proc read misses a child.
            return residual
        if time.monotonic() >= end:
            raise RuntimeError("timed out reaping OCI smoke descendants")
        if reaped:
            continue
        residual = True
        with open(children_path, encoding="ascii") as children:
            for pid in children.read().split():
                kill_child(int(pid))
        time.sleep(0.025)


def supervise(argv):
    if not argv:
        raise RuntimeError("missing rootless worker command")
    os.fstat(RECEIPT_FD)
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) != 0:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))

    cancelled = False

    def cancel(_number, _frame):
        nonlocal cancelled
        cancelled = True

    for name in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(name, cancel)
    pid = os.fork()
    if pid == 0:
        try:
            os.close(RECEIPT_FD)
            os.setsid()
            os.execvp(argv[0], argv)
        except OSError as error:
            print(f"cannot start rootless worker: {error}", file=sys.stderr, flush=True)
        finally:
            os._exit(1)

    end = None
    while True:
        reaped, status = os.waitpid(pid, os.WNOHANG)
        if reaped:
            break
        if cancelled:
            if end is None:
                kill_child(pid)
                end = time.monotonic() + CLEANUP_SECONDS
            elif time.monotonic() >= end:
                raise RuntimeError("timed out waiting for the OCI smoke worker")
        time.sleep(0.025)

    residual = reap_descendants()
    os.write(RECEIPT_FD, b"reaped\n")
    if residual:
        print("OCI smoke worker left detached descendants", file=sys.stderr)
    return 1 if residual or cancelled or status else 0


if __name__ == "__main__":
    try:
        raise SystemExit(supervise(sys.argv[1:]))
    except (OSError, RuntimeError) as error:
        print(f"OCI smoke supervisor: {error}", file=sys.stderr)
        raise SystemExit(1) from None
