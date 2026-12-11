#!/usr/bin/env bash
set -Eeuo pipefail

readonly host='root@157.230.52.8'
readonly ssh_key="${DF_SSH_KEY:-${HOME}/.ssh/id_ed25519_dungeonflux}"
readonly script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
readonly repository_dir="$(cd -- "$script_dir/../.." && pwd)"
readonly temporary_dir="$(mktemp -d)"
remote_upload_dir=
cleanup() {
  if [[ -n "$remote_upload_dir" && "$remote_upload_dir" =~ ^/tmp/df-demo-upload\.[A-Za-z0-9]+$ ]]; then
    ssh -i "$ssh_key" "$host" bash -s -- "$remote_upload_dir" >/dev/null 2>&1 <<'CLEANUP' || true
set -Eeuo pipefail
[[ "$1" =~ ^/tmp/df-demo-upload\.[A-Za-z0-9]+$ ]] || exit 1
rm -rf -- "$1"
CLEANUP
  fi
  rm -rf "$temporary_dir"
}
trap cleanup EXIT

fail() { printf 'deploy: %s\n' "$1" >&2; exit 1; }
check_not_revoked() {
  local candidate=$1 revoked_file="$repository_dir/deploy/images/revoked-images" line
  [[ -f "$revoked_file" ]] || return 0
  while IFS= read -r line || [[ -n "$line" ]]; do
    line=${line%$'\r'}
    [[ -z "$line" || "$line" =~ ^[[:space:]]*(#.*)?$ ]] && continue
    [[ "$line" =~ ^sha256:[0-9a-f]{64}$ ]] || fail "Malformed entry in deploy/images/revoked-images: $line"
    if [[ "$line" == "$candidate" ]]; then
      fail "Refusing revoked image digest listed in deploy/images/revoked-images: $candidate"
    fi
  done < "$revoked_file"
}
if [[ $# -ne 1 ]]; then
  printf '%s\n' 'usage: deploy/demo/deploy.sh <sha256:digest|vX.Y.Z|latest|--rollback>' >&2
  exit 2
fi

mode=deploy
digest=$1
if [[ "$digest" == --rollback ]]; then
  mode=rollback
  digest=previous
elif [[ "$digest" == latest ]]; then
  printf '%s\n' 'Resolving latest successful demo-release run on main.'
  run_id="$(gh run list --workflow demo-release.yml --branch main --status success --limit 1 --json databaseId --jq '.[0].databaseId // empty')"
  [[ -n "$run_id" ]] || fail 'No successful demo-release run exists on main.'
  mkdir -p "$temporary_dir/digest"
  gh run download "$run_id" --name demo-digest --dir "$temporary_dir/digest"
  digest="$(<"$temporary_dir/digest/demo-digest.txt")"
elif [[ "$digest" =~ ^v?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]]; then
  printf 'Resolving immutable digest for ghcr.io/dungeonfluxgame/dungeonflux-demo:%s.\n' "$digest"
  digest="$(docker buildx imagetools inspect "ghcr.io/dungeonfluxgame/dungeonflux-demo:${digest}" --format '{{json .Manifest.Digest}}' | tr -d '"')"
fi
if [[ "$mode" == deploy ]]; then
  [[ "$digest" =~ ^sha256:[a-f0-9]{64}$ ]] || fail 'Expected a sha256 digest, SemVer tag (vX.Y.Z), or latest.'
  check_not_revoked "$digest"
fi
[[ -r "$ssh_key" ]] || fail "SSH key is missing or unreadable: $ssh_key"
if [[ "$mode" == deploy ]]; then

  public_dir="$temporary_dir/public"
  mkdir -p "$public_dir"
  git -C "$repository_dir" archive HEAD docs | tar -x -C "$public_dir"
  # Publish only the public site: the shared allowlist keeps development material out.
  site_dir="$public_dir/site"
  bash "$script_dir/../scripts/site-tree.sh" "$public_dir/docs" "$site_dir"
  # The renderer's configuration: the hosted price catalog and the site assets file, read from the same
  # commit as the pages (DF_CUSTOMER_PRICES overrides the catalog). They are uploaded with the renderer, never published.
  render_config_dir="$temporary_dir/render-config"
  mkdir -p "$render_config_dir"
  git -C "$repository_dir" show HEAD:content/customer-prices.json > "$render_config_dir/customer-prices.json"
  git -C "$repository_dir" show HEAD:content/site-assets.json > "$render_config_dir/site-assets.json"
  if [[ -n "${DF_CUSTOMER_PRICES:-}" ]]; then
    cp -- "$DF_CUSTOMER_PRICES" "$render_config_dir/customer-prices.json"
  fi
  # Refuse before uploading anything when the pages and the catalog disagree (an unknown pace, an inexact amount).
  precheck_dir="$temporary_dir/precheck"
  cp -a "$site_dir" "$precheck_dir"
  precheck_env="$temporary_dir/precheck-business.env"
  printf '%s\n' DF_LEGAL_ENTITY_NAME=check DF_LEGAL_ENTITY_KIND=check DF_TRADING_NAME=check \
    DF_SUPPORT_EMAIL=support@example.test DF_BILLING_EMAIL=billing@example.test DF_PRIVACY_EMAIL=privacy@example.test \
    DF_SECURITY_EMAIL=security@example.test 'DF_STATEMENT_DESCRIPTOR=CHECK ONLY' DF_SELLER_PUBLISHED=false > "$precheck_env"
  DF_CUSTOMER_PRICES="$render_config_dir/customer-prices.json" DF_SITE_ASSETS="$render_config_dir/site-assets.json" \
    bash "$script_dir/../scripts/render-site.sh" "$precheck_dir" "$precheck_env" >/dev/null \
    || fail 'the pages disagree with the price catalog or the site assets file'
  tar -C "$render_config_dir" -czf "$temporary_dir/render-config.tar.gz" .
  mkdir -p "$site_dir/app/sign-in" "$site_dir/app/sign-up"
  app_dir="$temporary_dir/app"
  mkdir -p "$app_dir/sign-in" "$app_dir/sign-up"
  fallback_page="$temporary_dir/account-placeholder.html"
  cat > "$fallback_page" <<'HTML'
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Accounts | DungeonFlux</title>
</head>
<body>
  <main>
    <h1>Account access</h1>
    <p>Accounts open with the early-access pilot.</p>
  </main>
</body>
</html>
HTML
  for page in index.html sign-in/index.html sign-up/index.html; do
    source_page="$repository_dir/docs/app/$page"
    if [[ ! -s "$source_page" ]]; then
      source_page="$site_dir/app/$page"
    fi
    if [[ ! -s "$source_page" ]]; then
      source_page="$fallback_page"
    fi
    cp "$source_page" "$app_dir/$page"
    cp "$source_page" "$site_dir/app/$page"
  done
  tar -C "$site_dir" -czf "$temporary_dir/site.tar.gz" .
  tar -C "$app_dir" -czf "$temporary_dir/app.tar.gz" .
fi

candidate_upload_dir="$(ssh -i "$ssh_key" "$host" bash -s <<'PREPARE'
set -Eeuo pipefail
umask 077
upload_dir="$(mktemp -d /tmp/df-demo-upload.XXXXXX)"
chmod 0700 "$upload_dir"
[[ "$(stat -c '%u:%a' "$upload_dir")" == '0:700' ]]
printf '%s\n' "$upload_dir"
PREPARE
)"
[[ "$candidate_upload_dir" =~ ^/tmp/df-demo-upload\.[A-Za-z0-9]+$ ]] || fail 'Host returned an invalid private upload directory.'
remote_upload_dir="$candidate_upload_dir"
if [[ "$mode" == deploy ]]; then
  scp -i "$ssh_key" "$script_dir/compose.yml" "$host:$remote_upload_dir/compose.yml"
  scp -i "$ssh_key" "$script_dir/../scripts/render-site.sh" "$host:$remote_upload_dir/render-site.sh"
  scp -i "$ssh_key" "$temporary_dir/site.tar.gz" "$host:$remote_upload_dir/site.tar.gz"
  scp -i "$ssh_key" "$temporary_dir/app.tar.gz" "$host:$remote_upload_dir/app.tar.gz"
  scp -i "$ssh_key" "$temporary_dir/render-config.tar.gz" "$host:$remote_upload_dir/render-config.tar.gz"
  compose_sha256="$(sha256sum -- "$script_dir/compose.yml" | cut -d ' ' -f 1)"
  renderer_sha256="$(sha256sum -- "$script_dir/../scripts/render-site.sh" | cut -d ' ' -f 1)"
  site_sha256="$(sha256sum -- "$temporary_dir/site.tar.gz" | cut -d ' ' -f 1)"
  app_sha256="$(sha256sum -- "$temporary_dir/app.tar.gz" | cut -d ' ' -f 1)"
  render_config_sha256="$(sha256sum -- "$temporary_dir/render-config.tar.gz" | cut -d ' ' -f 1)"
fi

printf 'Deploying to %s.\n' "$host"
ssh -i "$ssh_key" "$host" bash -s -- "$mode" "$digest" "$remote_upload_dir" "${compose_sha256:-}" "${renderer_sha256:-}" "${site_sha256:-}" "${app_sha256:-}" "${render_config_sha256:-}" <<'REMOTE'
set -Eeuo pipefail
mode=$1
requested_digest=$2
incoming_dir=$3
compose_sha256=$4
renderer_sha256=$5
site_sha256=$6
app_sha256=$7
render_config_sha256=$8
image='ghcr.io/dungeonfluxgame/dungeonflux-demo'
directory='/opt/dungeonflux/demo'
current_file="$directory/current"
previous_file="$directory/previous"
compose_file="$directory/compose.yml"
staging=
incoming_compose="$incoming_dir/compose.yml"
incoming_site="$incoming_dir/site.tar.gz"
incoming_app="$incoming_dir/app.tar.gz"
incoming_renderer="$incoming_dir/render-site.sh"
incoming_render_config="$incoming_dir/render-config.tar.gz"

verify_upload_directory() {
  local owner_mode
  [[ "$incoming_dir" =~ ^/tmp/df-demo-upload\.[A-Za-z0-9]+$ && -d "$incoming_dir" && ! -L "$incoming_dir" ]] || {
    echo 'Private upload directory is missing or invalid.' >&2
    exit 1
  }
  owner_mode=$(stat -c '%u:%a' -- "$incoming_dir")
  [[ "$owner_mode" == '0:700' ]] || { echo 'Private upload directory ownership or mode is invalid.' >&2; exit 1; }
}

verify_upload_file() {
  local path=$1
  local expected_sha256=$2
  local owner mode actual_sha256
  [[ -f "$path" && ! -L "$path" && "$expected_sha256" =~ ^[a-f0-9]{64}$ ]] || {
    echo 'Uploaded file is missing or invalid.' >&2
    exit 1
  }
  read -r owner mode < <(stat -c '%u %a' -- "$path")
  [[ "$owner" == 0 ]] || { echo 'Uploaded file is not owned by root.' >&2; exit 1; }
  (( (8#$mode & 0022) == 0 )) || { echo 'Uploaded file is group or other writable.' >&2; exit 1; }
  actual_sha256=$(sha256sum -- "$path")
  actual_sha256=${actual_sha256%% *}
  [[ "$actual_sha256" == "$expected_sha256" ]] || { echo 'Uploaded file checksum mismatch.' >&2; exit 1; }
}

verify_upload_directory
cleanup_upload_dir() {
  if [[ -n "${staging:-}" ]]; then
    rm -rf -- "$staging"
  fi
  rm -rf -- "$incoming_dir"
}
trap cleanup_upload_dir EXIT

[[ -f /etc/dungeonflux/demo.env ]] || { echo 'Missing owner-managed /etc/dungeonflux/demo.env.' >&2; exit 1; }
[[ -r /etc/dungeonflux/business.env ]] || { echo 'Missing owner-managed /etc/dungeonflux/business.env.' >&2; exit 1; }
if [[ "$mode" == deploy ]]; then
  verify_upload_file "$incoming_compose" "$compose_sha256"
  verify_upload_file "$incoming_renderer" "$renderer_sha256"
  verify_upload_file "$incoming_site" "$site_sha256"
  verify_upload_file "$incoming_app" "$app_sha256"
  verify_upload_file "$incoming_render_config" "$render_config_sha256"
fi
business_env=/etc/dungeonflux/business.env
portal_unit=/etc/systemd/system/df-portal-hosted.service

# The portal's own answer about its configuration: the JSON `df-portal-hosted --check-config` prints (its
# environment validated by the portal, the checkout it would offer, the catalog file it resolves and the
# effective published price version in the database). It runs in a transient unit that copies the service's
# Environment=, EnvironmentFile= and forced `/usr/bin/env` assignments, so it sees what the service sees.
portal_readiness() {
  local line forced token
  local -a properties=() forced_args=()
  while IFS= read -r line; do properties+=(-p "$line"); done < <(grep -E '^(Environment|EnvironmentFile)=' "$portal_unit")
  forced=$(sed -n 's|^ExecStart=/usr/bin/env \(.*\) /opt/dungeonflux/bin/df-portal-hosted$|\1|p' "$portal_unit")
  if [[ -n "$forced" ]]; then
    read -r -a forced_args <<< "$forced"
    for token in "${forced_args[@]}"; do
      [[ "$token" =~ ^[A-Z][A-Z0-9_]*=[A-Za-z0-9_./:@+-]+$ ]] || {
        echo "Invalid forced environment assignment in $portal_unit: $token" >&2
        return 1
      }
    done
  fi
  timeout 60 systemd-run --quiet --pipe --wait --collect -p User=dungeonflux -p WorkingDirectory=/opt/dungeonflux -p RuntimeMaxSec=45 \
    "${properties[@]}" /usr/bin/env "${forced_args[@]}" /opt/dungeonflux/bin/df-portal-hosted --check-config
}

# Renders the uploaded site against the live configuration. It runs after the portal-deploy lock is held,
# so the portal's bundle and catalog cannot change between the comparison and the render. The site must
# agree with the portal's own answer (`--check-portal`); a portal binary without `--check-config`, or an
# answer that is not JSON, refuses the deploy.
render_public_site() {
  mkdir "$staging/render-config"
  tar -xzf "$incoming_render_config" -C "$staging/render-config"
  local portal_state
  portal_readiness > "$staging/portal-readiness.json" || {
    echo 'Refusing to render the site: the portal could not report its configuration (--check-config).' >&2
    exit 1
  }
  portal_state=$(env -u DF_ACCOUNTS_OPEN -u DF_PILOT_OPEN -u DF_PURCHASES_OPEN bash "$incoming_renderer" --check-portal \
    "$business_env" "$staging/portal-readiness.json" "$staging/render-config/customer-prices.json") || {
    echo 'Refusing to render the site: it disagrees with the portal.' >&2
    exit 1
  }
  env -u DF_ACCOUNTS_OPEN -u DF_PILOT_OPEN DF_PURCHASES_OPEN="${portal_state#DF_PURCHASES_OPEN=}" \
    DF_CUSTOMER_PRICES="$staging/render-config/customer-prices.json" DF_SITE_ASSETS="$staging/render-config/site-assets.json" \
    bash "$incoming_renderer" "$staging/site.next" "$business_env"
  if grep -RIEq 'dev@example\.test|test-fakes|Development:' "$staging/site.next" "$staging/app.next"; then
    echo 'Refusing to deploy public files containing development-only content.' >&2
    exit 1
  fi
  chmod -R a+rX "$staging/site.next" "$staging/app.next"
}

install -d -m 0750 "$directory"
install -d -m 0755 /opt/dungeonflux
staging=$(mktemp -d "$directory/.demo-deploy.XXXXXX")
chmod 0700 "$staging"
if [[ "$mode" == rollback ]]; then
  [[ -s "$previous_file" ]] || { echo 'No previous image digest is recorded.' >&2; exit 1; }
  [[ -s "$directory/compose.previous.yml" ]] || { echo 'Previous deployment configuration is incomplete.' >&2; exit 1; }
  target_digest=$(cat "$previous_file")
  cp "$directory/compose.previous.yml" "$staging/compose.next.yml"
else
  target_digest=$requested_digest
  [[ "$target_digest" =~ ^sha256:[a-f0-9]{64}$ ]] || { echo 'Invalid image digest.' >&2; exit 1; }
  [[ -s "$incoming_compose" && -s "$incoming_renderer" && -s "$incoming_site" && -s "$incoming_app" ]] || {
    echo 'Uploaded public site or compose files are missing.' >&2; exit 1;
  }
  cp "$incoming_compose" "$staging/compose.next.yml"
  mkdir "$staging/site.next" "$staging/app.next"
  tar -xzf "$incoming_site" -C "$staging/site.next"
  tar -xzf "$incoming_app" -C "$staging/app.next"
  [[ -s "$staging/site.next/index.html" && -s "$staging/app.next/index.html" ]]
fi
[[ "$target_digest" =~ ^sha256:[a-f0-9]{64}$ ]] || { echo 'Recorded target digest is malformed.' >&2; exit 1; }
old_current=
old_previous=
[[ ! -s "$current_file" ]] || old_current=$(cat "$current_file")
[[ ! -s "$previous_file" ]] || old_previous=$(cat "$previous_file")
for value in "$old_current" "$old_previous"; do
  [[ -z "$value" || "$value" =~ ^sha256:[a-f0-9]{64}$ ]] || { echo 'Recorded digest is malformed.' >&2; exit 1; }
done
# The portal deploy (deploy-portal.sh) installs the adventure catalog and card pictures into the same
# app directory and holds this lock while it does. The lock is taken before anything is snapshotted
# and held until this script exits (a rollback included), so no deploy or rollback restores a stale
# bundle over a concurrent portal deployment.
exec 8>"$directory/portal-deploy.lock"
flock -w 120 8 || { echo 'A portal deployment is still active.' >&2; exit 1; }
[[ "$mode" != deploy ]] || render_public_site
[[ ! -f "$compose_file" ]] || cp "$compose_file" "$staging/compose.old.yml"
[[ ! -d /opt/dungeonflux/site ]] || cp -a /opt/dungeonflux/site "$staging/site.old"
rollback_on_error() {
  result=$?
  trap - ERR
  set +e
  # Only the public site is restored. The app directory belongs to the portal deploy and the
  # running portal serves from it: this script only ever adds absent files to it, so there is
  # nothing of ours to take back, and it is never removed or replaced here, whatever failed.
  rm -rf /opt/dungeonflux/site
  [[ ! -d "$staging/site.old" ]] || mv "$staging/site.old" /opt/dungeonflux/site
  if [[ -f "$staging/compose.old.yml" ]]; then cp "$staging/compose.old.yml" "$compose_file"; else rm -f "$compose_file"; fi
  if [[ -n "$old_current" ]]; then
    printf '%s\n' "$old_current" > "$current_file"
    DEMO_DIGEST="$old_current" docker compose --project-directory "$directory" -f "$compose_file" up -d
  else
    rm -f "$current_file"
    DEMO_DIGEST="$target_digest" docker compose --project-directory "$directory" -f "$staging/compose.next.yml" down
  fi
  if [[ -n "$old_previous" ]]; then printf '%s\n' "$old_previous" > "$previous_file"; else rm -f "$previous_file"; fi
  rm -rf "$staging"
  exit "$result"
}
trap rollback_on_error ERR

# Pre-pull free-space guard: if / has less than 10 GB free, prune unused images and build cache first.
avail_kb="$(df -Pk / | awk 'NR==2 {print $4}')"
if [[ "$avail_kb" =~ ^[0-9]+$ ]] && (( avail_kb < 10485760 )); then
  printf 'Low disk space on / (%s KB free < 10485760 KB); pruning unused Docker images and build cache before pull.\n' "$avail_kb"
  docker image prune -af || true
  docker builder prune -af || true
  df -h /
fi

if [[ "$mode" == rollback ]]; then
  printf 'Rolling back to %s@%s\n' "$image" "$target_digest"
  docker pull "$image@$target_digest"
else
  printf 'Pulling %s@%s\n' "$image" "$target_digest"
  docker pull "$image@$target_digest"
fi
[[ -z "$old_current" ]] || printf '%s\n' "$old_current" > "$previous_file"
printf '%s\n' "$target_digest" > "$current_file"
install -m 0644 "$staging/compose.next.yml" "$compose_file"
DEMO_DIGEST="$target_digest" docker compose --project-directory "$directory" -f "$compose_file" up -d
healthy=false
for attempt in $(seq 1 36); do
  status=$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}missing{{end}}' dungeonflux-demo-game 2>/dev/null || true)
  if [[ "$status" == healthy ]]; then healthy=true; break; fi
  sleep 5
done
if [[ "$healthy" != true ]]; then
  # A failing command here (not an exit) so the ERR handler restores the previous deployment.
  echo 'Game container did not become healthy within three minutes.' >&2
  false
fi

if [[ "$mode" == deploy ]]; then
  # The app directory belongs to the portal deploy (deploy-portal.sh): it holds the real
  # index.html the portal serves, the catalog and the card pictures. This upload carries only the
  # account placeholder pages, so it is merged in without overwriting anything that exists (the
  # running portal's files win, the placeholders fill only what is absent on a first install), and
  # the directory is never replaced.
  rm -rf /opt/dungeonflux/site
  mv "$staging/site.next" /opt/dungeonflux/site
  if [[ -d /opt/dungeonflux/app ]]; then
    # `cp -n` exits non-zero when it skips an existing file on some coreutils releases (9.2 to
    # 9.4) and zero on others, so its status is not the check: afterwards every file of the
    # upload must be present in the app directory.
    cp -an "$staging/app.next/." /opt/dungeonflux/app/ || true
    (cd "$staging/app.next" && find . -type f -print0) | (cd /opt/dungeonflux/app && xargs -0 -r ls -d -- >/dev/null)
  else
    mv "$staging/app.next" /opt/dungeonflux/app
  fi
fi
nginx -t
systemctl reload nginx
if [[ -f "$staging/compose.old.yml" ]]; then install -m 0644 "$staging/compose.old.yml" "$directory/compose.previous.yml"; else rm -f "$directory/compose.previous.yml"; fi
rm -rf "$staging"
trap - ERR
# Prune old unused images (preserving active running images; never touches volumes or host data) so disk stays clean.
docker image prune -af || true
echo 'Disk space after post-deploy image cleanup:'
df -h /
printf 'Deployment complete: %s@%s\n' "$image" "$target_digest"
REMOTE
printf '%s\n' 'Deployment command finished.'
