#!/usr/bin/env bash
# The public site is published only as rendered, allowlisted output. This runs the real renderer (through
# build-site.sh) and asserts the published HTML: amounts and examples come from the hosted price catalog by pace
# id, the real purchase-copy states switch with the flag, assets resolve from the assets file and must exist.
# It also runs the remote deploy's render step (extracted from deploy.sh) in a sandbox, the renderer's
# --check-portal comparison against a sandboxed portal unit, and the deploy entry point (fake ssh and scp).
set -Eeuo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
mkdir -p "$root/artifacts/tmp"
work=$(mktemp -d "$root/artifacts/tmp/SITEPRICES.XXXXXX")
trap 'rm -rf "$work"' EXIT
renderer=$root/deploy/scripts/render-site.sh

die() { printf 'site price test: %s\n' "$1" >&2; exit 1; }

catalog() {
  printf '{"price_version_id":"v%s","effective_date":"2026-10-25","prices":[{"name":"Story","micro_dollars_per_hour":%s},{"name":"Immersive","micro_dollars_per_hour":9000000},{"name":"Cinematic","micro_dollars_per_hour":20000000}]}\n' "$1" "$2"
}
assets_json() {
  printf '{"origin":"https://example.test","approved_price_version":"%s","assets":{"hero":"/assets/hero.webp","icon-192":"/assets/icon-192.png","icon-512":"/assets/icon-512.png"%s},"fonts":{"stylesheet":"","preconnect":[]}}\n' "$1" "$2"
}

make_docs() {
  local docs=$1
  mkdir -p "$docs/assets/demo" "$docs/app" "$docs/pricing" "$docs/de/pricing"
  for entry in index.html 404.html robots.txt sitemap.xml styles.css; do printf 'x\n' > "$docs/$entry"; done
  printf '{"icons":[{"src":"/assets/icon-192.png","sizes":"192x192"}]}\n' > "$docs/site.webmanifest"
  for entry in changelog es fr help how-it-works legal news rules status; do mkdir -p "$docs/$entry"; printf 'x\n' > "$docs/$entry/index.html"; done
  printf 'x\n' > "$docs/de/index.html"
  printf 'dev only\n' > "$docs/README.md"
  printf 'footage\n' > "$docs/assets/demo/clip.webm"
  printf 'png\n' > "$docs/assets/icon-192.png"
  printf 'png\n' > "$docs/assets/icon-512.png"
  printf 'webp\n' > "$docs/assets/hero.webp"
  printf 'x\n' > "$docs/app/index.html"
  cat > "$docs/pricing/index.html" <<'HTML'
<script type="application/ld+json">{"@type": "Organization", "logo": "https://old.example/assets/icon-512.png"}</script>
<p data-df-money="Story" class="sum-big">$3</p>
<p data-df-money="Immersive" class="sum-big">$8</p>
<p>Three hours at Immersive costs at most <span data-df-money="Immersive*3">$24</span>.</p>
<img data-df-asset="hero" src="assets/hero.webp">
<a href="mailto:support@dungeonfluxdnd.com">support@dungeonfluxdnd.com</a>
HTML
  printf '<p data-df-money="Story" class="sum-big">3 USD</p>\n<span data-df-money="Immersive*3">24 USD</span>\n' > "$docs/de/pricing/index.html"
}

catalog 1 3500000 > "$work/catalog.json"
assets_json '' '' > "$work/assets.json"
assets_json v1 '' > "$work/assets-approved.json"
assets_json '' ',"missing":"/assets/missing.png"' > "$work/assets-missing.json"
make_docs "$work/docs"

build() {   # build <docs> <out> [VAR=value...] with the catalog and assets chosen by CATALOG and ASSETS
  local docs=$1 out=$2
  shift 2
  env DF_CUSTOMER_PRICES="${CATALOG:-$work/catalog.json}" DF_SITE_ASSETS="${ASSETS:-$work/assets.json}" "$@" \
    bash "$root/deploy/scripts/build-site.sh" "$docs" "$out"
}
refuses() {   # refuses <label> <command...>
  local label=$1
  shift
  if "$@" > /dev/null 2>&1; then die "accepted: $label"; fi
}

