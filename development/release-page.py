"""Writes the release client's boot module: assets/playground/boot.js for the shipped package.

The boot module the development host serves has a block between the lines `// development-only begin`
and `// development-only end` (the build instructions a developer gets when the client fails to
load); the release module leaves it out. The loader the module imports is named by the build, from
the file `wasm-bindgen` wrote, so the module ships that name and no other.

Usage: py -3 development/release-page.py SOURCE.js OUTPUT.js SCRIPT_FILE_NAME
"""

import re
import sys

SOURCE_SCRIPT = "df_playground.js"
BEGIN = "// development-only begin"
END = "// development-only end"
MARKERS = ("development-only", "Rebuild the client", "dev_surfaces", "Development:")


def release_page(text, script):
    """The module without its development-only block and importing `script`."""
    lines = text.split("\n")
    kept = []
    skipping = False
    for line in lines:
        stripped = line.strip()
        if stripped.startswith(BEGIN):
            skipping = True
            continue
        if stripped.startswith(END):
            skipping = False
            continue
        if not skipping:
            kept.append(line)
    if skipping:
        sys.exit("the module has a development-only block that never ends")
    result = "\n".join(kept)
    if SOURCE_SCRIPT not in result:
        sys.exit("the module does not import " + SOURCE_SCRIPT)
    result = result.replace(SOURCE_SCRIPT, script)
    for marker in MARKERS:
        if marker in result:
            sys.exit("the release module still mentions " + marker)
    if not re.fullmatch(r"[A-Za-z0-9_.-]+\.js", script):
        sys.exit("the script name is not a plain .js file name")
    return result


def main():
    source, output, script = sys.argv[1], sys.argv[2], sys.argv[3]
    with open(source, encoding="utf-8", newline="") as handle:
        text = handle.read().replace("\r\n", "\n")
    with open(output, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(release_page(text, script))


if __name__ == "__main__":
    main()
