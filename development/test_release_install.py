"""Tests development/release-install.py: concurrent publishers while a reader resolves the
pointer, a publisher that dies holding the lock, pruning that spares a version in use, and a failed
install that leaves the live package alone.

Run: py -3 -m unittest development/test_release_install.py
"""

import importlib.util
import multiprocessing
import os
import shutil
import sys
import tempfile
import threading
import time
import unittest

_SPEC = importlib.util.spec_from_file_location(
    "release_install", os.path.join(os.path.dirname(os.path.abspath(__file__)), "release-install.py")
)
release_install = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(release_install)


def staged(root, label):
    """A package directory holding a manifest and a file that say `label`."""
    directory = tempfile.mkdtemp(prefix="staging-", dir=root)
    with open(os.path.join(directory, "manifest.json"), "w", encoding="utf-8") as handle:
        handle.write('{"label":"%s"}' % label)
    with open(os.path.join(directory, "file.txt"), "w", encoding="utf-8") as handle:
        handle.write(label)
    return directory


def live_label(container):
    """The label of the package the pointer names, read through that one directory."""
    # Python's open does not share the file for replacement, so on Windows a read can meet the
    # instant of a replace; the host's reader (Rust) shares it and does not.
    for attempt in range(50):
        try:
            with open(os.path.join(container, "current"), encoding="utf-8") as handle:
                directory = os.path.join(container, handle.read().strip())
            break
        except PermissionError:
            time.sleep(0.01)
    else:
        raise PermissionError("the pointer stayed locked")
    with open(os.path.join(directory, "file.txt"), encoding="utf-8") as handle:
        label = handle.read()
    with open(os.path.join(directory, "manifest.json"), encoding="utf-8") as handle:
        assert label in handle.read(), "a mixture of two packages in " + directory
    return label


# A package check that accepts every package: the installer requires one.
ACCEPT = [sys.executable, "-c", "pass"]


def publish(root, container, label):
    release_install.install(staged(root, label), container, ACCEPT)


def die_holding_the_lock(container, held):
    with release_install.publication_lock(container):
        held.set()
        os._exit(1)