# 1. Fixture output: amounts, derived examples, logo and manifest icon by id, no development files.
build "$work/docs" "$work/closed" > /dev/null
page=$work/closed/pricing/index.html
grep -Fq '<p class="sum-big">$3.50</p>' "$page" || die 'Story amount is not from the catalog'
grep -Fq 'at most <span>$27</span>' "$page" || die 'the worked example was not derived from the catalog'
grep -Fq '"logo": "https://example.test/assets/icon-512.png"' "$page" || die 'the structured-data logo does not come from the manifest'
grep -Fq '3,50 USD' "$work/closed/de/pricing/index.html" || die 'the German amount does not use a decimal comma'
grep -Fq '"src" : "/assets/icon-192.png"' "$work/closed/site.webmanifest" || die 'the web-manifest icon was not resolved by id'
if grep -q 'data-df-' "$page"; then die 'a configuration marker survived in the published page'; fi
[[ ! -e "$work/closed/README.md" && ! -e "$work/closed/assets/demo" ]] || die 'development material reached the published tree'

# 2. Failure cases, each reaching its own check.
catalog 1 3333333 > "$work/inexact.json"
CATALOG=$work/inexact.json refuses 'an amount that is not whole cents' build "$work/docs" "$work/o1"
printf '%s\n' '{"prices":[{"name":"Story","micro_dollars_per_hour":3000000}]}' > "$work/missing-pace.json"
CATALOG=$work/missing-pace.json refuses 'a pace the catalog lacks' build "$work/docs" "$work/o2"
ASSETS=$work/assets-missing.json refuses 'a manifest path without a file' build "$work/docs" "$work/o3"
missing_output=$(ASSETS=$work/assets-missing.json build "$work/docs" "$work/o3b" 2>&1 || true)
grep -q 'missing file: /assets/missing.png' <<< "$missing_output" || die 'the missing-file check was not reached'
refuses 'purchases open with accounts closed' build "$work/docs" "$work/o4" DF_PURCHASES_OPEN=true
refuses 'purchases open without an approved price version' build "$work/docs" "$work/o5" DF_ACCOUNTS_OPEN=true DF_PURCHASES_OPEN=true
catalog 2 3500000 > "$work/catalog-v2.json"
CATALOG=$work/catalog-v2.json ASSETS=$work/assets-approved.json refuses 'purchases open on a different price version than the approved one' build "$work/docs" "$work/o6" DF_ACCOUNTS_OPEN=true DF_PURCHASES_OPEN=true

