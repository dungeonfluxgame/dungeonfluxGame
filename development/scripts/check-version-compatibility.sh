#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
    echo "usage: check-version-compatibility.sh <base-commit> [<head-commit>]" >&2
    echo "  checks every *.sql under any migrations/ directory of the base commit (df-persistence, df-hosted, ...)" >&2
    echo "  every path under a migrations/ directory (base and head) must be ASCII, match" >&2
    echo "  ([a-z0-9_.-]+/)*migrations/[0-9]{4}_[a-z0-9_]+.sql and have mode 100644, else exit 1" >&2
    echo "  head-commit defaults to HEAD; pass the output of 'git stash create' to check an uncommitted change" >&2
    echo "  ('git stash create' leaves out untracked files: git add -N a new migration, or commit it, first)" >&2
    exit 2
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
base_commit="$1"
head_commit="${2-HEAD}"
if [[ -z "$base_commit" || -z "$head_commit" ]]; then
    echo "usage: check-version-compatibility.sh <base-commit> [<head-commit>]; an empty commit is not allowed" >&2
    exit 2
fi
fail() {
    echo "check-version-compatibility: $*" >&2
    exit 1
}

# Resolve both refs once; every later git call uses the commit ids.
base_ref="$base_commit"
head_ref="$head_commit"
base_commit="$(git -C "$repo_root" rev-parse --verify "$base_ref^{commit}")" \
    || fail "unknown base commit $base_ref"
head_commit="$(git -C "$repo_root" rev-parse --verify "$head_ref^{commit}")" \
    || fail "unknown head commit $head_ref"

# Every published migration: any file below a path component named exactly "migrations" in the base
# commit's tree (df-persistence, df-hosted and any later crate). The listing is `ls-tree -r -z`
# (NUL-separated, mode included) so no path is quoted. Every entry with a "migrations" component (the
# component itself, such as a symlink or submodule named migrations, or anything beneath it),
# in the base and the head tree, must have the whole path matching migration_path_pattern (ASCII,
# every component) and git mode 100644 (no symlink or submodule); anything else fails the gate,
# naming the path, before any path is given to another git command. A git failure fails the gate;
# only a base tree that really holds no migration skips it.
export LC_ALL=C
git_literal() { git -C "$repo_root" --literal-pathspecs "$@"; }
migration_path_pattern='^([a-z0-9_.-]+/)*migrations/[0-9]{4}_[a-z0-9_]+\.sql$'
mkdir -p "$repo_root/artifacts/tmp"
scratch="$(mktemp -d -p "$repo_root/artifacts/tmp" check-version-compatibility.XXXXXX)"
trap 'rm -rf "$scratch"' EXIT
published_migrations=()
scan_tree() { # commit -> fills $published_migrations from the commit's tree; fails on a bad entry
    local commit="$1" record mode path
    git_literal ls-tree -r -z "$commit" >"$scratch/listing" \
        || fail "cannot list the files of $commit (git ls-tree failed); the migration inventory is unknown"
    published_migrations=()
    while IFS= read -r -d '' record; do
        mode="${record%% *}"
        path="${record#*$'\t'}"
        [[ "$path" =~ (^|/)migrations(/|$) ]] || continue
        if ! [[ "$path" =~ $migration_path_pattern ]]; then
            fail "migration path not allowed in $commit: $(printf '%q' "$path")" \
                "(whole path must match [a-z0-9_.-]/ components and migrations/NNNN_name.sql, ASCII only)"
        fi
        if [[ "$mode" != 100644 ]]; then
            fail "migration entry not a regular file in $commit: $(printf '%q' "$path") has mode $mode"
        fi
        published_migrations+=("$path")
    done <"$scratch/listing"
}
scan_tree "$head_commit"
scan_tree "$base_commit"

if ((${#published_migrations[@]} == 0)); then
    echo "no migrations in base commit; migration immutability check skipped"
    exit 0
fi

# Recorded exceptions to immutability: "path base-blob destination-blob mode". Only that exact edit
# passes: the base commit must hold the base blob, HEAD the destination blob, both with the given
# mode. Anything else (another edit, a different base, a mode change) is checked as usual.
# Both the allow-list and the diff compare the base commit's tree directly with the head commit's tree.
# See planning/versioning-policy.md 5.4.
# 0052 (#1952): grants on df_local_demo made conditional; it could not complete on a fresh hosted database.
allowed_edits=(
    "crates/df-persistence/migrations/0052_imagery_authority_evidence.sql 907d25e93425bdd77a91dc0852e1b0afb357f040 77aa8f9b57a6e14175aedcc9ddd25a737c90a9f9 100644"
)
object_of() { # commit path -> sets object to "mode blob" (empty when absent); a git failure fails the gate
    local row
    if ! row="$(git_literal ls-tree "$1" -- "$2")"; then
        fail "cannot look up $2 in $1 (git ls-tree failed); the recorded-edit check is unknown"
    fi
    object="$(awk '{print $1 " " $3}' <<<"$row")"
}
checked_migrations=()
accepted_edits=0
for migration in "${published_migrations[@]}"; do
    for entry in "${allowed_edits[@]}"; do
        read -r path base_blob destination_blob mode <<<"$entry"
        [[ "$path" == "$migration" ]] || continue
        object_of "$base_commit" "$migration"
        [[ "$object" == "$mode $base_blob" ]] || continue
        object_of "$head_commit" "$migration"
        [[ "$object" == "$mode $destination_blob" ]] || continue
        echo "accepted recorded migration edit: $migration base=$base_blob destination=$destination_blob mode=$mode"
        accepted_edits=$((accepted_edits + 1))
        continue 2
    done
    checked_migrations+=("$migration")
done

if ((${#checked_migrations[@]} > 0)); then
    diff_status=0
    changed_migrations="$(git_literal diff --name-status "$base_commit" "$head_commit" \
        -- "${checked_migrations[@]}")" || diff_status=$?
    if ((diff_status != 0)); then
        fail "git diff of the published migrations failed (exit $diff_status); the result is unknown"
    fi
    if [[ -n "$changed_migrations" ]]; then
        echo "published migration changed or was removed; add a new numbered migration instead" >&2
        echo "$changed_migrations" >&2
        exit 1
    fi
fi

if ((accepted_edits > 0)); then
    echo "other published migrations are unchanged; $accepted_edits recorded edit(s) accepted above; new numbered migrations are allowed"
else
    echo "published migrations are unchanged; new numbered migrations are allowed"
fi
