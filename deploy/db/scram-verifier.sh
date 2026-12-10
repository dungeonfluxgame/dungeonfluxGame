#!/usr/bin/env bash
# Compute a PostgreSQL SCRAM-SHA-256 password verifier ON THE CLIENT, so the plaintext password is never sent
# to the server (critic round 1c, item 6). On managed PostgreSQL the text of an ALTER ROLE ... PASSWORD
# statement can land in pg_stat_activity, pg_stat_statements and error logs, and the administrator cannot
# switch statement logging off. A verifier is not a plaintext password: it cannot be used to log in as the
# role, only to check one (and, with a high-entropy generated password, it is not practically guessable).
#
#   deploy/db/scram-verifier.sh PASSWORD_FILE|- [ITERATIONS]   prints  SCRAM-SHA-256$4096:<salt>$<StoredKey>:<ServerKey>
#   source it and call scram_verifier PASSWORD_FILE|- [ITERATIONS] [SALT_BASE64]   (salt only for tests)
# Needs python3 (standard library: hashlib, hmac, base64, os). Passwords are read strictly from stdin or
# PASSWORD_FILE so no plaintext password ever appears in process argv (/proc/<pid>/cmdline) or environment.
# Passwords are ASCII (SASLprep is the identity on them; deploy/scripts/gen-secret.sh produces only [A-Za-z0-9]).
# The derivation follows RFC 5802/7677 and PostgreSQL's scram-common.c:
#   SaltedPassword = PBKDF2-HMAC-SHA-256(password, salt, iterations, 32)
#   StoredKey = SHA-256(HMAC(SaltedPassword, "Client Key")),  ServerKey = HMAC(SaltedPassword, "Server Key")
# deploy/db/test-scram-verifier.sh checks it against the RFC 7677 example exchange.
set -euo pipefail

_scram_require_python3() {
  command -v python3 >/dev/null 2>&1 || {
    echo "missing tool: python3 (required to derive SCRAM-SHA-256 verifier without exposing password in argv)" >&2
    return 1
  }
}

scram_salted_hex() { # scram_salted_hex PASSWORD SALT_BASE64 ITERATIONS -> hex of SaltedPassword
  local pw=$1 salt_b64=$2 iterations=$3
  _scram_require_python3 || return 1
  printf '%s' "$pw" | python3 -c '
import base64, hashlib, sys
pw = sys.stdin.buffer.read().rstrip(b"\r\n")
salt = base64.b64decode(sys.argv[1], validate=True)
iterations = int(sys.argv[2])
if iterations < 1:
    sys.stderr.write(f"invalid iterations: {iterations}\n")
    sys.exit(1)
print(hashlib.pbkdf2_hmac("sha256", pw, salt, iterations, dklen=32).hex(), end="")
' "$salt_b64" "$iterations"
}

scram_hmac_bin() { # scram_hmac_bin HEXKEY MESSAGE -> raw HMAC-SHA-256 on stdout
  local hexkey=$1 message=$2
  _scram_require_python3 || return 1
  printf '%s' "$hexkey" | python3 -c '
import hashlib, hmac, sys
key = bytes.fromhex(sys.stdin.read().strip())
msg = sys.argv[1].encode("utf-8")
sys.stdout.buffer.write(hmac.new(key, msg, hashlib.sha256).digest())
' "$message"
}

scram_verifier() { # scram_verifier PASSWORD_FILE|- [ITERATIONS] [SALT_BASE64]
  local file=$1 iterations=${2:-4096} salt_b64=${3:-}
  _scram_require_python3 || return 1
  if [ "$file" != "-" ]; then
    [ -s "$file" ] || { echo "empty or missing password file: $file" >&2; return 1; }
  fi
  local py='
import base64, hashlib, hmac, os, sys
pw = sys.stdin.buffer.read().rstrip(b"\r\n")
if not pw:
    sys.stderr.write("empty password\n")
    sys.exit(1)
iterations = int(sys.argv[1])
if iterations < 4096:
    sys.stderr.write(f"iterations too low: {iterations}\n")
    sys.exit(1)
salt = base64.b64decode(sys.argv[2], validate=True) if len(sys.argv) > 2 and sys.argv[2] else os.urandom(16)
salted = hashlib.pbkdf2_hmac("sha256", pw, salt, iterations, dklen=32)
client_key = hmac.new(salted, b"Client Key", hashlib.sha256).digest()
stored_key = hashlib.sha256(client_key).digest()
server_key = hmac.new(salted, b"Server Key", hashlib.sha256).digest()
s_b64 = base64.b64encode(salt).decode("ascii")
k_b64 = base64.b64encode(stored_key).decode("ascii")
v_b64 = base64.b64encode(server_key).decode("ascii")
print(f"SCRAM-SHA-256${iterations}:{s_b64}${k_b64}:{v_b64}")
'
  if [ "$file" = "-" ]; then
    python3 -c "$py" "$iterations" "$salt_b64"
  else
    python3 -c "$py" "$iterations" "$salt_b64" < "$file"
  fi
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  _scram_require_python3 || exit 1
  scram_verifier "${1:?usage: scram-verifier.sh PASSWORD_FILE|- [ITERATIONS]}" "${2:-4096}"
fi
