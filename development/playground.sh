#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

# The debug and the release client are built into separate directories: the production host serves
# only the release one (`--package`, default artifacts/playground/pkg-release).
PACKAGE_DIRECTORY="$ROOT/artifacts/playground/pkg"
RELEASE_PACKAGE_DIRECTORY="$ROOT/artifacts/playground/pkg-release"
# The names of the fixtures the production host serves; they are copied into the release package.
RELEASE_FIXTURES="$ROOT/assets/playground/production_fixtures.json"
# The text a release must not carry; the host compiles in the same file and checks it too.
RELEASE_MARKERS="$ROOT/assets/playground/release_markers.json"
# Which source file is the release page and stylesheet, which fixture is the lobby's and which
# pictures are the dice: named by this file, never by a path or a glob in this script.
RELEASE_ASSETS="$ROOT/assets/playground/release_assets.json"
# The SRD ruleset the host installs at startup: the manifest the release ships, the same one the
# development host reads (DF_SRD_MANIFEST). It names the other files, beside it, by file name.
SRD_MANIFEST=${DF_SRD_MANIFEST:-$ROOT/content/srd-5.2.1/manifest.json}
SRD_DIRECTORY=$(dirname "$SRD_MANIFEST")
# The host installs it from the environment: every host this script runs gets it.
export DF_SRD_MANIFEST="$SRD_MANIFEST"
# The generator must match the wasm-bindgen crate in Cargo.lock.
WASM_BINDGEN_VERSION=0.2.129

usage() {
  cat <<'USAGE'
Usage: development/playground.sh COMMAND

Commands:
  build [--release]
          Compile crates/df-playground for the browser into artifacts/playground/pkg. The
          shipped client is the release build, written to artifacts/playground/pkg-release with a
          manifest.json listing each file with its size and sha256: it has no demo galleries
          (`?phone_kit=` and `?kit=` boards, which exist only with debug assertions) and no
          studio page (built without the `studio` feature; the build fails if its markers are
          found in the .wasm).
  serve   Start the canvas host, which also serves the playground at /playground
          (extra arguments go to `df-table serve`, for example --port 7979; the world is kept in
          artifacts/tmp/engine-store unless --engine-store DIR says otherwise)

The page, theme and fixtures are plain files in assets/playground. Edit them while the
page is open and it redraws by itself; only a change to the Rust needs `build` again, and
the page reloads itself when the package changes.
USAGE
}

command=${1:-}
if [[ -z "$command" || "$command" == "-h" || "$command" == "--help" ]]; then
  usage
  exit 0
fi
shift

