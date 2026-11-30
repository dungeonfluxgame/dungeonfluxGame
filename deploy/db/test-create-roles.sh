#!/usr/bin/env bash
# Check deploy/db/create-roles.sh offline: every role a migration creates when absent
# (crates/df-persistence/migrations: `CREATE ROLE df_...`, and the role lists the migrations loop
# over) is created by the generated SQL, so df_migrator (NOCREATEROLE) never reaches a CREATE ROLE it
# may not run; the NOLOGIN roles get no password; the memberships and role defaults the migrations
# set only on a superuser's run are there. Needs openssl 3. No network, no database:
# deploy/db/test-fresh-deploy.sh runs the generated SQL and every migration as df_migrator on a
# throwaway PostgreSQL.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for r in migrator control runner campaign_runtime egress accounts campaigns finance support; do
  printf '%s' "test-password-for-${r}-0123456789" > "$tmp/db_${r}_password"
done
sql=$("$here/create-roles.sh" --password-dir "$tmp")

failures=0
check() {
  if printf '%s\n' "$sql" | grep -Fq -- "$2"; then
    echo "PASS $1"
  else
    echo "FAIL $1: missing $2"; failures=$((failures + 1))
  fi
}

migration_roles=$(grep -hoE "CREATE ROLE df_[a-z_]+|ARRAY\['df_[a-z_', ]+\]" \
                    "$root"/crates/df-persistence/migrations/*.sql | grep -oE "df_[a-z_]+" | sort -u \
                  | grep -vx 'df_portal_runtime')
# df_portal_runtime is the demo deployment's own login (deploy/demo/provision-portal-db.sh): the
# migrations grant it only when it exists and never create it.
for role in $migration_roles; do
  check "$role exists before any migration needs it" "CREATE ROLE $role "
done
for role in df_runtime_definer df_story_maintenance df_importer df_finance_definer df_finance_service \
            df_finance_replay df_finance_operator df_imagery_admission df_imagery_output \
            df_imagery_publication df_imagery_usage df_table_placer; do
  check "$role has no login" "CREATE ROLE $role NOLOGIN "
  if printf '%s\n' "$sql" | grep -q "ALTER ROLE $role PASSWORD"; then
    echo "FAIL $role must not get a password"; failures=$((failures + 1))
  fi
done
check "the finance members act as df_finance" \
  'GRANT df_finance TO df_finance_service, df_finance_operator, df_imagery_admission;'
check "the imagery output acts as publication" 'GRANT df_imagery_publication TO df_imagery_output;'
check "df_migrator may give objects to the definers" \
  'GRANT df_runtime_definer, df_finance_definer TO df_migrator;'
check "the runtime definer may signal backends" 'GRANT pg_signal_backend TO df_runtime_definer;'
check "df_finance_service carries its timeouts" "ALTER ROLE df_finance_service SET lock_timeout = '2s';"
check "df_finance_replay carries its timeouts" "ALTER ROLE df_finance_replay SET statement_timeout = '120s';"
check "df_runner carries 0018's statement timeout" "ALTER ROLE df_runner SET statement_timeout = '10s';"
check "the migrator may build temporary tables" 'GRANT TEMP ON DATABASE %I TO df_migrator'
[ "$failures" -eq 0 ] || exit 1
echo "create-roles ok"
