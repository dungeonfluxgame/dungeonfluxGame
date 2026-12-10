#!/usr/bin/env bash
set -Eeuo pipefail

readonly expected_ip='157.230.52.8'
readonly names=(dungeonflux.com www.dungeonflux.com play.dungeonflux.com tv.dungeonflux.com)

if [[ ${EUID} -ne 0 ]]; then
  printf '%s\n' 'Run this script as root.' >&2
  exit 1
fi

readonly acme_email="${DF_ACME_EMAIL:?Set DF_ACME_EMAIL for ACME certificate expiry notifications}"
readonly acme_email_pattern='^[^[:space:]<>@]+@[^[:space:]<>@]+\.[^[:space:]<>@]+$'
if [[ ! "$acme_email" =~ $acme_email_pattern ]]; then
  printf 'Invalid DF_ACME_EMAIL: %s\n' "$acme_email" >&2
  exit 1
fi

for name in "${names[@]}"; do
  if ! getent ahostsv4 "$name" | awk -v expected="$expected_ip" '$1 == expected { found = 1 } END { exit !found }'; then
    printf 'DNS for %s does not resolve to %s.\n' "$name" "$expected_ip" >&2
    exit 1
  fi
done

certbot certonly --nginx --dry-run \
  -d dungeonflux.com \
  -d www.dungeonflux.com \
  -d play.dungeonflux.com \
  -d tv.dungeonflux.com \
  --agree-tos \
  --email "$acme_email"

certbot --nginx \
  --reinstall \
  -d dungeonflux.com \
  -d www.dungeonflux.com \
  -d play.dungeonflux.com \
  -d tv.dungeonflux.com \
  --redirect \
  --agree-tos \
  --email "$acme_email"

python3 - <<'PY'
from pathlib import Path

config_path = Path('/etc/nginx/sites-available/dungeonflux')
lines = config_path.read_text(encoding='utf-8').splitlines()
lines = [
    'client_max_body_size 10m;' if line.strip().startswith('client_max_body_size ') else line
    for line in lines
]
redirects = {
    'dungeonflux.com': 'https://dungeonflux.com$request_uri',
    'www.dungeonflux.com': 'https://dungeonflux.com$request_uri',
    'play.dungeonflux.com': 'https://dungeonflux.com/play',
    'tv.dungeonflux.com': 'https://dungeonflux.com/tv',
}
updated = []
replaced = set()
index = 0
while index < len(lines):
    if lines[index].strip() != 'server {':
        updated.append(lines[index])
        index += 1
        continue
    start = index
    depth = 0
    while index < len(lines):
        depth += lines[index].count('{') - lines[index].count('}')
        index += 1
        if depth == 0:
            break
    block = lines[start:index]
    configured_names = set()
    server_names = set()
    for line in block:
        stripped = line.strip()
        if stripped.startswith('server_name '):
            configured = stripped.removeprefix('server_name ').rstrip(';').split()
            configured_names.update(configured)
            server_names.update(set(configured) & set(redirects))
    if 'listen 80;' in [line.strip() for line in block] and server_names:
        if len(server_names) != 1:
            raise SystemExit('Refusing an ambiguous nginx HTTP redirect server block.')
        name = server_names.pop()
        if name in replaced:
            raise SystemExit(f'Refusing duplicate HTTP redirect block for {name}.')
        replaced.add(name)
        updated.extend(
            [
                'server {',
                '    listen 80;',
                '    listen [::]:80;',
                f'    server_name {name};',
                '    location / {',
                f'        return 301 {redirects[name]};',
                '    }',
                '}',
            ]
        )
    elif '157.230.52.8' in configured_names:
        updated.extend(
            line
            for line in block
            if line.strip() != 'include /etc/nginx/snippets/dungeonflux-hsts.conf;'
        )
    else:
        updated.extend(block)

if replaced != set(redirects):
    missing = ', '.join(sorted(set(redirects) - replaced))
    raise SystemExit(f'Expected four Certbot HTTP redirect blocks; missing: {missing}')

