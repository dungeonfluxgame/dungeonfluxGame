#!/usr/bin/env bash
# Regression tests for check-version-compatibility.sh: builds throwaway git repositories under
# a unique artifacts/tmp/ directory per run (removed on exit), runs the gate against them and asserts its exit codes.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
gate_source="$repo_root/development/scripts/check-version-compatibility.sh"
scratch_root="$repo_root/artifacts/tmp"
real_git="$(command -v git)"
failures=0

mkdir -p "$scratch_root"
work="$(mktemp -d "$scratch_root/test-check-version-compatibility.XXXXXX")"
trap 'rm -rf "$work"' EXIT

# The 0052 blobs recorded in the gate's allow-list, read from this repository.
allowed_path="crates/df-persistence/migrations/0052_imagery_authority_evidence.sql"
allowed_base_blob="907d25e93425bdd77a91dc0852e1b0afb357f040"
allowed_destination_blob="77aa8f9b57a6e14175aedcc9ddd25a737c90a9f9"

new_repo() { # name -> prints the repository path; one published commit, tagged "base"
    local dir="$work/$1"
    mkdir -p "$dir/development/scripts" "$dir/one/migrations" "$dir/crates/df-hosted/migrations" \
        "$dir/one/notmigrations" "$(dirname "$dir/$allowed_path")"
    cp "$gate_source" "$dir/development/scripts/check-version-compatibility.sh"
    git -C "$dir" init -q
    git -C "$dir" config core.autocrlf false
    git -C "$dir" config user.email test@example.test
    git -C "$dir" config user.name test
    printf 'a\n' >"$dir/one/migrations/0001_cafe.sql"
    printf 'b\n' >"$dir/crates/df-hosted/migrations/0100_x.sql"
    printf 'c\n' >"$dir/one/notmigrations/x.sql"
    git -C "$repo_root" cat-file -p "$allowed_base_blob" >"$dir/$allowed_path"
    git -C "$dir" add -A
    git -C "$dir" commit -q -m base
    git -C "$dir" tag base
    printf '%s' "$dir"
}
commit_all() { git -C "$1" add -A && git -C "$1" commit -q -m change; }
gate() { # repo [extra PATH prefix] [locale] -> runs the gate base..HEAD, prints exit code
    local dir="$1" status=0
    PATH="${2:+$2:}$PATH" LC_ALL="${3:-}" bash "$dir/development/scripts/check-version-compatibility.sh" base HEAD \
        >"$work/last.log" 2>&1 || status=$?
    printf '%s' "$status"
}
shim() { # name condition -> directory holding a git shim that, when the condition holds, runs
    # the real git (so a matching row is printed first) and then exits 128. The condition is
    # written over $sub (the git subcommand, found after the -C and option arguments, matched
    # exactly) and $recursive (yes when an argument is exactly -r).
    local dir="$work/shim-$1"
    mkdir -p "$dir"
    {
        echo '#!/usr/bin/env bash'
        echo 'sub=; recursive=no; skip=0'
        echo 'for argument in "$@"; do'
        echo '    [[ "$argument" == -r ]] && recursive=yes'
        echo '    if ((skip)); then skip=0; continue; fi'
        echo '    case "$argument" in -C) skip=1 ;; -*) ;; *) [[ -n "$sub" ]] || sub="$argument" ;; esac'
        echo 'done'
        echo "if $2; then"
        echo "    \"$real_git\" \"\$@\""
        echo '    exit 128'
        echo 'fi'
        echo "exec \"$real_git\" \"\$@\""
    } >"$dir/git"
    chmod +x "$dir/git"
    printf '%s' "$dir"
}
expect() { # description expected actual
    if [[ "$2" == "$3" ]]; then
        echo "PASS $1 (exit $3)"
    else
        echo "FAIL $1: expected exit $2, got $3"
        sed 's/^/    /' "$work/last.log"
        failures=$((failures + 1))
    fi
}
expect_nonzero() {
    if [[ "$2" != 0 ]] && grep -q "git .* failed" "$work/last.log"; then
        echo "PASS $1 (exit $2)"
    else
        echo "FAIL $1: expected a non-zero exit with a git-failure message"
        failures=$((failures + 1))
    fi
}

repo="$(new_repo unchanged)"
expect "unchanged published migrations" 0 "$(gate "$repo")"

repo="$(new_repo edited)"
printf 'a2\n' >>"$repo/one/migrations/0001_cafe.sql"
commit_all "$repo"
expect "edited published migration" 1 "$(gate "$repo")"

repo="$(new_repo deleted-hosted)"
git -C "$repo" rm -q crates/df-hosted/migrations/0100_x.sql
commit_all "$repo"
expect "deleted hosted migration" 1 "$(gate "$repo")"

repo="$(new_repo notmigrations)"
printf 'c2\n' >>"$repo/one/notmigrations/x.sql"
commit_all "$repo"
expect "edit under notmigrations is ignored" 0 "$(gate "$repo")"

repo="$(new_repo new-numbered)"
printf 'd\n' >"$repo/crates/df-hosted/migrations/0101_y.sql"
commit_all "$repo"
expect "new numbered migration allowed" 0 "$(gate "$repo")"

repo="$(new_repo allowed-edit)"
git -C "$repo_root" cat-file -p "$allowed_destination_blob" >"$repo/$allowed_path"
commit_all "$repo"
expect "exact allow-listed 0052 edit" 0 "$(gate "$repo")"

repo="$(new_repo allowed-reverse)"
git -C "$repo_root" cat-file -p "$allowed_destination_blob" >"$repo/$allowed_path"
commit_all "$repo"
git -C "$repo" tag -f base HEAD >/dev/null
git -C "$repo_root" cat-file -p "$allowed_base_blob" >"$repo/$allowed_path"
commit_all "$repo"
expect "reverse direction of the 0052 edit" 1 "$(gate "$repo")"

