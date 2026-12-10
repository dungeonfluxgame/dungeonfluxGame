#!/usr/bin/env bash
set -Eeuo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
deploy_script=${PORTAL_DEPLOY_SCRIPT:-"$root/deploy/demo/deploy-portal.sh"}
service_unit=${PORTAL_SERVICE_UNIT:-"$root/deploy/demo/df-portal-hosted.service"}
[[ -f $deploy_script ]] || { printf 'missing portal deploy script: %s\n' "$deploy_script" >&2; exit 1; }

assert_contains() {
  grep -Fq -- "$1" "$2" || { printf 'missing portal deploy contract: %s (in %s)\n' "$1" "$2" >&2; exit 1; }
}

assert_contains 'ghcr.io/dungeonfluxgame/dungeonflux-portal' "$deploy_script"
assert_contains 'portal-current' "$deploy_script"
assert_contains 'portal-previous' "$deploy_script"
assert_contains 'docker pull "$image@$target_digest"' "$deploy_script"
assert_contains 'docker cp "$container:/usr/local/bin/df-portal-hosted"' "$deploy_script"
assert_contains 'docker cp "$container:/opt/dungeonflux/app/."' "$deploy_script"
assert_contains 'http://127.0.0.1:8099/app/healthz' "$deploy_script"
assert_contains 'rollback_on_error' "$deploy_script"
assert_contains 'systemctl restart df-portal-hosted.service' "$deploy_script"
assert_contains '^DF_ACCOUNTS_OPEN=false$' "$deploy_script"
assert_contains 'DF_PORTAL_MIGRATOR_DATABASE_URL' "$deploy_script"
assert_contains '/etc/dungeonflux/portal-migrator.env' "$deploy_script"
assert_contains 'run_portal_migration' "$deploy_script"
assert_contains 'apply_admin_tunnel_hook' "$deploy_script"
assert_contains 'ADMINFLOW_HOOK' "$deploy_script"
assert_contains 'mktemp -d /tmp/df-portal-upload.XXXXXX' "$deploy_script"
assert_contains 'verify_upload_file "$incoming_unit"' "$deploy_script"
! grep -Fq '63309' "$deploy_script" || { printf '%s\n' 'portal deploy touches the gameplay port' >&2; exit 1; }
! grep -Eq '^EnvironmentFile=.*portal-migrator\.env' "$service_unit" || {
  printf '%s\n' 'long-running portal service loads portal-migrator.env' >&2
  exit 1
}

# Systemd memory caps for the 512 MB droplet live on the unit.
assert_contains 'MemoryMax=128M' "$service_unit"
assert_contains 'MemoryHigh=96M' "$service_unit"
assert_contains 'ExecStart=/usr/bin/env DF_ACCOUNTS_OPEN=false DF_PROFILE=demo' "$service_unit"
assert_contains 'DF_OPERATOR_TUNNEL=false /opt/dungeonflux/bin/df-portal-hosted' "$service_unit"
assert_contains 'MemorySwapMax=0' "$service_unit"
assert_contains 'StateDirectory=dungeonflux-portal' "$service_unit"
assert_contains 'ReadWritePaths=/var/lib/dungeonflux-portal' "$service_unit"

! grep -Fq '\x27' "$deploy_script" || {
  printf '%s\n' 'portal deploy still contains broken POSIX ERE escape \x27' >&2
  exit 1
}

# Argument handling fails before any SSH work.
if bash "$deploy_script" >/dev/null 2>&1; then
  printf '%s\n' 'portal deploy accepted no arguments' >&2
  exit 1
fi
if bash "$deploy_script" not-a-digest >/dev/null 2>&1; then
  printf '%s\n' 'portal deploy accepted a malformed digest' >&2
  exit 1
fi
if bash "$deploy_script" sha256:xyz >/dev/null 2>&1; then
  printf '%s\n' 'portal deploy accepted a short digest' >&2
  exit 1
fi

# Revoked digests listed in deploy/images/revoked-images are refused before SSH (R5-33).
tmp_repo=$(mktemp -d)
trap 'rm -rf "$tmp_repo"' EXIT
mkdir -p "$tmp_repo/deploy/demo" "$tmp_repo/deploy/images" "$tmp_repo/empty-home"
cp "$deploy_script" "$tmp_repo/deploy/demo/deploy-portal.sh"
revoked_digest="sha256:$(printf '%064d' 7)"
commented_digest="sha256:$(printf '%064d' 8)"
allowed_digest="sha256:$(printf '%064d' 9)"
printf '# comment line\n\n# %s\n%s\n' "$commented_digest" "$revoked_digest" > "$tmp_repo/deploy/images/revoked-images"
if out=$(HOME="$tmp_repo/empty-home" bash "$tmp_repo/deploy/demo/deploy-portal.sh" "$revoked_digest" 2>&1); then
  printf '%s\n' 'portal deploy accepted a revoked digest' >&2
  exit 1
fi
grep -Fq 'Refusing revoked image digest' <<< "$out" || {
  printf 'expected revoked-digest error, got: %s\n' "$out" >&2
  exit 1
}
for ok_digest in "$commented_digest" "$allowed_digest"; do
  out=$(HOME="$tmp_repo/empty-home" bash "$tmp_repo/deploy/demo/deploy-portal.sh" "$ok_digest" 2>&1) || true
  grep -Fq 'SSH key is missing or unreadable' <<< "$out" || {
    printf 'non-revoked digest did not pass revocation check (%s): %s\n' "$ok_digest" "$out" >&2
    exit 1
  }
done

# L-10: legacy id_ed25519_dungeonfluxdnd SSH key fallback is removed.
! grep -Fq 'id_ed25519_dungeonfluxdnd' "$deploy_script" || {
  printf '%s\n' 'deploy-portal.sh still references legacy id_ed25519_dungeonfluxdnd SSH key' >&2
  exit 1
}
mkdir -p "$tmp_repo/legacy-home/.ssh"
printf 'legacy\n' > "$tmp_repo/legacy-home/.ssh/id_ed25519_dungeonfluxdnd"
out=$(HOME="$tmp_repo/legacy-home" bash "$tmp_repo/deploy/demo/deploy-portal.sh" "$allowed_digest" 2>&1) || true
grep -Fq 'SSH key is missing or unreadable' <<< "$out" || {
  printf 'deploy-portal.sh fell back to legacy id_ed25519_dungeonfluxdnd key: %s\n' "$out" >&2
  exit 1
}

printf '%s\n' 'portal deploy checks passed'
