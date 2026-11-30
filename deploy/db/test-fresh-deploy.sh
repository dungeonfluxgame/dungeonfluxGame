#!/usr/bin/env bash
# A fresh production-shaped deployment on a throwaway PostgreSQL cluster: initdb, the administrator's
# role bootstrap (deploy/db/create-roles.sh, run as the cluster's superuser), then every hosted
# migration as df_migrator (NOSUPERUSER, NOCREATEROLE) through the hosted migrator
# (`df-hosted` test `database::deploy_tests`). The cluster is this script's own: its data directory
# is under WORK, it listens on 127.0.0.1:PORT only, and it is stopped on exit.
#
# usage: bash deploy/db/test-fresh-deploy.sh WORK [PORT]
#   PG_BIN names the directory of initdb, pg_ctl and psql (PostgreSQL 17 or later) when they are not
#   on PATH. Run from the repository root (the migrator reads content/customer-prices.json).
#   pgvector is optional here: when the server lacks it, the bootstrap's one CREATE EXTENSION line is
#   left out and the run says so (the hosted migration list does not use it).
set -euo pipefail

work=${1:?usage: bash deploy/db/test-fresh-deploy.sh WORK [PORT]}
port=${2:-55974}
bin=${PG_BIN:+$PG_BIN/}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
[ ! -e "$work/data" ] || { echo "refusing to reuse $work/data" >&2; exit 2; }
mkdir -p "$work/passwords"

"${bin}initdb" -D "$work/data" -U postgres -A trust -E UTF8 --locale=C > "$work/initdb.log" 2>&1
"${bin}pg_ctl" -D "$work/data" -o "-p $port -c listen_addresses=127.0.0.1" -l "$work/postgres.log" -w start \
  > "$work/pg_ctl.log" 2>&1
trap '"${bin}pg_ctl" -D "$work/data" -m fast -w stop > "$work/pg_ctl-stop.log" 2>&1 || true' EXIT
psql_admin() { "${bin}psql" -X -q -h 127.0.0.1 -p "$port" -U postgres -v ON_ERROR_STOP=1 "$@"; }

for r in migrator control runner campaign_runtime egress accounts campaigns finance support; do
  printf '%s' "fresh-deploy-${r}-$(date +%s%N)" > "$work/passwords/db_${r}_password"
done
psql_admin -d postgres -c 'CREATE DATABASE dungeonflux'
"$here/create-roles.sh" --password-dir "$work/passwords" --database dungeonflux > "$work/roles.sql"
if [ -z "$(psql_admin -d dungeonflux -Atc "SELECT 1 FROM pg_available_extensions WHERE name = 'vector'")" ]; then
  echo "NOTE pgvector is not installed on this server: the bootstrap runs without its CREATE EXTENSION line"
  grep -v 'CREATE EXTENSION IF NOT EXISTS vector' "$work/roles.sql" > "$work/roles-run.sql"
else
  cp "$work/roles.sql" "$work/roles-run.sql"
fi
psql_admin -d dungeonflux -f "$work/roles-run.sql" > "$work/bootstrap.log" 2>&1
echo "PASS the administrator's bootstrap applied"

password=$(cat "$work/passwords/db_migrator_password")
DUNGEONFLUX_FRESH_DEPLOY_DSN="host=127.0.0.1 port=$port dbname=dungeonflux user=df_migrator password=$password" \
  cargo test -p df-hosted --lib -- database::deploy_tests --nocapture > "$work/migrate.log" 2>&1 \
  || { tail -40 "$work/migrate.log"; echo "FAIL the migrations as df_migrator"; exit 1; }
grep -q '1 passed' "$work/migrate.log" || { tail -20 "$work/migrate.log"; echo "FAIL the deploy test did not run"; exit 1; }
echo "PASS every hosted migration applied as df_migrator"