# 3. The real pages: the actual copy states, closed and open (open needs an approved, effective version).
sed 's/"approved_price_version": ""/"approved_price_version": "v1"/' "$root/content/site-assets.json" > "$work/assets-real-approved.json"
grep -q '"approved_price_version": "v1"' "$work/assets-real-approved.json" || die 'could not prepare the approved assets file'
CATALOG=$work/catalog.json ASSETS=$work/assets-real-approved.json build "$root/docs" "$work/real-closed" > /dev/null
CATALOG=$work/catalog.json ASSETS=$work/assets-real-approved.json build "$root/docs" "$work/real-open" DF_ACCOUNTS_OPEN=true DF_PURCHASES_OPEN=true > /dev/null
closed=$work/real-closed/pricing/index.html
open=$work/real-open/pricing/index.html
grep -Fq '<p class="sum-big">$3.50</p>' "$closed" || die 'real page: Story amount'
grep -Fq '<p class="sum-big">$9</p>' "$closed" || die 'real page: Immersive amount'
if grep -Fq 'Two hours and fifteen minutes' "$closed" "$open"; then die 'the fractional-hour maximum is still published'; fi
grep -Fq 'rolling one' "$closed" || die 'the rolling-hour rule is missing'
grep -Fq 'You cannot buy credit yet.' "$closed" || die 'closed copy: purchase sentence'
grep -Fq 'have not been approved' "$closed" || die 'closed copy: approval note'
grep -Fq 'Proposed pilot pricing' "$closed" || die 'closed copy: provisional pill'
grep -Fq 'Pilot draft. No numbered version' "$closed" || die 'closed copy: draft version'
grep -Fq 'You can add credit from your account page.' "$open" || die 'open copy: purchase sentence'
if grep -Eq 'You cannot buy credit yet|have not been approved|Proposed pilot pricing|Pilot draft|counsel have not yet approved|None yet' "$open"; then die 'open page still carries the not-approved copy'; fi
grep -Fq '<dd>v1</dd>' "$open" && grep -Fq '<dd>2026-10-25</dd>' "$open" || die 'open copy: the approved version and date are not shown'
if grep -Eq 'noch nicht genehmigt|nicht gekauft' "$work/real-open/de/pricing/index.html"; then die 'open German page still carries the not-approved copy'; fi
if grep -Eq 'aún no se han aprobado|Todavía no' "$work/real-open/es/pricing/index.html"; then die 'open Spanish page still carries the not-approved copy'; fi
if grep -Eq 'pas été approuvés|pas encore disponible' "$work/real-open/fr/pricing/index.html"; then die 'open French page still carries the not-approved copy'; fi
grep -Fq 'noch nicht genehmigt' "$work/real-closed/de/pricing/index.html" || die 'closed German copy is missing'
grep -Fq 'Rythme' "$work/real-closed/fr/pricing/index.html" || die 'French phone labels are not translated'
if grep -Fq 'Most you can be charged' "$work/real-closed/fr/pricing/index.html"; then die 'French phone labels are still English'; fi
grep -Fq 'Seite <a' "$work/real-closed/de/pricing/index.html" || die 'German page wording'
if grep -Fq '</a> Seite.' "$work/real-closed/de/pricing/index.html"; then die 'German page still repeats Seite'; fi
grep -Fq 'roll results to everyone, except secret checks' "$work/real-closed/rules/index.html" || die 'the rules page omits the secret-roll exception'
grep -Fq '"logo": "https://dungeonfluxdnd.com/assets/icon-512.png"' "$work/real-closed/index.html" || die 'the real structured-data logo is missing'