class ReleaseInstallTests(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="release-install-test-")
        self.container = os.path.join(self.root, "pkg-release")
        self.addCleanup(shutil.rmtree, self.root, True)

    def versions(self):
        return [n for n in os.listdir(self.container) if n.startswith("release-")]

    def test_each_install_moves_the_pointer_and_young_versions_are_kept(self):
        for label in ("one", "two", "three"):
            publish(self.root, self.container, label)
            self.assertEqual(live_label(self.container), label)
        self.assertEqual(len(self.versions()), 3)

    def test_a_version_is_kept_for_the_retention_after_it_stopped_being_live_not_after_it_was_made(
        self,
    ):
        publish(self.root, self.container, "one")
        first = self.versions()[0]
        # It was made long ago and has been live ever since: its directory is old.
        long_ago = time.time() - 10 * release_install.RETAIN_SECONDS
        os.utime(os.path.join(self.container, first), (long_ago, long_ago))
        publish(self.root, self.container, "two")
        publish(self.root, self.container, "three")
        # "one" stopped being live at the second install, a moment ago: still there.
        self.assertIn(first, self.versions())
        # Once the index says it stopped being live longer ago than the retention, it goes.
        index = release_install._read_index(self.container)
        index[first] = time.time() - 2 * release_install.RETAIN_SECONDS
        release_install._write_index(self.container, index)
        publish(self.root, self.container, "four")
        self.assertNotIn(first, self.versions())
        self.assertEqual(live_label(self.container), "four")
        # "two" and "three" stopped being live a moment ago, "four" is live: all kept.
        self.assertEqual(len(self.versions()), 3)

    def test_a_package_the_host_refuses_is_not_promoted(self):
        publish(self.root, self.container, "live")
        refuse = [sys.executable, "-c", "import sys; print('nope'); sys.exit(3)"]
        with self.assertRaises(release_install.InstallError) as raised:
            release_install.install(staged(self.root, "bad"), self.container, refuse)
        self.assertIn("host refuses", str(raised.exception))
        self.assertEqual(live_label(self.container), "live")
        self.assertEqual(len(self.versions()), 1, self.versions())
        # A check that cannot run is a refusal too.
        with self.assertRaises(release_install.InstallError):
            release_install.install(
                staged(self.root, "bad"), self.container, ["no-such-program-anywhere"]
            )
        self.assertEqual(live_label(self.container), "live")
        # The check gets the staged directory, and what it accepts is promoted.
        accept = [
            sys.executable,
            "-c",
            "import os,sys; sys.exit(0 if os.path.isfile(os.path.join(sys.argv[1], 'file.txt')) else 1)",
        ]
        release_install.install(staged(self.root, "good"), self.container, accept)
        self.assertEqual(live_label(self.container), "good")

    def test_without_a_package_check_nothing_is_installed(self):
        publish(self.root, self.container, "live")
        for verifier in (None, []):
            with self.assertRaises(release_install.InstallError) as raised:
                release_install.install(staged(self.root, "unchecked"), self.container, verifier)
            self.assertIn("no package check", str(raised.exception))
        self.assertEqual(live_label(self.container), "live")
        self.assertEqual(len(self.versions()), 1, self.versions())
        # The command line refuses a missing check as well.
        with self.assertRaises(SystemExit) as exited:
            release_install.main([staged(self.root, "unchecked"), self.container])
        self.assertIn("no package check", str(exited.exception.code))
        self.assertEqual(live_label(self.container), "live")

    def test_housekeeping_that_fails_after_the_pointer_moved_does_not_fail_the_install(self):
        publish(self.root, self.container, "one")
        original = release_install._retire_and_prune
        for fault in (OSError("the disk is unhappy"), AttributeError("not the index it expected")):

            def failing(*arguments, fault=fault):
                raise fault

            release_install._retire_and_prune = failing
            try:
                publish(self.root, self.container, "after " + type(fault).__name__)
            finally:
                release_install._retire_and_prune = original
            self.assertEqual(live_label(self.container), "after " + type(fault).__name__)

    def test_a_malformed_index_neither_fails_the_install_nor_survives_it(self):
        publish(self.root, self.container, "one")
        for malformed in ("[]", '{"retired": []}', '{"retired": {"x": "soon"}}', "not json"):
            with open(os.path.join(self.container, "index.json"), "w", encoding="utf-8") as handle:
                handle.write(malformed)
            publish(self.root, self.container, "next")
            self.assertEqual(live_label(self.container), "next")
            self.assertIsInstance(release_install._read_index(self.container), dict)

    def test_concurrent_publishers_leave_a_reader_a_whole_package_every_time(self):
        publish(self.root, self.container, "start")
        stop = threading.Event()
        failures = []

        def read():
            while not stop.is_set():
                try:
                    live_label(self.container)
                except Exception as error:  # a gap or a mixture is the failure
                    failures.append(repr(error))
                    return

        reader = threading.Thread(target=read)
        reader.start()
        context = multiprocessing.get_context("spawn")
        workers = [
            context.Process(target=publish, args=(self.root, self.container, "p%d" % n))
            for n in range(6)
        ]
        for worker in workers:
            worker.start()
        for worker in workers:
            worker.join(60)
            self.assertEqual(worker.exitcode, 0)
        stop.set()
        reader.join()
        self.assertEqual(failures, [])
        self.assertRegex(live_label(self.container), r"^p[0-6]$")

    def test_a_publisher_that_dies_holding_the_lock_leaves_nothing_to_clear(self):
        publish(self.root, self.container, "before")
        context = multiprocessing.get_context("spawn")
        held = context.Event()
        dying = context.Process(target=die_holding_the_lock, args=(self.container, held))
        dying.start()
        self.assertTrue(held.wait(30))
        dying.join(30)
        publish(self.root, self.container, "after")
        self.assertEqual(live_label(self.container), "after")

    def test_a_publisher_waits_for_the_holder_and_gives_up_after_its_limit(self):
        publish(self.root, self.container, "live")
        with release_install.publication_lock(self.container):
            started = time.monotonic()
            with self.assertRaises(release_install.InstallError):
                with release_install.publication_lock(self.container, wait_seconds=0.3):
                    pass
            self.assertLess(time.monotonic() - started, 5)
        self.assertEqual(live_label(self.container), "live")

    def test_a_failed_install_leaves_the_live_package_and_no_stray_version(self):
        publish(self.root, self.container, "live")
        with self.assertRaises(release_install.InstallError):
            release_install.install(tempfile.mkdtemp(dir=self.root), self.container, ACCEPT)
        original = os.replace

        def refuse(source, target):
            if os.path.basename(target) == "current":
                raise OSError("the pointer cannot be replaced")
            original(source, target)

        os.replace = refuse
        try:
            with self.assertRaises(OSError):
                publish(self.root, self.container, "failing")
        finally:
            os.replace = original
        self.assertEqual(live_label(self.container), "live")
        self.assertEqual(len(self.versions()), 1, self.versions())


if __name__ == "__main__":
    unittest.main()
