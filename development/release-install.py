"""Installs a release package into a package container, so a host never sees half of one.

Layout of a container directory (the host's `--package`):

    current        a pointer file holding the plain name of the live version directory
    <version>/     one complete package (manifest.json and its files), never changed again
    .lock          the publication lock file: held with an operating system lock, never deleted
    index.json     when each version stopped being the live one

The one atomic step is replacing `current` (`os.replace`). The host reads the pointer once, then
the manifest and every file from that one version directory, so it sees one package: the old or
the new, never a mixture or a gap. Publishers exclude each other with an operating system file
lock, which the system releases when its holder dies for any reason: there is no lock to clear and
no owner to guess at. A version is removed only `RETAIN_SECONDS` after it stopped being the live
one (the time the index records, not a directory's modification time), so a host that read an
older pointer a moment ago still finds its files. A package is promoted only after the host's own
check accepts it, run on the staged directory and again where it was moved.

Usage: py -3 development/release-install.py STAGING CONTAINER -- CHECK_COMMAND ARGS...
(the check command is required and gets the staged directory as its last argument; it is the
host's `df-table check-package`).
"""

import contextlib
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
import uuid

POINTER = "current"
LOCK = ".lock"
INDEX = "index.json"
MANIFEST = "manifest.json"
VERSION_PREFIX = "release-"
# How long a version that is no longer live or previous is kept, for a host still reading it.
RETAIN_SECONDS = 600
# How long the host's package check may take on a staged release.
VERIFY_SECONDS = 300
# How long a publisher waits for another before it gives up.
LOCK_WAIT_SECONDS = 60

if os.name == "nt":
    import msvcrt
else:
    import fcntl


class InstallError(Exception):
    """The release was not installed; the live package is as it was."""


def _try_lock(handle):
    """Takes the exclusive lock on the first byte of `handle` without waiting; whether it did."""
    handle.seek(0)
    try:
        if os.name == "nt":
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return False
    return True


def _unlock(handle):
    handle.seek(0)
    if os.name == "nt":
        msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
    else:
        fcntl.flock(handle.fileno(), fcntl.LOCK_UN)


@contextlib.contextmanager
def publication_lock(container, wait_seconds=LOCK_WAIT_SECONDS):
    """Holds the publication lock of `container` for the block."""
    os.makedirs(container, exist_ok=True)
    with open(os.path.join(container, LOCK), "a+b") as handle:
        deadline = time.monotonic() + wait_seconds
        while not _try_lock(handle):
            if time.monotonic() > deadline:
                raise InstallError("another publisher holds the lock of " + container)
            time.sleep(0.05)
        try:
            yield
        finally:
            _unlock(handle)


def _digest(path):
    with open(path, "rb") as handle:
        return hashlib.sha256(handle.read()).hexdigest()


def _read_pointer(container):
    try:
        with open(os.path.join(container, POINTER), encoding="utf-8") as handle:
            return handle.read().strip()
    except FileNotFoundError:
        return ""


def _replace(source, target):
    """`os.replace`, tried again for a moment where Windows refuses it while a reader that does not
    share the file for replacement has it open."""
    for attempt in range(100):
        try:
            os.replace(source, target)
            return
        except PermissionError:
            if attempt == 99:
                raise
            time.sleep(0.02)


def _read_index(container):
    """The release index: when each version stopped being the live one (`None` while it is)."""
    try:
        with open(os.path.join(container, INDEX), encoding="utf-8") as handle:
            stored = json.load(handle)
    except (FileNotFoundError, ValueError):
        return {}
    retired = stored.get("retired") if isinstance(stored, dict) else None
    if not isinstance(retired, dict):
        return {}
    return {
        name: when
        for name, when in retired.items()
        if when is None or isinstance(when, (int, float))
    }


