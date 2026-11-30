#!/usr/bin/env bash
# Produces the rendered, allowlisted public site in one step: the allowlist (site-tree.sh) and then the
# configuration render (render-site.sh). The release export, the Docker web-export, CI, the staging mount and
# preview copies all use this script, so raw docs/ is never published or served.
#
#   deploy/scripts/build-site.sh <docs-directory> <output-directory> [business-env-file]
#
# The business env defaults to deploy/demo/site-release.env (accounts, pilot and purchases closed). A preview of
# the open state: DF_ACCOUNTS_OPEN=true DF_PILOT_OPEN=true DF_PURCHASES_OPEN=true build-site.sh docs <dir>
# The output directory must not exist or must be empty; the script never deletes anything.
set -Eeuo pipefail

fail() { printf 'site build: %s\n' "$1" >&2; exit 1; }
[[ $# -ge 2 && $# -le 3 ]] || fail 'usage: build-site.sh <docs-directory> <output-directory> [business-env-file]'
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
docs_dir=$1
output_dir=$2
env_file=${3:-$script_dir/../demo/site-release.env}
if [[ -e "$output_dir" ]]; then
  [[ -d "$output_dir" && -z "$(ls -A "$output_dir")" ]] || fail "output directory is not empty: $output_dir"
fi
bash "$script_dir/site-tree.sh" "$docs_dir" "$output_dir"
bash "$script_dir/render-site.sh" "$output_dir" "$env_file"