if not any(line.strip() == 'server_name 157.230.52.8;' for line in updated):
    updated.extend(
        [
            '',
            'server {',
            '    listen 80;',
            '    listen [::]:80;',
            '    server_name 157.230.52.8;',
            '    root /opt/dungeonflux/site;',
            '    index index.html;',
            '    add_header X-Content-Type-Options nosniff always;',
            '    add_header Referrer-Policy no-referrer always;',
            '    add_header Content-Security-Policy "default-src \'none\'; img-src \'self\' data:; style-src \'self\'; style-src-attr \'unsafe-inline\'; font-src \'self\'; script-src \'none\'; media-src \'self\'; base-uri \'none\'; form-action \'none\'; object-src \'none\'; frame-ancestors \'none\'" always;',
            '    add_header X-Frame-Options DENY always;',
            '    location = /healthz {',
            '        access_log off;',
            '        default_type text/plain;',
            '        return 200 "ok\\n";',
            '    }',
            '    location ^~ /app {',
            '        return 301 https://dungeonflux.com$request_uri;',
            '    }',
            '    location / {',
            '        try_files $uri $uri/ $uri/index.html =404;',
            '    }',
            '}',
        ]
    )

if not any(line.strip() == 'ssl_reject_handshake on;' for line in updated):
    updated.extend(
        [
            '',
            '# Reject unknown TLS SNI handshakes instead of falling back to the primary certificate/virtual host.',
            'server {',
            '    listen 443 ssl default_server;',
            '    listen [::]:443 ssl default_server;',
            '    server_name _;',
            '    ssl_reject_handshake on;',
            '}',
        ]
    )

# Nginx allows ipv6only=on on at most one [::]:443 listener.
seen_ipv6only = False
deduped = []
for line in updated:
    if 'listen [::]:443 ' in line and 'ipv6only=on' in line:
        if seen_ipv6only:
            line = line.replace(' ipv6only=on', '')
        else:
            seen_ipv6only = True
    deduped.append(line)

config_path.write_text('\n'.join(deduped) + '\n', encoding='utf-8')
PY

install -d -m 0755 /etc/nginx/snippets
# Enable HTTP/2 on TLS listeners and HTTP/3 (QUIC) when supported by the installed Nginx build.
if nginx -V 2>&1 | grep -q 'http_v3_module'; then
  python3 - <<'PY'
from pathlib import Path
config_path = Path('/etc/nginx/sites-available/dungeonflux')
text = config_path.read_text(encoding='utf-8')
if 'quic reuseport' not in text:
    for marker in (
        'listen [::]:443 ssl ipv6only=on; # managed by Certbot',
        'listen [::]:443 ssl; # managed by Certbot',
    ):
        if marker in text:
            text = text.replace(
                marker,
                marker
                + '\n    listen [::]:443 quic reuseport;'
                + '\n    listen 443 quic reuseport;'
                + '\n    http2 on;'
                + '\n    http3 on;',
                1,
            )
            break
    config_path.write_text(text, encoding='utf-8')
PY
  if command -v ufw >/dev/null 2>&1; then
    ufw allow 443/udp >/dev/null 2>&1 || true
  fi
  printf '%s\n%s\n' \
    'add_header Strict-Transport-Security "max-age=31536000" always;' \
    'add_header Alt-Svc '\''h3=":443"; ma=86400'\'' always;' \
    > /etc/nginx/snippets/dungeonflux-hsts.conf
else
  printf '%s\n' 'add_header Strict-Transport-Security "max-age=31536000" always;' > /etc/nginx/snippets/dungeonflux-hsts.conf
fi
nginx -t
systemctl reload nginx

for name in "${names[@]}"; do
  curl --fail --silent --show-error --output /dev/null "https://${name}/"
done

test "$(curl --silent --show-error --output /dev/null --write-out '%{http_code}' https://www.dungeonflux.com/test-path)" = 301
test "$(curl --silent --show-error --output /dev/null --write-out '%{redirect_url}' https://www.dungeonflux.com/test-path)" = 'https://dungeonflux.com/test-path'
test "$(curl --silent --show-error --output /dev/null --write-out '%{redirect_url}' http://www.dungeonflux.com/test-path)" = 'https://dungeonflux.com/test-path'
test "$(curl --silent --show-error --output /dev/null --write-out '%{redirect_url}' http://play.dungeonflux.com/)" = 'https://dungeonflux.com/play'
test "$(curl --silent --show-error --output /dev/null --write-out '%{redirect_url}' http://tv.dungeonflux.com/)" = 'https://dungeonflux.com/tv'
test "$(curl --silent --show-error --output /dev/null --write-out '%{redirect_url}' https://play.dungeonflux.com/)" = 'https://dungeonflux.com/play'
test "$(curl --silent --show-error --output /dev/null --write-out '%{redirect_url}' https://tv.dungeonflux.com/)" = 'https://dungeonflux.com/tv'