def _write_index(container, retired):
    path = os.path.join(container, INDEX + ".tmp")
    with open(path, "w", encoding="utf-8", newline="") as handle:
        json.dump({"retired": retired}, handle, sort_keys=True)
        handle.flush()
        os.fsync(handle.fileno())
    _replace(path, os.path.join(container, INDEX))


def _retire_and_prune(container, live, previous, now):
    """Records when `previous` stopped being live and removes the versions that stopped being live
    more than `RETAIN_SECONDS` ago. The time is the one the index records, never a directory's
    modification time: a release that was live for a day is kept for ten minutes after its
    successor goes live. A version the index does not know is dated now."""
    retired = _read_index(container)
    names = [
        name
        for name in os.listdir(container)
        if name.startswith(VERSION_PREFIX) and os.path.isdir(os.path.join(container, name))
    ]
    for name in names:
        if name == live:
            retired[name] = None
        elif name == previous or name not in retired or retired[name] is None:
            retired[name] = now
    for name in names:
        if name != live and now - retired[name] > RETAIN_SECONDS:
            shutil.rmtree(os.path.join(container, name), ignore_errors=True)
            del retired[name]
    for name in [name for name in retired if name not in names]:
        del retired[name]
    _write_index(container, retired)


def _verify(verifier, staging):
    """Runs the host's own package check on `staging`; whatever it refuses is not promoted."""
    try:
        result = subprocess.run(
            list(verifier) + [staging], capture_output=True, text=True, timeout=VERIFY_SECONDS
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise InstallError("the package check could not run: %s" % error)
    if result.returncode != 0:
        raise InstallError(
            "the host refuses this package, so it was not installed:\n"
            + (result.stderr or result.stdout).strip()
        )


def install(staging, container, verifier=None, now=None):
    """Makes the package in `staging` the live one of `container`; returns its version name.

    `verifier` is a command (a list of arguments) that is run with the staged directory appended
    and must succeed: the host's own `check-package`. It is required: without one nothing is
    installed. Nothing after the pointer is replaced can fail the install."""
    if not verifier:
        raise InstallError("no package check was given; nothing was installed")
    manifest = os.path.join(staging, MANIFEST)
    if not os.path.isfile(manifest):
        raise InstallError(staging + " has no " + MANIFEST + "; nothing was installed")
    _verify(verifier, staging)
    wanted = _digest(manifest)
    with publication_lock(container):
        previous = _read_pointer(container)
        version = "%s%d-%s" % (VERSION_PREFIX, time.time_ns(), uuid.uuid4().hex[:8])
        target = os.path.join(container, version)
        os.rename(staging, target)
        try:
            if _digest(os.path.join(target, MANIFEST)) != wanted:
                raise InstallError("the version " + version + " is not the package that was built")
            # What is promoted is what was checked: the check runs again where it now is.
            _verify(verifier, target)
            pointer = os.path.join(container, POINTER + ".tmp." + version)
            with open(pointer, "w", encoding="utf-8", newline="") as handle:
                handle.write(version)
                handle.flush()
                os.fsync(handle.fileno())
            _replace(pointer, os.path.join(container, POINTER))
        except BaseException:
            shutil.rmtree(target, ignore_errors=True)
            raise
        # The release is live. Housekeeping from here on can only warn, whatever it meets.
        try:
            for name in os.listdir(container):
                path = os.path.join(container, name)
                if os.path.isfile(path) and name not in (POINTER, LOCK, INDEX):
                    os.remove(path)
            _retire_and_prune(
                container, version, previous, time.time() if now is None else now
            )
        except Exception as error:
            print("release installed; housekeeping failed: %r" % error, file=sys.stderr)
    return version


def main(arguments):
    verifier = []
    if "--" in arguments:
        at = arguments.index("--")
        arguments, verifier = arguments[:at], arguments[at + 1 :]
    if len(arguments) != 2:
        sys.exit(__doc__)
    try:
        install(arguments[0], arguments[1], verifier)
    except InstallError as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main(sys.argv[1:])
