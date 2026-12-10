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
# One source for the site path: DF_STAGING_SITE_DIR (the environment, else staging.env), resolved once to an
# absolute path that the build, the stamp check and compose all use.
configured_site_dir=${DF_STAGING_SITE_DIR:-$(sed -n 's/^DF_STAGING_SITE_DIR=//p' "$root/deploy/compose/staging.env")}
allowed_tmp_root=$(realpath -m "$root/artifacts/tmp")
[ -n "$configured_site_dir" ] || { echo "refusing: DF_STAGING_SITE_DIR must not be empty" >&2; exit 1; }
case "$configured_site_dir" in
  *[[:space:]]*|*'*'*|*'?'*|*'['*|*']'*)
    echo "refusing: DF_STAGING_SITE_DIR contains whitespace or glob characters: $configured_site_dir" >&2
    exit 1
    ;;
esac
site_dir=$(cd "$root/deploy/compose" && realpath -m -- "$configured_site_dir")
case "$site_dir" in
  /*) ;;
  *) echo "refusing: DF_STAGING_SITE_DIR must resolve to an absolute path (got: $site_dir)" >&2; exit 1 ;;
esac
case "$site_dir" in
  "$allowed_tmp_root"/?*) ;;
  *)
    echo "refusing: DF_STAGING_SITE_DIR must resolve strictly beneath $allowed_tmp_root/ (got: $site_dir)" >&2
    exit 1
    ;;
esac
case "$site_dir" in
  *..*|*[[:space:]]*|*'*'*|*'?'*|*'['*|*']'*)
    echo "refusing: suspicious DF_STAGING_SITE_DIR path: $site_dir" >&2
    exit 1
    ;;
esac
export DF_STAGING_SITE_DIR="$site_dir"
# The edge's CSP style and font origins, derived from the font entry of the site assets file.
site_origins() {
  perl -MJSON::PP -e '
    local $/; open my $h, "<", $ARGV[0] or die; my $fonts = decode_json(<$h>)->{fonts};
    sub origin { $_[0] =~ m{^(https?://[^/]+)} ? $1 : "" }
    my $style = origin($fonts->{stylesheet} // "");
    my %seen; my @font = grep { $_ ne "" && $_ ne $style && !$seen{$_}++ } map { origin($_->{href}) } @{ $fonts->{preconnect} // [] };
    print "DF_SITE_STYLE_ORIGINS=$style\nDF_SITE_FONT_ORIGINS=", join(" ", @font), "\n";' "$root/content/site-assets.json"
}
while IFS='=' read -r name value; do export "$name=$value"; done < <(site_origins)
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
    rm -rf -- "$site_dir.new"
    bash "$root/deploy/scripts/build-site.sh" "$root/docs" "$site_dir.new" "$root/deploy/demo/site-release.env"
    rm -rf -- "$site_dir"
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
