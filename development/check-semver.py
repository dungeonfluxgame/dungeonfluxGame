#!/usr/bin/env python3
"""Enforce SemVer bumps in root Cargo.toml on feature/fix commits and CI runs.

Modes:
  --staged                 Pre-commit hook: compare staged Cargo.toml against HEAD.
  --range <base>..<head>   CI check: compare <head> Cargo.toml against <base>.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(alpha|beta|rc)\.(0|[1-9]\d*))?$"
)
PRE_ORDER = {"alpha": 0, "beta": 1, "rc": 2}

# Paths whose changes represent shippable application features or fixes requiring a SemVer bump.
SHIPPABLE_PREFIXES = (
    "crates/",
    "assets/",
    "content/",
)
SHIPPABLE_EXACT = {
    "deploy/demo/Dockerfile",
    "deploy/demo/Dockerfile.portal",
    "deploy/demo/compose.yml",
}


def parse_semver(version: str) -> tuple[int, int, int, int, int, int]:
    """Parses a DungeonFlux SemVer string into a comparable precedence tuple."""
    match = SEMVER_RE.fullmatch(version.strip())
    if match is None:
        raise ValueError(f"invalid SemVer version: {version!r}")
    major, minor, patch = int(match.group(1)), int(match.group(2)), int(match.group(3))
    stage, pre_num = match.group(4), match.group(5)
    if stage is None:
        return (major, minor, patch, 1, 0, 0)
    return (major, minor, patch, 0, PRE_ORDER[stage], int(pre_num))


def extract_workspace_version(cargo_toml: str) -> str:
    """Extracts [workspace.package] version from root Cargo.toml text."""
    match = re.search(r"(?ms)^\[workspace\.package\]\s*$([^\[]*)", cargo_toml)
    if match is None:
        raise ValueError("[workspace.package] section not found in Cargo.toml")
    version_match = re.search(r'^version\s*=\s*"([^"]+)"\s*$', match.group(1), re.M)
    if version_match is None:
        raise ValueError("version not found in [workspace.package]")
    return version_match.group(1)


def is_shippable_path(path: str) -> bool:
    normalized = path.replace("\\", "/")
    return normalized in SHIPPABLE_EXACT or normalized.startswith(SHIPPABLE_PREFIXES)


def run_git(repo_root: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", "-C", str(repo_root), *args],
        check=False,
        capture_output=True,
        text=True,
    )


def git_show(repo_root: Path, spec: str) -> str | None:
    proc = run_git(repo_root, "show", spec)
    if proc.returncode != 0:
        return None
    return proc.stdout


def check_bump(
    changed_files: list[str],
    base_cargo: str | None,
    head_cargo: str,
    bootstrap_base_has_guard: bool = True,
) -> tuple[bool, str]:
    """Core pure check used by both CLI modes and unit tests."""
    try:
        head_version = extract_workspace_version(head_cargo)
        head_tuple = parse_semver(head_version)
    except ValueError as err:
        return False, f"SEMVER FAIL: {err}"

    shippable = [path for path in changed_files if is_shippable_path(path)]
    if not shippable:
        return True, f"SEMVER PASS: version {head_version} (no shippable code/asset changes)"

    if base_cargo is None or not bootstrap_base_has_guard:
        return (
            True,
            f"SEMVER PASS: version {head_version} (baseline established for SemVer guard)",
        )

    try:
        base_version = extract_workspace_version(base_cargo)
        base_tuple = parse_semver(base_version)
    except ValueError as err:
        return False, f"SEMVER FAIL: base Cargo.toml invalid: {err}"

    if head_tuple <= base_tuple:
        sample = ", ".join(shippable[:5])
        more = f" (+{len(shippable) - 5} more)" if len(shippable) > 5 else ""
        return (
            False,
            (
                f"SEMVER FAIL: shippable files changed ({sample}{more}) but "
                f"Cargo.toml [workspace.package] version was not bumped "
                f"(base={base_version}, current={head_version}).\n"
                "Run `bash development/scripts/version.sh bump patch` for fixes or "
                "`bash development/scripts/version.sh bump minor` for new features, "
                "then stage Cargo.toml."
            ),
        )

    return True, f"SEMVER PASS: {base_version} -> {head_version} ({len(shippable)} shippable files)"


def main() -> int:
    parser = argparse.ArgumentParser(description="Check DungeonFlux SemVer bumps.")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--staged", action="store_true", help="Check staged changes vs HEAD")
    group.add_argument("--range", metavar="BASE..HEAD", help="Check git revision range")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent

    if args.staged:
        diff = run_git(repo_root, "diff", "--cached", "--name-only")
        if diff.returncode != 0:
            print(f"SEMVER FAIL: git diff failed: {diff.stderr.strip()}", file=sys.stderr)
            return 1
        changed = [line.strip() for line in diff.stdout.splitlines() if line.strip()]
        base_cargo = git_show(repo_root, "HEAD:Cargo.toml")
        head_cargo = git_show(repo_root, ":Cargo.toml")
        if head_cargo is None:
            head_cargo = (repo_root / "Cargo.toml").read_text(encoding="utf-8")
        base_has_guard = git_show(repo_root, "HEAD:development/check-semver.py") is not None
        ok, message = check_bump(changed, base_cargo, head_cargo, base_has_guard)
    else:
        if ".." not in args.range:
            print("SEMVER FAIL: --range must be BASE..HEAD", file=sys.stderr)
            return 2
        base, head = args.range.split("..", 1)
        if base in {"", "0000000000000000000000000000000000000000"}:
            head_cargo = git_show(repo_root, f"{head}:Cargo.toml")
            if head_cargo is None:
                print("SEMVER FAIL: could not read Cargo.toml at head", file=sys.stderr)
                return 1
            ok, message = check_bump([], None, head_cargo, False)
        else:
            diff = run_git(repo_root, "diff", "--name-only", f"{base}..{head}")
            if diff.returncode != 0:
                print(f"SEMVER FAIL: git diff failed: {diff.stderr.strip()}", file=sys.stderr)
                return 1
            changed = [line.strip() for line in diff.stdout.splitlines() if line.strip()]
            base_cargo = git_show(repo_root, f"{base}:Cargo.toml")
            head_cargo = git_show(repo_root, f"{head}:Cargo.toml")
            if head_cargo is None:
                print("SEMVER FAIL: could not read Cargo.toml at head", file=sys.stderr)
                return 1
            base_has_guard = git_show(repo_root, f"{base}:development/check-semver.py") is not None
            ok, message = check_bump(changed, base_cargo, head_cargo, base_has_guard)

    stream = sys.stdout if ok else sys.stderr
    print(message, file=stream)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