case "$command" in
  build)
    generator=${WASM_BINDGEN:-$ROOT/artifacts/cache/cargo/bin/wasm-bindgen}
    if [[ ! -x "$generator" && ! -x "$generator.exe" ]]; then
      echo "missing $generator; see development/start-s00.md (cargo install wasm-bindgen-cli --version $WASM_BINDGEN_VERSION)" >&2
      exit 1
    fi
    found=$("$generator" --version | tr -d '\r')
    if [[ "$found" != "wasm-bindgen $WASM_BINDGEN_VERSION" ]]; then
      echo "wrong wasm-bindgen: expected $WASM_BINDGEN_VERSION from Cargo.lock, found $found" >&2
      exit 1
    fi
    profile=debug
    profile_flag=()
    if [[ "${1:-}" == "--release" ]]; then
      profile=release
      profile_flag=(--release --no-default-features)
      PACKAGE_DIRECTORY=$RELEASE_PACKAGE_DIRECTORY
    fi
    cargo build -p df-playground --lib --target wasm32-unknown-unknown --locked "${profile_flag[@]}"
    target_directory=${CARGO_TARGET_DIR:-$ROOT/target}
    module="$target_directory/wasm32-unknown-unknown/$profile/df_playground.wasm"
    if [[ "$profile" != release ]]; then
      mkdir -p "$PACKAGE_DIRECTORY"
      "$generator" --target web --no-typescript --out-dir "$PACKAGE_DIRECTORY" "$module"
    else
      # The release package is one self-contained directory: the client the compiler produced, the
      # page, the release stylesheet (the studio's rules left out), the dice pictures and the
      # fixtures a phone draws, and a manifest of exactly those files with their sizes and
      # sha256 (the host verifies them at startup and serves those bytes). It is built in a
      # directory of its own and swapped in whole, so a failed or overlapping build never
      # leaves the old package missing or half replaced.
      mkdir -p "$PACKAGE_DIRECTORY"
      staging=$(mktemp -d "$PACKAGE_DIRECTORY/.staging.XXXXXX")
      trap 'rm -rf "$staging"' EXIT
      "$generator" --target web --no-typescript --out-dir "$staging" "$module"
      assets="$ROOT/assets/playground"
      asset_of() {
        py -3 -c "import json,sys; v=json.load(open(sys.argv[1]))[sys.argv[2]]; print(*v if isinstance(v,list) else [v], sep='\n')" "$RELEASE_ASSETS" "$1" | tr -d '\r'
      }
      page=$(asset_of page)
      boot=$(asset_of boot)
      theme=$(asset_of theme)
      lobby=$(asset_of lobby)
      scripts=("$staging"/*.js)
      modules=("$staging"/*.wasm)
      if [[ ${#scripts[@]} -ne 1 || ${#modules[@]} -ne 1 ]]; then
        echo "expected one .js and one .wasm from wasm-bindgen, found ${#scripts[@]} and ${#modules[@]}" >&2
        exit 1
      fi
      # The page is the shipped file as it is (one external module script, no inline script); the
      # boot module it loads is the one that names the loader, so that is the file rewritten.
      cp "$assets/$page" "$staging/$page"
      py -3 "$ROOT/development/release-page.py" "$assets/$boot" "$staging/$boot" \
        "$(basename "${scripts[0]}")"
      py -3 "$ROOT/development/release-theme.py" "$assets/$theme" "$staging/$theme"
      dice_files=()
      for name in $(asset_of dice); do
        cp "$assets/dice/$name" "$staging/$name"
        dice_files+=("$staging/$name")
      done
      # The SRD content ships beside the client; its manifest takes another name so it is not the
      # package's own manifest.json.
      cp "$SRD_MANIFEST" "$staging/srd-manifest.json"
      srd_files=("$staging/srd-manifest.json")
      for name in $(py -3 -c "import json,sys; print(*sorted(set(json.load(open(sys.argv[1]))['files'].values())))" "$SRD_MANIFEST" | tr -d '\r'); do
        cp "$SRD_DIRECTORY/$name" "$staging/$name"
        srd_files+=("$staging/$name")
      done
      for name in $(tr -d '[]" \r\n' < "$RELEASE_FIXTURES" | tr ',' ' '); do
        cp "$assets/fixtures/$name" "$staging/$name"
      done
      # The development markers (the file the host compiles in too, and reads the same way: plain
      # text, any case): `everywhere` is absent from every file of the package, `page_and_theme`
      # from the page and the stylesheet.
      markers_of() {
        py -3 -c "import json,sys; print(*json.load(open(sys.argv[1]))[sys.argv[2]], sep='\n')" "$RELEASE_MARKERS" "$1" | tr -d '\r'
      }
      while IFS= read -r marker; do
        if grep -qaiF -e "$marker" "$staging"/*; then
          echo "release package still contains '$marker'" >&2
          exit 1
        fi
      done < <(markers_of everywhere)
      while IFS= read -r marker; do
        if grep -qaiF -e "$marker" "$staging/$page" "$staging/$theme" "$staging/$boot"; then
          echo "the release page or stylesheet still contains '$marker'" >&2
          exit 1
        fi
      done < <(markers_of page_and_theme)
      entry() {
        printf '{"name":"%s","bytes":%s,"sha256":"%s"}' "$(basename "$1")" \
          "$(wc -c < "$1" | tr -d ' ')" "$(sha256sum "$1" | cut -d' ' -f1)"
      }
      list() {
        local out=""
        for file in "$@"; do
          out+="${out:+,}$(entry "$file")"
        done
        printf '%s' "$out"
      }
      fixtures=()
      for name in $(tr -d '[]" \r\n' < "$RELEASE_FIXTURES" | tr ',' ' '); do
        fixtures+=("$staging/$name")
      done
      # The manifest names the file that plays each part of the page, so the host fixes no file
      # name: the loader and the module are the one .js and the one .wasm wasm-bindgen wrote.
      printf '{"profile":"release","roles":{"page":"%s","theme":"%s","script":"%s","module":"%s","boot":"%s","srd":"srd-manifest.json","lobby":"%s"},"files":[%s],"pages":[%s],"dice":[%s],"fixtures":[%s],"srd":[%s]}\n' \
        "$page" "$theme" "$(basename "${scripts[0]}")" "$(basename "${modules[0]}")" "$boot" "$lobby" \
        "$(list "${scripts[0]}" "${modules[0]}" "$staging/$boot")" \
        "$(list "$staging/$page" "$staging/$theme")" \
        "$(list "${dice_files[@]}")" "$(list "${fixtures[@]}")" "$(list "${srd_files[@]}")" \
        > "$staging/manifest.json"
      # The host's own package check, from the production binary, decides whether the release may
      # be promoted: nothing the host would refuse to start on is ever made the live package.
      cargo build -p df-table-host --bin df-table --no-default-features --locked
      checker="${CARGO_TARGET_DIR:-$ROOT/target}/debug/df-table"
      [[ -x "$checker.exe" ]] && checker="$checker.exe"
      py -3 "$ROOT/development/release-install.py" "$staging" "$PACKAGE_DIRECTORY" --         "$checker" check-package
      trap - EXIT
    fi
    ;;
  serve)
    # The world (the place, the bags, the memories, the persona states, the names given) is kept in
    # the file-backed owner's checkpoints, so a restart over the same directory finds it again.
    # Give --engine-store DIR to keep it elsewhere.
    store_arguments=(--engine-store "$ROOT/artifacts/tmp/engine-store")
    for argument in "$@"; do
      if [[ "$argument" == "--engine-store" ]]; then store_arguments=(); fi
    done
    exec cargo run -p df-table-host --bin df-table --locked -- serve "${store_arguments[@]}" "$@"
    ;;
  *)
    echo "unknown command: $command" >&2
    usage >&2
    exit 2
    ;;
esac
