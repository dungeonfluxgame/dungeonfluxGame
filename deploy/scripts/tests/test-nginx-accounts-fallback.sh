#!/usr/bin/env bash
set -Eeuo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
config="$root/deploy/demo/nginx/dungeonflux.conf"
tls_script="$root/deploy/demo/enable-tls.sh"
# L9: /app/api/ intercepts only 502/504 (preserving backend 503 for webhooks/API retries), while /app/ intercepts 502/503/504.
app_api=$(awk '/location \^~ \/app\/api\/ \{/,/^\s*\}/' "$config")
grep -Fq 'error_page 502 504 = @accounts_closed;' <<< "$app_api" || {
  printf '%s\n' '/app/api/ must intercept only 502 504 into @accounts_closed' >&2; exit 1
}
! grep -Eq 'error_page[^;]*\b503\b' <<< "$app_api" || {
  printf '%s\n' '/app/api/ must not intercept upstream 503 responses' >&2; exit 1
}
app_html=$(awk '/location \^~ \/app\/ \{/,/^\s*\}/' "$config")
grep -Fq 'error_page 502 503 504 = @accounts_closed;' <<< "$app_html" || {
  printf '%s\n' '/app/ must intercept 502 503 504 into @accounts_closed' >&2; exit 1
}
[[ $(grep -Fc 'location @accounts_closed {' "$config") -eq 1 ]]
[[ $(grep -Fc 'root /opt/dungeonflux/site;' "$config") -ge 2 ]]
[[ $(grep -Fc 'try_files $uri $uri/ $uri/index.html /app/index.html;' "$config") -eq 1 ]]
grep -Fq 'return 301 https://dungeonflux.com$request_uri;' "$config"
! grep -Fq 'dungeonfluxdnd.com' "$config" || {
  printf '%s\n' 'legacy dungeonfluxdnd.com domain still present in dungeonflux.conf' >&2; exit 1
}

# R2-20: @accounts_closed repeats all 4 security headers + HSTS; @session_waiting includes HSTS.
accounts_closed=$(awk '/location @accounts_closed \{/,/^\s*\}/' "$config")
for header in \
  'add_header X-Content-Type-Options nosniff always;' \
  'add_header Referrer-Policy no-referrer always;' \
  'add_header Content-Security-Policy "' \
  'add_header X-Frame-Options DENY always;' \
  'include /etc/nginx/snippets/dungeonflux-hsts.conf;'; do
  grep -Fq "$header" <<< "$accounts_closed" || { printf 'missing in @accounts_closed: %s\n' "$header" >&2; exit 1; }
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

# R2-30: HTTPS default_server rejection block and pinned Host header.
grep -Fq 'listen 443 ssl default_server;' "$config"
grep -Fq 'listen [::]:443 ssl default_server;' "$config"
grep -Fq 'ssl_reject_handshake on;' "$config"
grep -Fq 'ssl_reject_handshake on;' "$tls_script"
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
