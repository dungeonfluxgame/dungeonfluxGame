#!/usr/bin/env bash
# Start / stop / check the local staging mirror. STATUS: UNVERIFIED (no Docker daemon on the authoring machine).
#   deploy/scripts/staging-up.sh [up|down|config|ps|logs] [extra docker compose args, e.g. --profile runtime]
# `up` REFUSES to run while images.lock still holds a TODO-CI placeholder: nothing is started from an unpinned
# image. `config` renders the effective compose file without needing a daemon and is allowed with placeholders.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
command -v docker >/dev/null 2>&1 || { echo "missing tool: docker" >&2; exit 1; }
action=${1:-up}
if [ $# -gt 0 ]; then shift; fi

compose=(docker compose
  --project-directory "$root/deploy/compose"
  --file "$root/deploy/compose/staging.compose.yml"
  --env-file "$root/deploy/images/images.lock"
  --env-file "$root/deploy/compose/staging.env")

# The staging edge serves the RENDERED, allowlisted site (never raw docs/). `up` builds it with build-site.sh into
# DF_STAGING_SITE_DIR and records a stamp of everything it was built from; it refuses to start on an empty or
# stale tree.
site_dir=$(cd "$root/deploy/compose" && realpath -m "$(sed -n 's/^DF_STAGING_SITE_DIR=//p' staging.env)")
site_source_stamp() {
  (cd "$root" && {
    find docs content/customer-prices.json content/site-assets.json deploy/demo/site-release.env \
      deploy/scripts/site-tree.sh deploy/scripts/render-site.sh deploy/scripts/build-site.sh -type f -print0 \
      | sort -z | xargs -0 sha256sum
  } | sha256sum | cut -d' ' -f1)
}
ensure_site() {
  local stamp
  stamp=$(site_source_stamp)
  if [ ! -s "$site_dir/index.html" ] || [ "$(cat "$site_dir.stamp" 2>/dev/null)" != "$stamp" ]; then
    rm -rf "$site_dir.new"
    bash "$root/deploy/scripts/build-site.sh" "$root/docs" "$site_dir.new" "$root/deploy/demo/site-release.env"
    rm -rf "$site_dir"
    mv "$site_dir.new" "$site_dir"
    printf '%s' "$stamp" > "$site_dir.stamp"
  fi
  [ -s "$site_dir/index.html" ] && [ "$(cat "$site_dir.stamp")" = "$stamp" ] \
    || { echo "refusing to start: the staging site tree is empty or stale ($site_dir)" >&2; exit 1; }
}

case "$action" in
  up)
    if grep -v '^[[:space:]]*#' "$root/deploy/images/images.lock" | grep -q 'TODO-CI'; then
      echo "refusing to start: deploy/images/images.lock still has TODO-CI placeholders (CI fills the digests)" >&2
      exit 1
    fi
    [ -f "$root/artifacts/tmp/staging/secrets/postgres/db_admin_password" ] \
      || { echo "run deploy/scripts/staging-secrets.sh first" >&2; exit 1; }
    ensure_site
    "${compose[@]}" up --detach --wait "$@"
    ;;
  down) "${compose[@]}" down "$@" ;;
  config) "${compose[@]}" config "$@" ;;
  ps) "${compose[@]}" ps "$@" ;;
  logs) "${compose[@]}" logs "$@" ;;
  *) echo "unknown action: $action" >&2; exit 2 ;;
esac
