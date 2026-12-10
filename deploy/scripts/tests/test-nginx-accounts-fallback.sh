#!/usr/bin/env bash
set -Eeuo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
config="$root/deploy/demo/nginx/dungeonflux.conf"
tls_script="$root/deploy/demo/enable-tls.sh"
# H6: /app/api/ must NOT intercept upstream errors or redirect API/webhook callers into @accounts_closed; /app/ still intercepts 502/503/504.
app_api=$(awk '/location \^~ \/app\/api\/ \{/,/^\s*\}/' "$config")
! grep -Fq 'proxy_intercept_errors' <<< "$app_api" || {
  printf '%s\n' '/app/api/ must not set proxy_intercept_errors' >&2; exit 1
}
! grep -Eq 'error_page|@accounts_closed' <<< "$app_api" || {
  printf '%s\n' '/app/api/ must not route errors into @accounts_closed' >&2; exit 1
}
app_html=$(awk '/location \^~ \/app\/ \{/,/^\s*\}/' "$config")
grep -Fq 'error_page 502 503 504 = @accounts_closed;' <<< "$app_html" || {
  printf '%s\n' '/app/ must intercept 502 503 504 into @accounts_closed' >&2; exit 1
}
[[ $(grep -Fc 'location @accounts_closed {' "$config") -eq 1 ]]
[[ $(grep -Fc 'location @accounts_closed_index {' "$config") -eq 1 ]]
[[ $(grep -Fc 'root /opt/dungeonflux/site;' "$config") -ge 3 ]]
accounts_closed=$(awk '/location @accounts_closed \{/,/^\s*\}/' "$config")
grep -Fq 'try_files $uri $uri/ $uri/index.html @accounts_closed_index;' <<< "$accounts_closed" || {
  printf '%s\n' '@accounts_closed must fall back to @accounts_closed_index' >&2; exit 1
}
! grep -Fq '/app/index.html' <<< "$accounts_closed" || {
  printf '%s\n' '@accounts_closed must not redirect internally to /app/index.html' >&2; exit 1
}
accounts_closed_index=$(awk '/location @accounts_closed_index \{/,/^\s*\}/' "$config")
grep -Fq 'root /opt/dungeonflux/site;' <<< "$accounts_closed_index" || {
  printf '%s\n' '@accounts_closed_index must set root /opt/dungeonflux/site;' >&2; exit 1
}
grep -Fq 'rewrite ^ /app/index.html break;' <<< "$accounts_closed_index" || {
  printf '%s\n' '@accounts_closed_index must use rewrite ^ /app/index.html break;' >&2; exit 1
}
grep -Fq 'return 301 https://dungeonflux.com$request_uri;' "$config"
! grep -Fq 'dungeonfluxdnd.com' "$config" || {
  printf '%s\n' 'legacy dungeonfluxdnd.com domain still present in dungeonflux.conf' >&2; exit 1
}
! grep -Fq 'dungeonfluxdnd.com' "$tls_script" || {
  printf '%s\n' 'legacy dungeonfluxdnd.com domain still present in enable-tls.sh' >&2; exit 1
}
! grep -Fq -- '--register-unsafely-without-email' "$tls_script" || {
  printf '%s\n' '--register-unsafely-without-email still present in enable-tls.sh' >&2; exit 1
}

# R2-20 & H6: @accounts_closed and @accounts_closed_index repeat all 4 security headers + HSTS; @session_waiting includes HSTS.
for header in \
  'add_header X-Content-Type-Options nosniff always;' \
  'add_header Referrer-Policy no-referrer always;' \
  'add_header Content-Security-Policy "' \
  'add_header X-Frame-Options DENY always;' \
  'include /etc/nginx/snippets/dungeonflux-hsts.conf;'; do
  grep -Fq "$header" <<< "$accounts_closed" || { printf 'missing in @accounts_closed: %s\n' "$header" >&2; exit 1; }
  grep -Fq "$header" <<< "$accounts_closed_index" || { printf 'missing in @accounts_closed_index: %s\n' "$header" >&2; exit 1; }
done
session_waiting=$(awk '/location @session_waiting \{/,/^\s*\}/' "$config")
grep -Fq 'include /etc/nginx/snippets/dungeonflux-hsts.conf;' <<< "$session_waiting" || {
  printf '%s\n' 'missing HSTS include in @session_waiting' >&2; exit 1
}

# R2-21: rate-limiting on proxied routes, /app/readyz blocked, full CSPs (no frame-ancestors-only or unsafe-inline script-src).
for pattern in \
  'zone=df_api:' \
  'zone=df_app:' \
  'zone=df_sessions:' \
  'zone=df_gameplay:' \
  'limit_req zone=df_app ' \
  'limit_req zone=df_sessions ' \
  'limit_req zone=df_gameplay ' \
  'location = /app/readyz {' \
  'location = /app/healthz {'; do
  grep -Fq "$pattern" "$config" || { printf 'missing rate-limit or probe guard: %s\n' "$pattern" >&2; exit 1; }
done
! grep -Fq 'Content-Security-Policy "frame-ancestors' "$config" || {
  printf '%s\n' 'frame-ancestors-only CSP still present in dungeonflux.conf' >&2; exit 1
}
! grep -Eq "script-src[^;]*'unsafe-inline'" "$config" || {
  printf '%s\n' 'unsafe-inline found in script-src in dungeonflux.conf' >&2; exit 1
}

# R2-30 & M14: HTTP and HTTPS default_server rejection blocks, pinned Host header, and tightened gameplay CSP.
grep -Fq 'listen 80 default_server;' "$config"
grep -Fq 'listen [::]:80 default_server;' "$config"
grep -Fq 'return 444;' "$config"
grep -Fq 'listen 443 ssl default_server;' "$config"
grep -Fq 'listen [::]:443 ssl default_server;' "$config"
grep -Fq 'ssl_reject_handshake on;' "$config"
grep -Fq 'ssl_reject_handshake on;' "$tls_script"
grep -Fq "connect-src 'self' wss://dungeonflux.com;" "$config"
! grep -Eq "connect-src[^;]*\bws:" "$config" || {
  printf '%s\n' 'insecure ws: still allowed in connect-src in dungeonflux.conf' >&2; exit 1
}
! grep -Eq "connect-src[^;]*\bwss:;" "$config" || {
  printf '%s\n' 'wildcard wss: still allowed in connect-src in dungeonflux.conf' >&2; exit 1
}
grep -Fq 'proxy_set_header Host $server_name;' "$config"
! grep -Fq 'proxy_set_header Host $host;' "$config" || {
  printf '%s\n' 'unpinned proxy_set_header Host $host still present in dungeonflux.conf' >&2; exit 1
}

# R4-33: every proxied location sets X-Real-IP and strips client-supplied Forwarded headers.
proxy_count=$(grep -Fc 'proxy_pass ' "$config")
x_real_ip_count=$(grep -Fc 'proxy_set_header X-Real-IP $remote_addr;' "$config")
forwarded_strip_count=$(grep -Fc 'proxy_set_header Forwarded "";' "$config")
[[ "$proxy_count" -ge 6 && "$x_real_ip_count" -eq "$proxy_count" && "$forwarded_strip_count" -eq "$proxy_count" ]] || {
  printf 'proxy header mismatch: proxy_pass=%s X-Real-IP=%s Forwarded=""=%s\n' \
    "$proxy_count" "$x_real_ip_count" "$forwarded_strip_count" >&2
  exit 1
}

printf '%s\n' 'nginx account fallback config test passed'
