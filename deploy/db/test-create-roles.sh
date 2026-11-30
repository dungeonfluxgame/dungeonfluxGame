#!/usr/bin/env bash
# Check deploy/db/create-roles.sh offline: every finance role a migration creates when absent
# (crates/df-persistence/migrations, `CREATE ROLE df_finance...`) is created by the generated SQL, so
# df_migrator (NOCREATEROLE) never reaches a CREATE ROLE it may not run; the NOLOGIN roles get no
# password; df_finance_service and df_finance_operator are members of df_finance; df_migrator is a
# member of df_finance_definer (the migrations give their definer functions to it). Needs openssl 3.
# No network, no database: like create-roles.sh itself, the SQL is not run against PostgreSQL here.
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

for role in $(grep -ho 'CREATE ROLE df_finance[a-z_]*' "$root"/crates/df-persistence/migrations/*.sql \
              | awk '{print $3}' | sort -u); do
  check "$role is created before any migration needs it" "CREATE ROLE $role "
done
for role in df_finance_definer df_finance_service df_finance_replay df_finance_operator; do
  check "$role has no login" "CREATE ROLE $role NOLOGIN "
  if printf '%s\n' "$sql" | grep -q "ALTER ROLE $role PASSWORD"; then
    echo "FAIL $role must not get a password"; failures=$((failures + 1))
  fi
done
check "df_finance_service and df_finance_operator act as df_finance" \
  'GRANT df_finance TO df_finance_service, df_finance_operator;'
check "df_migrator may give functions to df_finance_definer" 'GRANT df_finance_definer TO df_migrator;'
[ "$failures" -eq 0 ] || exit 1
echo "create-roles ok"
