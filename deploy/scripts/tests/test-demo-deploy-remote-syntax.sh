#!/usr/bin/env bash
# The demo deploy runs its body on the droplet through `bash -s` with a quoted heredoc, so
# `bash -n deploy.sh` only checks the outer script. This extracts the remote body and parses it,
# and refuses a body that installs the rollback handler or runs the rollout more than once.
set -Eeuo pipefail

readonly repository_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)"
readonly script="$repository_dir/deploy/demo/deploy.sh"
body="$(mktemp)"
trap 'rm -f "$body"' EXIT

awk "/<<'REMOTE'\$/ {capture = 1; next} /^REMOTE\$/ {capture = 0} capture" "$script" > "$body"
test -s "$body" || { echo 'remote deploy body not found' >&2; exit 1; }
bash -n "$body"
for pattern in '^rollback_on_error() {' '^trap rollback_on_error ERR' '^exec 8>'; do
  test "$(grep -c -- "$pattern" "$body")" -eq 1 || {
    printf 'remote deploy body must contain exactly one %s\n' "$pattern" >&2
    exit 1
  }
done
# The portal-deploy lock is taken before the first snapshot of the public site.
lock_line="$(grep -n '^exec 8>' "$body" | cut -d: -f1)"
snapshot_line="$(grep -n 'cp -a /opt/dungeonflux/site' "$body" | head -1 | cut -d: -f1)"
test "$lock_line" -lt "$snapshot_line" || { echo 'the lock must precede the snapshot' >&2; exit 1; }
# The failure path never touches the portal's app directory: the rollback handler restores only
# the public site, nothing snapshots or restores the app bundle, and a health timeout reaches the
# handler (a failing command, not an exit that would bypass the ERR trap).
handler="$(awk '/^rollback_on_error\(\) \{/ {capture = 1} capture {print} /^\}/ {if (capture) exit}' "$body")"
test -n "$handler" || { echo 'rollback handler not found' >&2; exit 1; }
if printf '%s\n' "$handler" | grep -q '/opt/dungeonflux/app'; then
  echo 'the rollback handler must not touch the portal app directory' >&2
  exit 1
fi
if grep -q 'app\.old' "$body"; then
  echo 'the app bundle must not be snapshotted or restored' >&2
  exit 1
fi
if grep -n 'Game container did not become healthy' "$body" | grep -q 'exit 1'; then
  echo 'a health timeout must reach the ERR handler, not exit past it' >&2
  exit 1
fi
# The game deploy never replaces the portal's app directory or lets its placeholder win: the
# merge line is run against temporary directories.
merge="$(grep -F 'cp -an "$staging/app.next/." /opt/dungeonflux/app/' "$body" | head -1 | sed 's/^ *//')"
test -n "$merge" || { echo 'the no-overwrite merge of the app bundle is missing' >&2; exit 1; }
work="$(mktemp -d)"
trap 'rm -rf "$work" "$body"' EXIT
mkdir -p "$work/staging/app.next" "$work/app/content"
printf 'portal shell' > "$work/app/index.html"
printf 'catalog' > "$work/app/content/adventures.json"
printf 'account placeholder' > "$work/staging/app.next/index.html"
printf 'sign in placeholder' > "$work/staging/app.next/sign-in.html"
merge="${merge//\$staging/$work/staging}"
merge="${merge//\/opt\/dungeonflux\/app/$work/app}"
present="$(grep -F 'xargs -0 -r ls -d' "$body" | head -1 | sed 's/^ *//')"
test -n "$present" || { echo 'the check that every uploaded file is present is missing' >&2; exit 1; }
present="${present//\$staging/$work/staging}"
present="${present//\/opt\/dungeonflux\/app/$work/app}"
# coreutils 9.2 to 9.4 report a file `cp -n` skipped as a failure: the merge still succeeds.
bash -c "set -Eeuo pipefail; cp() { command cp \"\$@\"; return 1; }; $merge; $present"
# A file the merge failed to place is caught by the presence check.
printf 'new placeholder' > "$work/staging/app.next/new.html"
if bash -c "set -Eeuo pipefail; cp() { return 1; }; $merge; $present" 2>/dev/null; then
  echo 'an uploaded file missing after the merge was not detected' >&2
  exit 1
fi
test "$(cat "$work/app/index.html")" = 'portal shell' || { echo 'the placeholder replaced the portal shell' >&2; exit 1; }
test -s "$work/app/content/adventures.json" || { echo 'the catalog was removed' >&2; exit 1; }
test -s "$work/app/sign-in.html" || { echo 'an absent file was not filled in' >&2; exit 1; }
echo 'demo deploy remote body checks passed'
