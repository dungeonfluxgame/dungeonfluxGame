#!/usr/bin/env bash
set -Eeuo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
mkdir -p "$root/artifacts/tmp/agents"
temporary_dir=$(mktemp -d "$root/artifacts/tmp/agents/ACCOUNTSCLOSED-profile.XXXXXX")
trap 'rm -rf "$temporary_dir"' EXIT
settings="$temporary_dir/profile.env"

make_demo_env() {
  cp "$root/deploy/profiles/demo.env" "$settings"
  if [[ $# -gt 0 ]]; then
    printf '%s\n' "$@" >> "$settings"
  fi
}

replace_demo_key() {
  local key=$1 value=$2
  cp "$root/deploy/profiles/demo.env" "$settings"
  sed -i -E "s|^${key}=.*|${key}=${value}|" "$settings"
}

make_demo_env 'DF_ACCOUNTS_OPEN=false'
bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null

make_demo_env 'DF_ACCOUNTS_OPEN=true'
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted open accounts without launch confirmation' >&2
  exit 1
fi
make_demo_env 'DF_ACCOUNTS_OPEN=true' 'DF_ACCOUNTS_OPEN_CONFIRMED=yes'
bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null

make_demo_env 'DF_ACCOUNTS_OPEN=maybe'
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted an invalid DF_ACCOUNTS_OPEN value' >&2
  exit 1
fi

# M15: demo enforces dev-flag, HTTPS-origin, dotenv-off, live-provider, and Stripe-only (DF_PAYPAL_LIVE) guards.
replace_demo_key DF_GAMEPLAY_DEV_CONTROL on
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted DF_GAMEPLAY_DEV_CONTROL=on' >&2
  exit 1
fi

replace_demo_key DF_DEV_ACCOUNTS true
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted DF_DEV_ACCOUNTS=true' >&2
  exit 1
fi

replace_demo_key DF_GAMEPLAY_PUBLIC_URL 'http://dungeonflux.com'
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted HTTP DF_GAMEPLAY_PUBLIC_URL' >&2
  exit 1
fi

replace_demo_key DF_GAMEPLAY_ALLOWED_ORIGINS 'http://dungeonflux.com'
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted HTTP DF_GAMEPLAY_ALLOWED_ORIGINS' >&2
  exit 1
fi

replace_demo_key DF_GAMEPLAY_LOAD_DOTENV on
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted DF_GAMEPLAY_LOAD_DOTENV=on' >&2
  exit 1
fi

replace_demo_key DF_GAMEPLAY_PROVIDER_MODE fake
if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'demo accepted DF_GAMEPLAY_PROVIDER_MODE=fake' >&2
  exit 1
fi

for truthy in true TRUE 1 yes YES on On; do
  make_demo_env "DF_PAYPAL_LIVE=$truthy"
  if bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null 2>&1; then
    printf 'demo accepted DF_PAYPAL_LIVE=%s\n' "$truthy" >&2
    exit 1
  fi
done
make_demo_env 'DF_PAYPAL_LIVE=false'
bash "$root/deploy/profiles/check-profile.sh" demo "$settings" >/dev/null

# Production profile accepts valid production.env + business.env and rejects DF_PAYPAL_LIVE=true.
mkdir -p "$temporary_dir/secrets"
cp "$root/deploy/demo/site-release.env" "$temporary_dir/secrets/business.env"
cp "$root/deploy/profiles/production.env" "$settings"
sed -i -E "s|^DF_SECRET_ENV_DIR=.*|DF_SECRET_ENV_DIR=$temporary_dir/secrets|" "$settings"
bash "$root/deploy/profiles/check-profile.sh" production "$settings" >/dev/null

printf '%s\n' 'DF_PAYPAL_LIVE=true' >> "$settings"
if bash "$root/deploy/profiles/check-profile.sh" production "$settings" >/dev/null 2>&1; then
  printf '%s\n' 'production accepted DF_PAYPAL_LIVE=true' >&2
  exit 1
fi

printf '%s\n' 'DF_ACCOUNTS_OPEN=true' > "$settings"
bash "$root/deploy/profiles/check-profile.sh" development "$settings" >/dev/null

# L-10: inspecting a Docker image always removes the created container ID (not the temp binary path) on exit.
fake_bin="$temporary_dir/bin"
mkdir -p "$fake_bin"
docker_log="$temporary_dir/docker.log"
cat > "$fake_bin/docker" <<'DOCKER'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "${FAKE_DOCKER_LOG:?}"
case "${1:-}" in
  image)
    if [[ "${2:-}" == inspect ]]; then
      if [[ "${3:-}" == --format ]]; then
        printf '["/usr/local/bin/df-transport-fixture"] ["--gameplay-demo"]\n'
      fi
      exit 0
    fi
    ;;
  create)
    printf '%s\n' 'fake-container-123'
    exit 0
    ;;
  cp)
    [[ "${FAKE_DOCKER_CP_FAIL:-0}" == 0 ]] || exit 1
    printf 'DF_BUILD_INFO_V1\n' > "${3:?}"
    exit 0
    ;;
  rm)
    exit 0
    ;;
esac
exit 1
DOCKER
chmod +x "$fake_bin/docker"
make_demo_env 'DF_ACCOUNTS_OPEN=false'
: > "$docker_log"
FAKE_DOCKER_LOG="$docker_log" PATH="$fake_bin:$PATH" bash "$root/deploy/profiles/check-profile.sh" demo "$settings" fake-demo:test >/dev/null
grep -Fxq 'rm -f fake-container-123' "$docker_log" || {
  printf 'check-profile.sh leaked Docker container on success: %s\n' "$(cat "$docker_log")" >&2
  exit 1
}
: > "$docker_log"
if FAKE_DOCKER_LOG="$docker_log" FAKE_DOCKER_CP_FAIL=1 PATH="$fake_bin:$PATH" bash "$root/deploy/profiles/check-profile.sh" demo "$settings" fake-demo:test >/dev/null 2>&1; then
  printf '%s\n' 'check-profile.sh accepted an image when docker cp failed' >&2
  exit 1
fi
grep -Fxq 'rm -f fake-container-123' "$docker_log" || {
  printf 'check-profile.sh leaked Docker container on docker cp failure: %s\n' "$(cat "$docker_log")" >&2
  exit 1
}
printf '%s\n' 'profile account guard tests passed'
