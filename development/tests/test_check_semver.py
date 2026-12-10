"""Unit tests for development/check-semver.py."""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).resolve().parent.parent / "check-semver.py"
SPEC = importlib.util.spec_from_file_location("check_semver", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
check_semver = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check_semver)


def cargo_with(version: str) -> str:
    return f'[workspace]\nmembers = []\n\n[workspace.package]\nedition = "2024"\nversion = "{version}"\n'


class SemverGuardTests(unittest.TestCase):
    def test_shippable_change_without_bump_fails(self) -> None:
        ok, msg = check_semver.check_bump(
            ["crates/df-table-host/src/lib.rs"],
            cargo_with("0.1.0"),
            cargo_with("0.1.0"),
        )
        self.assertFalse(ok)
        self.assertIn("SEMVER FAIL", msg)

    def test_shippable_change_with_patch_or_minor_bump_passes(self) -> None:
        for nxt in ("0.1.1", "0.2.0", "0.2.0-alpha.1"):
            ok, msg = check_semver.check_bump(
                ["crates/df-table-host/src/lib.rs", "Cargo.toml"],
                cargo_with("0.1.0"),
                cargo_with(nxt),
            )
            self.assertTrue(ok, msg)

    def test_version_downgrade_fails(self) -> None:
        ok, _ = check_semver.check_bump(
            ["crates/df-table-host/src/lib.rs", "Cargo.toml"],
            cargo_with("0.2.0"),
            cargo_with("0.1.9"),
        )
        self.assertFalse(ok)

    def test_docs_only_change_does_not_require_bump(self) -> None:
        ok, msg = check_semver.check_bump(
            ["AGENTS.md", "docs/index.html", ".github/workflows/ci.yml"],
            cargo_with("0.1.0"),
            cargo_with("0.1.0"),
        )
        self.assertTrue(ok, msg)

    def test_bootstrap_commit_establishes_baseline(self) -> None:
        ok, msg = check_semver.check_bump(
            ["crates/df-table-host/src/lib.rs"],
            cargo_with("0.1.0"),
            cargo_with("0.1.0"),
            bootstrap_base_has_guard=False,
        )
        self.assertTrue(ok, msg)

    def test_prerelease_precedence(self) -> None:
        self.assertLess(
            check_semver.parse_semver("0.2.0-alpha.1"),
            check_semver.parse_semver("0.2.0-beta.1"),
        )
        self.assertLess(
            check_semver.parse_semver("0.2.0-rc.1"),
            check_semver.parse_semver("0.2.0"),
        )


if __name__ == "__main__":
    unittest.main()