# 4. The remote comparison against a sandboxed portal: its unit, demo.env, portal.env and forced account setting.
sandbox=$work/portal
mkdir -p "$sandbox/etc/systemd/system" "$sandbox/etc/dungeonflux" "$sandbox/opt/dungeonflux/app/content" "$sandbox/srv"
cp "$root/deploy/demo/df-portal-hosted.service" "$sandbox/etc/systemd/system/df-portal-hosted.service"
cp "$work/catalog.json" "$sandbox/opt/dungeonflux/app/content/customer-prices.json"
: > "$sandbox/etc/dungeonflux/demo.env"
printf 'DF_ACCOUNTS_OPEN=true\n' > "$sandbox/etc/dungeonflux/portal.env"
unit=/etc/systemd/system/df-portal-hosted.service
check() { DF_PORTAL_ROOT=$sandbox bash "$renderer" --check-portal "$1" "$sandbox$unit" "${2:-$work/catalog.json}"; }
printf 'DF_ACCOUNTS_OPEN=false\n' > "$work/business-closed.env"
printf '  DF_ACCOUNTS_OPEN = true  \n' > "$work/business-indented.env"
check "$work/business-closed.env" | grep -Fxq 'DF_PURCHASES_OPEN=false' || die 'the closed demo portal was refused (its unit forces accounts closed over portal.env)'
refuses 'an indented open flag against the forced closed setting' check "$work/business-indented.env"
[[ $(bash "$renderer" --get "$work/business-indented.env" DF_ACCOUNTS_OPEN) == true ]] || die 'the shared parser did not trim whitespace'
printf 'DF_STRIPE_LIVE=true\nDF_STRIPE_SECRET_KEY=sk\nDF_STRIPE_WEBHOOK_SECRET=wh\n' > "$sandbox/etc/dungeonflux/portal.env"
refuses 'credentials the portal rejects' check "$work/business-closed.env"
printf 'DF_STRIPE_SECRET_KEY=sk_test_abc\nDF_STRIPE_WEBHOOK_SECRET=whsec_abc\n' > "$sandbox/etc/dungeonflux/demo.env"
printf '' > "$sandbox/etc/dungeonflux/portal.env"
check "$work/business-closed.env" | grep -Fxq 'DF_PURCHASES_OPEN=false' || die 'test-mode checkout (read from demo.env) must not open purchases'
printf 'DF_STRIPE_LIVE=true\nDF_STRIPE_SECRET_KEY=sk_live_abc\nDF_STRIPE_WEBHOOK_SECRET=whsec_abc\n' > "$sandbox/etc/dungeonflux/demo.env"
refuses 'live checkout while the unit forces accounts closed' check "$work/business-closed.env"
sed 's/DF_ACCOUNTS_OPEN=false/DF_ACCOUNTS_OPEN=true/' "$root/deploy/demo/df-portal-hosted.service" > "$sandbox$unit"
printf 'DF_ACCOUNTS_OPEN=true\n' > "$work/business-open.env"
check "$work/business-open.env" | grep -Fxq 'DF_PURCHASES_OPEN=true' || die 'valid live checkout did not report purchases open'
printf 'DF_ACCOUNTS_OPEN=true\nDF_PURCHASES_OPEN=false\n' > "$work/business-conflict.env"
refuses 'a purchase flag that disagrees with the portal' check "$work/business-conflict.env"
printf '' > "$sandbox/etc/dungeonflux/demo.env"
catalog 2 3500000 > "$sandbox/opt/dungeonflux/app/content/customer-prices.json"
refuses 'a different price version' check "$work/business-open.env"
catalog 1 4000000 > "$sandbox/opt/dungeonflux/app/content/customer-prices.json"
refuses 'a different amount' check "$work/business-open.env"
catalog 1 3500000 > "$sandbox/opt/dungeonflux/app/content/customer-prices.json"
printf 'DF_CUSTOMER_PRICES=/srv/other.json\n' > "$sandbox/etc/dungeonflux/portal.env"
catalog 3 3500000 > "$sandbox/srv/other.json"
refuses 'the catalog the portal resolves through DF_CUSTOMER_PRICES' check "$work/business-open.env"
: > "$sandbox/etc/dungeonflux/portal.env"
check "$work/business-open.env" | grep -Fxq 'DF_PURCHASES_OPEN=false' || die 'the matching portal was refused'

