#!/bin/sh
# Moves the account preview's scripted tables (`DF_PREVIEW_PLACEMENT=1` must be set when the
# preview starts). The preview listens on the loopback; DF_PREVIEW_PORT names its port (8800).
#
#   preview-placement.sh list                      what every table is doing (GET)
#   preview-placement.sh set <scenario> [session]  put a table at step zero of a scenario
#   preview-placement.sh advance [session]         move a table one step along its phase (waits
#                                                  for the cohort; `advance-now` does not)
#   preview-placement.sh restore-funding [session] give back the credit a scripted failure took
#   preview-placement.sh change <true|false> [session]  say another change is in progress
#   preview-placement.sh cohort <label>[,<label>]  the people the auto advance waits for (at most 8)
#   preview-placement.sh auto <ms>                 advance by itself after <ms> (0 off, else 500-60000)
#   preview-placement.sh hold <ms>                 longest to wait for an observer (1000-120000)
#   preview-placement.sh fail-reads <n> [session]  the next n reads of a table fail (at most 20)
#
# `advance` waits for the cohort to have **acknowledged** the step: a page tells the server it drew
# a step (POST sessions/:id/seen, after its patch took it), a read alone counts nobody.
# A scenario name comes from `list`. `session` is the 32-hex id; left out, it is the table read last.
set -eu

URL="http://127.0.0.1:${DF_PREVIEW_PORT:-8800}/preview/placement"

# JSON is built by a tool, never by pasting arguments into text, so a quote or a backslash in a
# label cannot break or change the command.
PY=""
for candidate in "python3" "python" "py -3"; do
  if $candidate -c "" >/dev/null 2>&1; then PY=$candidate; break; fi
done
test -n "$PY" || { echo "python is needed to build the command" >&2; exit 2; }

# json_body <key> <kind> <value> [session]: kind is str, int, bool, list (a comma-separated value).
json_body() {
  $PY -c '
import json, sys
key, kind, value = sys.argv[1:4]
session = sys.argv[4] if len(sys.argv) > 4 else ""
extra = sys.argv[5:]
if kind == "str":
    body = {key: value}
elif kind == "int":
    if not value.isdigit():
        sys.exit("expected a whole number, got: " + value)
    body = {key: int(value)}
elif kind == "bool":
    if value not in ("true", "false"):
        sys.exit("expected true or false, got: " + value)
    body = {key: value == "true"}
else:
    body = {key: [item for item in value.split(",") if item]}
if session:
    body["session"] = session
for pair in extra:
    name, _, flag = pair.partition("=")
    if flag not in ("true", "false"):
        sys.exit("expected true or false, got: " + flag)
    body[name] = flag == "true"
print(json.dumps(body))
' "$@"
}

send() {
  # An argument the checks refused leaves nothing to send: stop, never send something else.
  test -n "$1" || { echo "nothing sent" >&2; exit 2; }
  curl --silent --show-error --fail-with-body --max-time 10 \
    --header 'Content-Type: application/json' --data "$1" "$URL"
  echo
}

verb=${1:-list}
case "$verb" in
  list) curl --silent --show-error --fail-with-body --max-time 10 "$URL"; echo ;;
  set) send "$(json_body set str "${2:?scenario}" "${3:-}")" ;;
  advance) send "$(json_body advance bool true "${2:-}")" ;;
  advance-now) send "$(json_body advance bool true "${2:-}" force=true)" ;;
  restore-funding) send "$(json_body restore_funding bool true "${2:-}")" ;;
  change) send "$(json_body change_in_progress bool "${2:?true or false}" "${3:-}")" ;;
  cohort) send "$(json_body cohort list "${2:?labels}")" ;;
  auto) send "$(json_body auto_ms int "${2:?milliseconds}")" ;;
  hold) send "$(json_body hold_max_ms int "${2:?milliseconds}")" ;;
  fail-reads) send "$(json_body fail_reads int "${2:?count}" "${3:-}")" ;;
  *) echo "unknown verb: $verb" >&2; exit 2 ;;
esac
