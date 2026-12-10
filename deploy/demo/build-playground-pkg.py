#!/usr/bin/env python3
"""Assemble and verify the release df-playground WASM package inside Docker build."""

import hashlib
import json
import pathlib
import shutil
import subprocess
import sys


def file_entry(path: pathlib.Path) -> dict[str, object]:
    data = path.read_bytes()
    return {
        "name": path.name,
        "bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def main() -> int:
    if len(sys.argv) != 5:
        sys.stderr.write(
            "usage: build-playground-pkg.py <repo_root> <staging_dir> <dest_dir> <df_table_bin>\n"
        )
        return 2

    root = pathlib.Path(sys.argv[1])
    staging = pathlib.Path(sys.argv[2])
    dest = pathlib.Path(sys.argv[3])
    df_table = sys.argv[4]

    assets = root / "assets/playground"
    rel = json.loads((assets / "release_assets.json").read_text(encoding="utf-8"))
    fixtures = json.loads((assets / "production_fixtures.json").read_text(encoding="utf-8"))
    srd_manifest = root / "content/srd-5.2.1/manifest.json"
    srd_dir = srd_manifest.parent

    scripts = sorted(staging.glob("*.js"))
    modules = sorted(staging.glob("*.wasm"))
    if len(scripts) != 1 or len(modules) != 1:
        raise RuntimeError(
            f"expected 1 .js and 1 .wasm in {staging}, found {len(scripts)} / {len(modules)}"
        )

    shutil.copy2(assets / rel["page"], staging / rel["page"])
    subprocess.run(
        [
            sys.executable,
            str(root / "development/release-page.py"),
            str(assets / rel["boot"]),
            str(staging / rel["boot"]),
            scripts[0].name,
        ],
        check=True,
    )
    subprocess.run(
        [
            sys.executable,
            str(root / "development/release-theme.py"),
            str(assets / rel["theme"]),
            str(staging / rel["theme"]),
        ],
        check=True,
    )

    dice_files = []
    for name in rel["dice"]:
        target = staging / name
        shutil.copy2(assets / "dice" / name, target)
        dice_files.append(target)

    shutil.copy2(srd_manifest, staging / "srd-manifest.json")
    srd_files = [staging / "srd-manifest.json"]
    srd_map = json.loads(srd_manifest.read_text(encoding="utf-8"))["files"]
    for name in sorted(set(srd_map.values())):
        target = staging / name
        shutil.copy2(srd_dir / name, target)
        srd_files.append(target)

    fixture_files = []
    for name in fixtures:
        target = staging / name
        shutil.copy2(assets / "fixtures" / name, target)
        fixture_files.append(target)

    manifest = {
        "profile": "release",
        "roles": {
            "page": rel["page"],
            "theme": rel["theme"],
            "script": scripts[0].name,
            "module": modules[0].name,
            "boot": rel["boot"],
            "srd": "srd-manifest.json",
            "lobby": rel["lobby"],
        },
        "files": [
            file_entry(scripts[0]),
            file_entry(modules[0]),
            file_entry(staging / rel["boot"]),
        ],
        "pages": [
            file_entry(staging / rel["page"]),
            file_entry(staging / rel["theme"]),
        ],
        "dice": [file_entry(p) for p in dice_files],
        "fixtures": [file_entry(p) for p in fixture_files],
        "srd": [file_entry(p) for p in srd_files],
    }
    (staging / "manifest.json").write_text(json.dumps(manifest) + "\n", encoding="utf-8")

    subprocess.run(
        [
            sys.executable,
            str(root / "development/release-install.py"),
            str(staging),
            str(dest),
            "--",
            df_table,
            "check-package",
        ],
        check=True,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