# 5. The remote render step (extracted from deploy.sh) in the sandbox; the lock comes first.
body=$work/remote-body.sh
awk "/<<'REMOTE'\$/ {capture = 1; next} /^REMOTE\$/ {capture = 0} capture" "$root/deploy/demo/deploy.sh" > "$body"
lock_line=$(grep -n '^flock -w 120 8' "$body" | cut -d: -f1)
render_line=$(grep -n '^\[\[ "\$mode" != deploy \]\] || render_public_site' "$body" | cut -d: -f1)
[[ -n $lock_line && -n $render_line && $lock_line -lt $render_line ]] || die 'the site is rendered before the portal-deploy lock is taken'
function_text=$(awk '/^render_public_site\(\) \{/ {capture = 1} capture {print} /^\}/ {if (capture) exit}' "$body")
[[ -n $function_text ]] || die 'render_public_site was not found in the remote body'
stage() {   # stage <catalog-for-site> -> a fresh staging directory with an unrendered allowlisted tree
  local dir=$1 site_catalog=$2
  rm -rf "$dir"
  mkdir -p "$dir/site.next" "$dir/app.next" "$dir/render-config" "$dir/incoming"
  bash "$root/deploy/scripts/site-tree.sh" "$work/docs" "$dir/site.next"
  printf 'x\n' > "$dir/app.next/index.html"
  cp "$site_catalog" "$dir/render-config/customer-prices.json"
  cp "$work/assets.json" "$dir/render-config/site-assets.json"
  tar -C "$dir/render-config" -czf "$dir/incoming/render-config.tar.gz" .
  rm -rf "$dir/render-config"
  cp "$root/deploy/demo/site-release.env" "$dir/business.env"
}
remote_render() {   # remote_render <staging-dir>
  (
    set -Eeuo pipefail
    export DF_PORTAL_ROOT=$sandbox
    staging=$1
    incoming_render_config=$1/incoming/render-config.tar.gz
    incoming_renderer=$renderer
    business_env=$1/business.env
    portal_unit=$sandbox/etc/systemd/system/df-portal-hosted.service
    eval "$function_text"
    render_public_site
  )
}
sed 's/DF_ACCOUNTS_OPEN=true/DF_ACCOUNTS_OPEN=false/' "$sandbox$unit" > "$sandbox/unit.tmp" && mv "$sandbox/unit.tmp" "$sandbox$unit"
stage "$work/stage-ok" "$work/catalog.json"
remote_render "$work/stage-ok" > "$work/remote-ok.log" 2>&1 || die "the remote render refused a matching portal: $(cat "$work/remote-ok.log")"
grep -Fq '<p class="sum-big">$3.50</p>' "$work/stage-ok/site.next/pricing/index.html" || die 'the remote render did not publish the catalog amounts'
stage "$work/stage-bad" "$work/catalog-v2.json"
if remote_render "$work/stage-bad" > "$work/remote-bad.log" 2>&1; then die 'the remote render accepted a site catalog that differs from the portal'; fi
grep -Fq 'data-df-money' "$work/stage-bad/site.next/pricing/index.html" || die 'the remote render changed the site before refusing'

# 6. The deploy entry point, in a scratch repository with fake ssh and scp.
repo=$work/repo
mkdir -p "$repo/deploy/demo" "$repo/deploy/scripts" "$repo/content" "$work/bin" "$work/home/.ssh"
cp "$root/deploy/demo/deploy.sh" "$root/deploy/demo/compose.yml" "$root/deploy/demo/site-release.env" "$repo/deploy/demo/"
cp "$renderer" "$root/deploy/scripts/site-tree.sh" "$repo/deploy/scripts/"
cp "$work/catalog.json" "$repo/content/customer-prices.json"
cp "$work/assets.json" "$repo/content/site-assets.json"
: > "$work/home/.ssh/id_ed25519_dungeonfluxdnd"
make_docs "$repo/docs"
git -C "$repo" init -q
git -C "$repo" config core.autocrlf false
git -C "$repo" add .
git -C "$repo" -c user.name=test -c user.email=test@example.test -c commit.gpgsign=false commit -q -m fixture
for tool in ssh scp; do
  cat > "$work/bin/$tool" <<FAKE
#!/usr/bin/env bash
printf '%s %s\n' "$tool" "\$*" >> "$work/calls.log"
[[ "$tool" == ssh ]] && printf '%s\n' /tmp/df-demo-upload.TEST123
exit 0
FAKE
  chmod +x "$work/bin/$tool"
done
digest=sha256:$(printf '0%.0s' {1..64})
: > "$work/calls.log"
HOME="$work/home" PATH="$work/bin:$PATH" bash "$repo/deploy/demo/deploy.sh" "$digest" > "$work/ok.log" 2>&1 || die 'a matching catalog was refused by the deploy'
grep -q 'site.tar.gz' "$work/calls.log" && grep -q 'render-config.tar.gz' "$work/calls.log" || die 'the deploy did not upload the site and the catalog'
: > "$work/calls.log"
if env DF_CUSTOMER_PRICES="$work/inexact.json" HOME="$work/home" PATH="$work/bin:$PATH" bash "$repo/deploy/demo/deploy.sh" "$digest" > "$work/bad.log" 2>&1; then die 'the deploy accepted an inexact catalog'; fi
grep -q 'disagree' "$work/bad.log" || die 'the deploy refused for the wrong reason'
if grep -q 'site.tar.gz' "$work/calls.log"; then die 'the deploy uploaded despite the disagreement'; fi

printf '%s\n' 'site price checks passed'