repo="$(new_repo allowed-wrong-destination)"
printf 'not the recorded destination
' >>"$repo/$allowed_path"
commit_all "$repo"
expect "allow-listed base blob with a wrong destination" 1 "$(gate "$repo")"

repo="$(new_repo bad-ref)"
status=0
bash "$repo/development/scripts/check-version-compatibility.sh" no-such-ref HEAD \
    >"$work/last.log" 2>&1 || status=$?
if [[ "$status" == 1 ]] && grep -q "unknown base commit no-such-ref" "$work/last.log"; then
    echo "PASS unknown base ref is named as given (exit 1)"
else
    echo "FAIL unknown base ref: exit $status"
    sed 's/^/    /' "$work/last.log"
    failures=$((failures + 1))
fi

repo="$(new_repo git-failures)"
printf 'a2\n' >>"$repo/one/migrations/0001_cafe.sql"
commit_all "$repo"
expect_nonzero "inventory git failure" \
    "$(gate "$repo" "$(shim inventory '[[ "$sub" == ls-tree && "$recursive" == yes ]]')")"
expect_nonzero "diff git failure" \
    "$(gate "$repo" "$(shim diff '[[ "$sub" == diff ]]')")"
repo="$(new_repo lookup-failure)"
git -C "$repo_root" cat-file -p "$allowed_destination_blob" >"$repo/$allowed_path"
commit_all "$repo"
expect_nonzero "exception lookup git failure" \
    "$(gate "$repo" "$(shim lookup '[[ "$sub" == ls-tree && "$recursive" == no ]]')")"

# Naming and mode rules: the whole path of every entry under a migrations/ directory must match
# ([a-z0-9_.-]+/)*migrations/[0-9]{4}_[a-z0-9_]+.sql and be a regular file (100644), in the base and
# the head tree. Entries are put in the index through --index-info on stdin (real bytes from printf)
# because neither every filesystem nor a Windows command line can carry them. Each case changes exactly one entry and the gate must exit 1 with the
# refusal message.
check_committed_byte() { # repo octal-od-name: the committed tree really holds the byte
    local dump
    dump="$(git -C "$1" ls-tree -r -z HEAD | od -c)"
    [[ "$dump" == *" $2 "* ]]
}
add_entry() { # repo mode name [content]
    local blob
    blob="$(printf '%s\n' "${4-v1}" | git -C "$1" hash-object -w --stdin)"
    printf '%s %s\t%s\0' "$2" "$blob" "$3" | git -C "$1" update-index --add -z --index-info
}
remove_entry() { # repo name
    printf '0 0000000000000000000000000000000000000000\t%s\0' "$2" \
        | git -C "$1" update-index -z --index-info
}
expect_refusal() { # description repo
    local status
    status="$(gate "$2")"
    if [[ "$status" == 1 ]] && grep -q "not allowed in\|not a regular file in" "$work/last.log"; then
        echo "PASS $1 (exit 1, refusal message)"
    else
        echo "FAIL $1: expected exit 1 with the refusal message, got exit $status"
        sed 's/^/    /' "$work/last.log"
        failures=$((failures + 1))
    fi
}
refusal_case() { # description where(base|head) mode name byte-to-verify (octal as od prints it)
    local dir
    refusal_cases=$((refusal_cases + 1))
    dir="$(new_repo "refusal-$refusal_cases")"
    if [[ "$2" == base ]]; then
        add_entry "$dir" "$3" "$4"
        git -C "$dir" commit -q -m bad-base
        [[ -z "${5-}" ]] || check_committed_byte "$dir" "$5" || { echo "FAIL $1: byte $5 not committed"; failures=$((failures + 1)); return; }
        git -C "$dir" tag -f base HEAD >/dev/null
        remove_entry "$dir" "$4"
    else
        add_entry "$dir" "$3" "$4"
    fi
    git -C "$dir" commit -q -m "bad-$2"
    if [[ "$2" == head && -n "${5-}" ]] && ! check_committed_byte "$dir" "$5"; then
        echo "FAIL $1: byte $5 not committed"
        failures=$((failures + 1))
        return
    fi
    expect_refusal "$1" "$dir"
}
refusal_cases=0
refusal_case "non-UTF-8 byte (printf \xe9) in the base tree only" base 100644 \
    "$(printf 'one/migrations/0002_\xe9.sql')" 351
refusal_case "non-UTF-8 byte (printf \xe9) in the head tree only" head 100644 \
    "$(printf 'one/migrations/0002_\xe9.sql')" 351
refusal_case "UTF-8 byte in the head tree only" head 100644 \
    "$(printf 'one/migrations/0002_caf\xc3\xa9.sql')" 303
refusal_case "uppercase in a migration name" head 100644 one/migrations/0002_Name.sql
refusal_case "space in a migration name" head 100644 "one/migrations/0002_a name.sql"
refusal_case "invalid parent directory with a valid basename" head 100644 One/migrations/0002_a.sql
refusal_case "non-ASCII parent directory with a valid basename" head 100644 \
    "$(printf 'on\xe9/migrations/0002_a.sql')" 351
refusal_case "symlink named like a migration" head 120000 one/migrations/0002_link.sql
refusal_case "symlink named migrations" head 120000 two/migrations
refusal_case "symlink below a migrations directory" head 120000 two/migrations/sub
refusal_case "gitlink named migrations" head 160000 three/migrations
refusal_case "gitlink named like a migration" head 160000 three/migrations/0001_a.sql

if ((failures > 0)); then
    echo "$failures check(s) failed" >&2
    exit 1
fi
echo "all gate checks passed"
