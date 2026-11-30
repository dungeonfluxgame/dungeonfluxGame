#!/usr/bin/env bash
# The one allowlist for the public site tree. Copies only the public pages, assets and manifest files from a
# docs directory into an output directory, so development material (the README, demo footage, GitHub Pages
# files) is never published. deploy/demo/deploy.sh (the host upload) and deploy/demo/Dockerfile (the CI
# web-export) both call this script.
set -Eeuo pipefail

fail() { printf 'site tree: %s\n' "$1" >&2; exit 1; }
[[ $# -eq 2 ]] || fail 'usage: site-tree.sh <docs-directory> <output-directory>'
source_dir=$1
output_dir=$2
[[ -d "$source_dir" ]] || fail 'docs directory does not exist'
mkdir -p "$output_dir"

readonly public_entries=(
  index.html 404.html robots.txt sitemap.xml site.webmanifest styles.css
  assets app changelog de es fr help how-it-works legal news pricing rules status
)
for entry in "${public_entries[@]}"; do
  [[ -e "$source_dir/$entry" ]] || fail "public entry is missing: $entry"
  cp -a "$source_dir/$entry" "$output_dir/$entry"
done
rm -rf "$output_dir/assets/demo"
