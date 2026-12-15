#!/usr/bin/env bash
# Builds and runs the development battlefield: `df-battle` (crates/df-battle-host) on port 7890,
# serving the WebGPU page (crates/df-battlefield) and the CounterSplat levels.
# planning/tactical-combat.md, "Development battlefield".
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

# The battle lane's one warm build directory (planning/battle-lua.md).
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/artifacts/build/battle}
# The page, the generated glue and the module, served at / and /pkg/.
PACKAGE_DIRECTORY=${DF_BATTLE_PACKAGE_DIR:-$ROOT/artifacts/battle/pkg}
# The battle's Lua scripts, rules and data (planning/battle-lua.md); saved edits reload live.
export DF_BATTLE_ASSETS_DIR=${DF_BATTLE_ASSETS_DIR:-$ROOT/assets/battle}
# The levels folder (catalog.json and one folder per level id); prefer the consolidated local
# folder when present, else fall back to the sibling CounterSplat checkout.
if [[ -z "${DF_BATTLE_LEVELS_DIR:-}" ]]; then
  if [[ -f "$ROOT/assets/battle/levels/catalog.json" ]]; then
    DF_BATTLE_LEVELS_DIR="$ROOT/assets/battle/levels"
  else
    DF_BATTLE_LEVELS_DIR="$HOME/Desktop/CounterSplat/assets/levels"
  fi
fi
export DF_BATTLE_LEVELS_DIR
# Default to the fast incremental WASM profile (`battle-wasm-dev`) for local iteration; set
# DF_BATTLE_WASM_PROFILE=battle-wasm for LTO release bundles.
PAGE_PROFILE=${DF_BATTLE_WASM_PROFILE:-battle-wasm-dev}
# The generator must match the wasm-bindgen crate in Cargo.lock.
WASM_BINDGEN_VERSION=0.2.129
GENERATOR=${WASM_BINDGEN:-$ROOT/artifacts/cache/wasm-bindgen-$WASM_BINDGEN_VERSION/bin/wasm-bindgen}

usage() {
  cat <<'USAGE'
Usage: development/battle.sh [build|serve|run] [df-battle serve options]

  build   Build df-battle, the battlefield page and the battle hand (the phone page at /hand)
          into artifacts/battle/pkg.
  serve   Start df-battle (default port 7890, loopback only) without building.
  run     build, then serve (the default).

The game's heroes: --party PATH (a hero sheet file, or a folder of sheet-*.json such as
artifacts/tmp/scenario), else DF_BATTLE_PARTY; read at start and on each restart (R).

Environment: DF_BATTLE_LEVELS_DIR (levels folder), DF_BATTLE_ASSETS_DIR (battle scripts),
DF_BATTLE_TICK_MS (pace, default 1200), DF_BATTLE_PARTY (hero sheets), DF_BATTLE_PACKAGE_DIR,
WASM_BINDGEN (wasm-bindgen 0.2.129 executable), CARGO_TARGET_DIR.
USAGE
}

build() {
  if [[ ! -x "$GENERATOR" && ! -x "$GENERATOR.exe" ]]; then
    echo "missing $GENERATOR (cargo install wasm-bindgen-cli --version $WASM_BINDGEN_VERSION)" >&2
    exit 1
  fi
  found=$("$GENERATOR" --version | tr -d '\r')
  if [[ "$found" != "wasm-bindgen $WASM_BINDGEN_VERSION" ]]; then
    echo "wrong wasm-bindgen: expected $WASM_BINDGEN_VERSION from Cargo.lock, found $found" >&2
    exit 1
  fi
  cargo build -p df-battle-host --bin df-battle --locked
  cargo build -p df-battlefield --lib --target wasm32-unknown-unknown --profile "$PAGE_PROFILE" --locked
  mkdir -p "$PACKAGE_DIRECTORY"
  "$GENERATOR" --target web --no-typescript --out-dir "$PACKAGE_DIRECTORY" \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/$PAGE_PROFILE/df_battlefield.wasm"
  cp crates/df-battlefield/static/* "$PACKAGE_DIRECTORY/"
  # The battle hand: the phone page at /hand (crates/df-battle-hand).
  cargo build -p df-battle-hand --lib --target wasm32-unknown-unknown --profile "$PAGE_PROFILE" --locked
  "$GENERATOR" --target web --no-typescript --out-dir "$PACKAGE_DIRECTORY" \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/$PAGE_PROFILE/df_battle_hand.wasm"
  cp crates/df-battle-hand/static/* "$PACKAGE_DIRECTORY/"
}

serve() {
  exec "$CARGO_TARGET_DIR/debug/df-battle" serve --package "$PACKAGE_DIRECTORY" "$@"
}

command=${1:-run}
case "$command" in
  -h|--help) usage ;;
  build) build ;;
  serve) shift; serve "$@" ;;
  run) shift || true; build; serve "$@" ;;
  *) usage >&2; exit 2 ;;
esac
