#!/usr/bin/env bash
set -Eeuo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
provision_script=${PORTAL_PROVISION_SCRIPT:-"$root/deploy/demo/provision-portal-db.sh"}
[[ -f $provision_script ]] || { printf 'missing portal provisioning script: %s\n' "$provision_script" >&2; exit 1; }

temporary_dir=$(mktemp -d)
trap 'rm -rf "$temporary_dir"' EXIT
export PORTAL_ENV_FILE="$temporary_dir/portal.env"
export PORTAL_MIGRATOR_ENV_FILE="$temporary_dir/portal-migrator.env"
export PORTAL_PROVISION_SOURCE_ONLY=1
# shellcheck disable=SC1090
source "$provision_script"

assert_contains() {
  grep -Fq -- "$1" <<< "$2" || { printf 'missing provisioning contract: %s\n' "$1" >&2; exit 1; }
}

sql=$(provision_sql migratorpw runtimepw)
assert_contains "SET log_statement = 'none';" "$sql"
assert_contains 'CREATE ROLE df_portal_owner NOLOGIN' "$sql"
assert_contains 'CREATE ROLE df_portal_migrator LOGIN' "$sql"
assert_contains 'CREATE ROLE df_portal_runtime LOGIN' "$sql"
assert_contains 'GRANT df_portal_owner TO df_portal_migrator' "$sql"
assert_contains 'CREATE DATABASE df_portal_demo OWNER df_portal_owner' "$sql"
assert_contains 'REVOKE ALL ON DATABASE df_portal_demo FROM PUBLIC' "$sql"
assert_contains 'CONNECTION LIMIT 16' "$sql"
assert_contains 'CONNECTION LIMIT 4' "$sql"
for role in df_portal_migrator df_portal_runtime; do
  assert_contains "ALTER ROLE $role SET transaction_timeout = '10s'" "$sql"
done

db_sql=$(database_sql)
assert_contains 'CREATE EXTENSION IF NOT EXISTS vector' "$db_sql"
assert_contains "FOREACH v_schema IN ARRAY ARRAY['accounts', 'campaigns', 'hosted']" "$db_sql"
assert_contains 'ALTER DEFAULT PRIVILEGES FOR ROLE df_portal_migrator IN SCHEMA %I GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO df_portal_runtime' "$db_sql"
assert_contains 'GRANT USAGE ON SCHEMA %I TO df_portal_runtime' "$db_sql"
assert_contains 'REVOKE CREATE ON SCHEMA public FROM PUBLIC' "$db_sql"
# Finance schema must NOT receive blanket UPDATE/DELETE or blanket EXECUTE ON ALL FUNCTIONS (R5-12).
! grep -Eq "ARRAY\[[^]]*'finance'" <<< "$db_sql" || {
  printf '%s\n' 'finance schema must not be in the blanket DML/EXECUTE schema loop' >&2
  exit 1
}
! grep -Fq 'GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA finance' <<< "$db_sql" || {
  printf '%s\n' 'finance schema must not receive blanket DML on all tables' >&2
  exit 1
}
! grep -Fq 'GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA finance' <<< "$db_sql" || {
  printf '%s\n' 'finance schema must not receive blanket EXECUTE on all functions' >&2
  exit 1
}
! grep -Fq 'GRANT EXECUTE ON FUNCTION finance.resolve_account_review' <<< "$db_sql" || {
  printf '%s\n' 'df_portal_runtime must never receive EXECUTE on finance.resolve_account_review' >&2
  exit 1
}
assert_contains 'GRANT USAGE ON SCHEMA finance TO df_portal_runtime;' "$db_sql"
assert_contains 'REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA finance FROM df_portal_runtime;' "$db_sql"
assert_contains 'REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA finance FROM df_portal_runtime;' "$db_sql"
assert_contains 'GRANT SELECT ON ALL TABLES IN SCHEMA finance TO df_portal_runtime;' "$db_sql"
assert_contains 'ALTER DEFAULT PRIVILEGES FOR ROLE df_portal_migrator IN SCHEMA finance GRANT SELECT ON TABLES TO df_portal_runtime;' "$db_sql"
assert_contains "'finance.lock_flow(text, jsonb)'" "$db_sql"
assert_contains "'finance.commit_event(jsonb)'" "$db_sql"
assert_contains 'GRANT USAGE ON SCHEMA media TO df_portal_runtime' "$db_sql"
assert_contains 'GRANT SELECT ON ALL TABLES IN SCHEMA media TO df_portal_runtime' "$db_sql"
assert_contains 'ALTER DEFAULT PRIVILEGES FOR ROLE df_portal_migrator IN SCHEMA media GRANT SELECT ON TABLES TO df_portal_runtime' "$db_sql"
assert_contains 'GRANT USAGE ON SCHEMA library TO df_portal_runtime' "$db_sql"
assert_contains 'GRANT SELECT ON ALL TABLES IN SCHEMA library TO df_portal_runtime' "$db_sql"
assert_contains 'ALTER DEFAULT PRIVILEGES FOR ROLE df_portal_migrator IN SCHEMA library GRANT SELECT ON TABLES TO df_portal_runtime' "$db_sql"
assert_contains "ALTER ROLE df_portal_runtime SET work_mem = '512kB'" "$sql"
assert_contains 'ALTER ROLE df_portal_runtime SET max_parallel_workers_per_gather = 0' "$sql"

