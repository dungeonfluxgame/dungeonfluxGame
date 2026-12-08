#!/usr/bin/env bash
# Runs battle Lua tests with the last built df-battle-script test binary, without cargo, so many
# agents can test at once. Usage, from the repository root:
#   development/battle-lua-test.sh                   # every assets/battle/**/tests/*_test.lua
#   development/battle-lua-test.sh <file> [...]      # one or more files, relative to assets/battle/
# Build the binary first (or after Rust changes) with:
#   CARGO_TARGET_DIR=artifacts/build/battle-script cargo test -p df-battle-script --no-run
set -euo pipefail
cd "$(dirname "$0")/.."
binary=$(ls -t artifacts/build/battle-script/debug/deps/df_battle_script-*.exe 2>/dev/null | head -1 || true)
if [ -z "$binary" ]; then
    echo "no test binary: build it with CARGO_TARGET_DIR=artifacts/build/battle-script cargo test -p df-battle-script --no-run" >&2
    exit 2
fi
status=0
if [ "$#" -eq 0 ]; then
    "$binary" lua_tests --nocapture --test-threads=1 2>&1 | grep -v '^running\|^$' || status=$?
else
    for file in "$@"; do
        DF_BATTLE_LUA_TEST="$file" "$binary" lua_tests --nocapture --test-threads=1 2>&1 | grep -v '^running\|^$' || status=$?
    done
fi
exit "$status"
