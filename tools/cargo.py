#!/usr/bin/env python3
"""Runs cargo without compiling what another worktree already has, and without crowding the computer.

    python tools/cargo.py test history::        # anything you'd give cargo

- Reuses dependencies built in any checkout, through sccache when it's installed. Unlike a shared
  target folder, it can't mix up two checkouts' keypulse.
- Takes turns with keypulse's other checkouts: one build at a time, using half the processor's
  threads. A build that's stopped or crashes gives up its turn.
- Uses 2 jobs when little memory is left, as running out makes rustc and the linker crash.

CARGO_BUILD_JOBS and RUSTC_WRAPPER are left alone if you've set them. The exit code is cargo's own.
"""

import ctypes
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time

LOW_MEMORY_GB = 8


def say(text: str) -> None:
    print(f"tools/cargo.py: {text}", file=sys.stderr, flush=True)


def lock(file) -> bool:
    """Takes the lock on `file`, which the system lets go of when this process ends, however it ends."""
    try:
        if sys.platform == "win32":
            import msvcrt

            file.seek(0)
            msvcrt.locking(file.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl

            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return False
    return True


def free_gb() -> float | None:
    """Memory programs can still ask for, page file included; only known on Windows."""
    if sys.platform != "win32":
        return None

    class Status(ctypes.Structure):
        _fields_ = [("length", ctypes.c_ulong), ("load", ctypes.c_ulong)] + [
            (name, ctypes.c_ulonglong)
            for name in ("total", "available", "total_commit", "free_commit", "total_virtual", "free_virtual", "extended")
        ]

    status = Status(length=ctypes.sizeof(Status))
    ok = ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status))
    return status.free_commit / 2**30 if ok else None


def start_sccache(sccache: str) -> None:
    """Starts its server apart from this build. Left to start with the first crate, it would keep the
    build's output open, and whatever reads that would wait for the server as well."""
    quiet = {"stdin": subprocess.DEVNULL, "stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
    subprocess.run([sccache, "--start-server"], **quiet)  # Fails harmlessly when it's running.


def main() -> int:
    env = dict(os.environ)
    if "RUSTC_WRAPPER" not in env and (sccache := shutil.which("sccache")):
        env["RUSTC_WRAPPER"] = sccache
        start_sccache(sccache)

    with open(pathlib.Path(tempfile.gettempdir()) / "keypulse-cargo.lock", "a+b") as turn:
        if not lock(turn):
            say("waiting for another checkout's build to finish")
            while not lock(turn):
                time.sleep(0.5)
        free = free_gb()
        jobs = max(1, (os.cpu_count() or 2) // 2)
        if free is not None and free < LOW_MEMORY_GB:
            jobs = min(jobs, 2)
            say(f"only {free:.0f} GB of memory free, so this uses {jobs} jobs")
        env.setdefault("CARGO_BUILD_JOBS", str(jobs))
        try:
            return subprocess.call(["cargo", *sys.argv[1:]], env=env)
        except KeyboardInterrupt:
            return 130


if __name__ == "__main__":
    sys.exit(main())