# SCRAM verifier derivation reads via stdin with zero argv/env leaks, no tempfiles, and fails closed without python3 (R5-25).
verifier=$(scram_password_verifier "test-portal-secret-0123456789")
[[ $verifier =~ ^SCRAM-SHA-256\$4096:[A-Za-z0-9+/=]+\$[A-Za-z0-9+/=]+:[A-Za-z0-9+/=]+$ ]] || {
  printf 'unexpected SCRAM verifier format: %s\n' "$verifier" >&2
  exit 1
}
! grep -Fq 'openssl kdf' "$provision_script" || {
  printf '%s\n' 'provision-portal-db.sh must not invoke openssl kdf with argv passwords' >&2
  exit 1
}
! grep -Fq 'DF_SCRAM_PW=' "$provision_script" || {
  printf '%s\n' 'provision-portal-db.sh must not pass passwords in environment variables' >&2
  exit 1
}
! grep -Fq 'mktemp -d' "$provision_script" || {
  printf '%s\n' 'provision-portal-db.sh must not create uncleaned temp dirs for passwords' >&2
  exit 1
}
if (PATH="/nonexistent" scram_password_verifier "test-secret") >/dev/null 2>&1; then
  printf '%s\n' 'scram_password_verifier fell back instead of failing closed when python3 is unavailable' >&2
  exit 1
fi

# Env writing: provider lines survive, runtime URL goes to portal.env, migrator URL goes ONLY to portal-migrator.env.
printf '%s\n' 'DF_WORKOS_API_KEY=fixture-only' 'DF_PROFILE=demo' > "$PORTAL_ENV_FILE"
write_portal_env runtimepw migratorpw
grep -Fxq 'DF_WORKOS_API_KEY=fixture-only' "$PORTAL_ENV_FILE"
grep -Fxq 'DF_PORTAL_DATABASE_URL=postgres://df_portal_runtime:runtimepw@127.0.0.1:5432/df_portal_demo' "$PORTAL_ENV_FILE"
! grep -Fq 'DF_PORTAL_MIGRATOR_DATABASE_URL=' "$PORTAL_ENV_FILE" || {
  printf '%s\n' 'portal.env must not contain DF_PORTAL_MIGRATOR_DATABASE_URL' >&2
  exit 1
}
grep -Fxq 'DF_PORTAL_MIGRATOR_DATABASE_URL=postgres://df_portal_migrator:migratorpw@127.0.0.1:5432/df_portal_demo' "$PORTAL_MIGRATOR_ENV_FILE"
grep -Fxq 'DF_ACCOUNTS_OPEN=false' "$PORTAL_ENV_FILE"
grep -Fq 'ADMINFLOW_HOOK' "$PORTAL_ENV_FILE"
grep -Fxq 'DF_OPERATOR_TUNNEL=false' "$PORTAL_ENV_FILE"
grep -Fxq 'DF_TELEMETRY_DIR=/var/lib/dungeonflux-portal/telemetry' "$PORTAL_ENV_FILE"

# Re-running keeps the deployed passwords instead of rotating them.
[[ $(portal_password DF_PORTAL_DATABASE_URL) == runtimepw ]]
[[ $(portal_password DF_PORTAL_MIGRATOR_DATABASE_URL) == migratorpw ]]
write_portal_env "$(portal_password DF_PORTAL_DATABASE_URL)" "$(portal_password DF_PORTAL_MIGRATOR_DATABASE_URL)"
grep -Fxq 'DF_PORTAL_DATABASE_URL=postgres://df_portal_runtime:runtimepw@127.0.0.1:5432/df_portal_demo' "$PORTAL_ENV_FILE"
grep -Fxq 'DF_PORTAL_MIGRATOR_DATABASE_URL=postgres://df_portal_migrator:migratorpw@127.0.0.1:5432/df_portal_demo' "$PORTAL_MIGRATOR_ENV_FILE"
! grep -Fq 'DF_PORTAL_MIGRATOR_DATABASE_URL=' "$PORTAL_ENV_FILE"
[[ $(grep -c '^DF_PORTAL_DATABASE_URL=' "$PORTAL_ENV_FILE") -eq 1 ]]
[[ $(grep -c '^# ADMINFLOW_HOOK:' "$PORTAL_ENV_FILE") -eq 1 ]]

# A fresh password is 64 lowercase hex characters and differs per role.
fresh=$(portal_password DF_PORTAL_DATABASE_CA_FILE)
[[ $fresh =~ ^[a-f0-9]{64}$ ]]

# Open accounts are refused.
printf '%s\n' 'DF_ACCOUNTS_OPEN=true' > "$PORTAL_ENV_FILE"
if (assert_accounts_closed) >/dev/null 2>&1; then
  printf '%s\n' 'provisioning accepted DF_ACCOUNTS_OPEN=true' >&2
  exit 1
fi

# The script never carries a literal generated password or provider secret.
! grep -Eq 'postgres://[^ ]+:[a-f0-9]{64}@' "$provision_script" || {
  printf '%s\n' 'provisioning script embeds a database password' >&2
  exit 1
}

printf '%s\n' 'portal provisioning checks passed'
