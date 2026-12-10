#!/usr/bin/env bash
set -Eeuo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
deploy_script=${DEPLOY_SCRIPT:-"$root/deploy/demo/deploy.sh"}

assert_contains() {
  grep -Fq -- "$1" "$deploy_script" || {
    printf 'missing deployment security contract: %s\n' "$1" >&2
    exit 1
  }
}

! grep -Fq '/tmp/df-demo-$run_token-' "$deploy_script" || {
  printf '%s\n' 'deployment still uploads to a predictable shared /tmp path' >&2
  exit 1
}
! grep -Fq '/tmp/df-demo-deploy-' "$deploy_script" || {
  printf '%s\n' 'deployment still stages inside a predictable /tmp path' >&2
  exit 1
}
assert_contains 'mktemp -d /tmp/df-demo-upload.XXXXXX'
assert_contains 'mktemp -d "$directory/.demo-deploy.XXXXXX"'
assert_contains "stat -c '%u:%a' -- \"\$incoming_dir\""
assert_contains "stat -c '%u %a' -- \"\$path\""
assert_contains '(( (8#$mode & 0022) == 0 ))'
assert_contains '[[ "$actual_sha256" == "$expected_sha256" ]]'
for file in compose renderer site app render_config; do
  assert_contains "verify_upload_file \"\$incoming_$file\""
done
assert_contains 'trap cleanup_upload_dir EXIT'
assert_contains 'check_not_revoked "$digest"'

# Revoked digests listed in deploy/images/revoked-images are refused before SSH (R5-33).
tmp_repo=$(mktemp -d)
trap 'rm -rf "$tmp_repo"' EXIT
mkdir -p "$tmp_repo/deploy/demo" "$tmp_repo/deploy/images" "$tmp_repo/empty-home"
cp "$deploy_script" "$tmp_repo/deploy/demo/deploy.sh"
revoked_digest="sha256:$(printf '%064d' 7)"
commented_digest="sha256:$(printf '%064d' 8)"
allowed_digest="sha256:$(printf '%064d' 9)"
printf '# comment line\n\n# %s\n%s\n' "$commented_digest" "$revoked_digest" > "$tmp_repo/deploy/images/revoked-images"
if out=$(HOME="$tmp_repo/empty-home" bash "$tmp_repo/deploy/demo/deploy.sh" "$revoked_digest" 2>&1); then
  printf '%s\n' 'demo deploy accepted a revoked digest' >&2
  exit 1
fi
grep -Fq 'Refusing revoked image digest' <<< "$out" || {
  printf 'expected revoked-digest error, got: %s\n' "$out" >&2
  exit 1
}
for ok_digest in "$commented_digest" "$allowed_digest"; do
  out=$(HOME="$tmp_repo/empty-home" bash "$tmp_repo/deploy/demo/deploy.sh" "$ok_digest" 2>&1) || true
  grep -Fq 'SSH key is missing or unreadable' <<< "$out" || {
    printf 'non-revoked digest did not pass revocation check (%s): %s\n' "$ok_digest" "$out" >&2
    exit 1
  }
done

# L-10: legacy id_ed25519_dungeonfluxdnd SSH key fallback is removed.
! grep -Fq 'id_ed25519_dungeonfluxdnd' "$deploy_script" || {
  printf '%s\n' 'deploy.sh still references legacy id_ed25519_dungeonfluxdnd SSH key' >&2
  exit 1
}
mkdir -p "$tmp_repo/legacy-home/.ssh"
printf 'legacy\n' > "$tmp_repo/legacy-home/.ssh/id_ed25519_dungeonfluxdnd"
out=$(HOME="$tmp_repo/legacy-home" bash "$tmp_repo/deploy/demo/deploy.sh" "$allowed_digest" 2>&1) || true
grep -Fq 'SSH key is missing or unreadable' <<< "$out" || {
  printf 'deploy.sh fell back to legacy id_ed25519_dungeonfluxdnd key: %s\n' "$out" >&2
  exit 1
}

printf '%s\n' 'demo deployment upload security checks passed'
