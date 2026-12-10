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

version_id() { printf 'c05720261025000100000000000000%02d' "$1"; }
catalog() {   # catalog <version-number> <story micro-dollars> [approved: true|false] [effective date]
  printf '{"price_version_id":"%s","effective_date":"%s","approved":%s,"prices":[{"name":"Story","micro_dollars_per_hour":%s},{"name":"Immersive","micro_dollars_per_hour":9000000},{"name":"Cinematic","micro_dollars_per_hour":20000000}]}\n' "$(version_id "$1")" "${4:-2026-10-25}" "${3:-false}" "$2"
}
assets_json() {
  printf '{"origin":"https://example.test","assets":{"hero":"/assets/hero.webp","icon-192":"/assets/icon-192.png","icon-512":"/assets/icon-512.png"%s},"fonts":{"stylesheet":"","preconnect":[]}}\n' "$1"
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
<a href="mailto:support@dungeonflux.com">support@dungeonflux.com</a>
HTML
  printf '<p data-df-money="Story" class="sum-big">3 USD</p>\n<span data-df-money="Immersive*3">24 USD</span>\n' > "$docs/de/pricing/index.html"
}

catalog 1 3500000 true > "$work/catalog.json"
catalog 1 3500000 false > "$work/catalog-unapproved.json"
catalog 1 3500000 true 2999-01-01 > "$work/catalog-future.json"
assets_json '' > "$work/assets.json"
assets_json ',"missing":"/assets/missing.png"' > "$work/assets-missing.json"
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
CATALOG=$work/catalog-unapproved.json refuses 'purchases open on an unapproved price version' build "$work/docs" "$work/o5" DF_ACCOUNTS_OPEN=true DF_PURCHASES_OPEN=true
CATALOG=$work/catalog-future.json refuses 'purchases open before the price version is effective' build "$work/docs" "$work/o6" DF_ACCOUNTS_OPEN=true DF_PURCHASES_OPEN=true
CATALOG=$work/catalog.json build "$work/docs" "$work/o7" DF_ACCOUNTS_OPEN=true DF_PURCHASES_OPEN=true > /dev/null || die 'an approved, effective price version could not open purchases'

catalog 2 3500000 true > "$work/catalog-v2.json"

# 3. The real pages: the actual copy states, closed and open (open needs an approved, effective version).
if grep -q approved "$root/content/site-assets.json"; then die 'the approval must live in the price catalog, not the assets file'; fi
CATALOG=$work/catalog.json ASSETS=$root/content/site-assets.json build "$root/docs" "$work/real-closed" > /dev/null
CATALOG=$work/catalog.json ASSETS=$root/content/site-assets.json build "$root/docs" "$work/real-open" DF_ACCOUNTS_OPEN=true DF_PURCHASES_OPEN=true > /dev/null
CATALOG=$work/catalog-unapproved.json ASSETS=$root/content/site-assets.json build "$root/docs" "$work/real-unapproved" > /dev/null
unapproved=$work/real-unapproved/pricing/index.html
closed=$work/real-closed/pricing/index.html
open=$work/real-open/pricing/index.html
grep -Fq '<p class="sum-big">$3.50</p>' "$closed" || die 'real page: Story amount'
grep -Fq '<p class="sum-big">$9</p>' "$closed" || die 'real page: Immersive amount'
if grep -Fq 'Two hours and fifteen minutes' "$closed" "$open"; then die 'the fractional-hour maximum is still published'; fi
grep -Fq 'rolling one' "$closed" || die 'the rolling-hour rule is missing'
# Purchases closed with an approved catalog: "not open yet", never "not approved".
grep -Fq 'Buying credit isn&rsquo;t open yet.' "$closed" || die 'closed copy: purchase sentence'
if grep -Eq 'have not been approved|Proposed pilot pricing|Pilot draft|counsel have not yet approved|None yet' "$closed"; then die 'an approved catalog with purchases closed still says the prices are not approved'; fi
grep -Fq "<dd>$(version_id 1)</dd>" "$closed" || die 'an approved catalog should show its version even while purchases are closed'
# An unapproved catalog says so.
grep -Fq 'have not been approved' "$unapproved" || die 'unapproved copy: approval note'
grep -Fq 'Proposed pilot pricing' "$unapproved" || die 'unapproved copy: provisional pill'
grep -Fq 'Pilot draft. No numbered version' "$unapproved" || die 'unapproved copy: draft version'
grep -Fq 'Buying credit isn&rsquo;t open yet.' "$unapproved" || die 'unapproved copy: purchase sentence'
# Billing copy follows the hosted policy: a sent call is billed and never refunded; no automatic credit example.
grep -Fq 'never sent is not charged' "$closed" || die 'billing copy: unsent work'
grep -Fq 'not refunded' "$closed" || die 'billing copy: a sent call is not refunded'
if grep -Eq '0\.00, credited|is credited, and play|Credited, not charged' "$closed"; then die 'the page still promises automatic failure credits'; fi
grep -Fq 'You can add credit from your account page.' "$open" || die 'open copy: purchase sentence'
if grep -Eq 'You cannot buy credit yet|have not been approved|Proposed pilot pricing|Pilot draft|counsel have not yet approved|None yet' "$open"; then die 'open page still carries the not-approved copy'; fi
grep -Fq "<dd>$(version_id 1)</dd>" "$open" && grep -Fq '<dd>2026-10-25</dd>' "$open" || die 'open copy: the approved version and date are not shown'
if grep -Eq 'noch nicht genehmigt|nicht gekauft' "$work/real-open/de/pricing/index.html"; then die 'open German page still carries the not-approved copy'; fi
if grep -Eq 'aún no se han aprobado|Todavía no' "$work/real-open/es/pricing/index.html"; then die 'open Spanish page still carries the not-approved copy'; fi
if grep -Eq 'pas été approuvés|pas encore disponible' "$work/real-open/fr/pricing/index.html"; then die 'open French page still carries the not-approved copy'; fi
grep -Fq 'noch nicht genehmigt' "$work/real-unapproved/de/pricing/index.html" || die 'unapproved German copy is missing'
# Metadata follows the catalog's approval: an approved catalog never says proposed, whether or not purchases are open.
pattern='<title>[^<]*proposed|og:title" content="[^"]*proposed|"name": "[^"]*proposed|name="description" content="[^"]*proposed|twitter:description" content="[^"]*proposed|name="robots"'
grep -Fq '<title>DungeonFlux pricing: rates by table-hour</title>' "$closed" || die 'approved title (purchases closed)'
grep -Fq '<title>DungeonFlux pricing: rates by table-hour</title>' "$open" || die 'approved title (purchases open)'
if grep -Eq "$pattern" "$closed" "$open"; then die 'approved head metadata still says proposed or noindex'; fi
grep -Fq '<title>DungeonFlux pricing: proposed pilot rates by table-hour</title>' "$unapproved" || die 'unapproved title'
grep -Fq 'name="robots" content="noindex"' "$unapproved" || die 'an unapproved page lost its noindex'
grep -Fq 'Rythme' "$work/real-closed/fr/pricing/index.html" || die 'French phone labels are not translated'
if grep -Fq 'Most you can be charged' "$work/real-closed/fr/pricing/index.html"; then die 'French phone labels are still English'; fi
grep -Fq 'Seite <a' "$work/real-closed/de/pricing/index.html" || die 'German page wording'
if grep -Fq '</a> Seite.' "$work/real-closed/de/pricing/index.html"; then die 'German page still repeats Seite'; fi
grep -Fq 'roll results to everyone, except secret checks' "$work/real-closed/rules/index.html" || die 'the rules page omits the secret-roll exception'
grep -Fq '"logo": "https://dungeonflux.com/assets/icon-512.png"' "$work/real-closed/index.html" || die 'the real structured-data logo is missing'
grep -Fq 'srcset="/assets/scene-tavern-barkeep-talk-rain-828.webp 828w, /assets/scene-tavern-barkeep-talk-rain.webp 1672w"' "$work/real-closed/index.html" || die 'the hero has no responsive sources from the manifest'
[[ -s "$work/real-closed/assets/scene-tavern-barkeep-talk-rain-828.webp" ]] || die 'the smaller hero is not in the published tree'
grep -Fq 'href="/assets/fonts/fonts.css"' "$work/real-closed/index.html" || die 'the site does not load its local fonts stylesheet'
if grep -rIl 'fonts.googleapis.com\|fonts.gstatic.com' "$work/real-closed" "$work/real-open" | grep -q .; then die 'a published page still names Google Fonts'; fi
[[ -s "$work/real-closed/assets/fonts/fonts.css" && -s "$work/real-closed/assets/fonts/OFL-spectral.txt" && -s "$work/real-closed/assets/fonts/OFL-barlow-semi-condensed.txt" ]] || die 'the local fonts or their licences are not in the published tree'

# Every rendered page ends with the footer, the legal links and the SRD attribution (nothing is truncated).
for tree in "$work/real-closed" "$work/real-open"; do
  while IFS= read -r html; do
    case "$html" in */app/*|*/404.html) continue ;; esac
    for needle in 'class="foot"' 'legal/terms/' 'legal/privacy/' 'legal/refunds/' 'legal/credits/' 'legal/content/' 'SRD 5.2.1'; do
      grep -Fq "$needle" "$html" || die "a rendered page lacks $needle: $html"
    done
    [[ $(tail -c 30 "$html" | tr -d '[:space:]') == *'</html>' ]] || die "a rendered page does not end with </html>: $html"
    [[ $(grep -c '</footer>' "$html") -eq 1 ]] || die "a rendered page has no closing footer: $html"
  done < <(find "$tree" -name '*.html')
done

# The localized open purchase copy, and one refund rule on every refund page.
grep -Fq 'Du kannst Guthaben auf deiner Kontoseite aufladen.' "$work/real-open/de/pricing/index.html" || die 'open German purchase copy is missing'
grep -Fq 'Puedes añadir crédito desde la página de tu cuenta.' "$work/real-open/es/pricing/index.html" || die 'open Spanish purchase copy is missing'
grep -Fq 'Vous pouvez ajouter du crédit depuis la page de votre compte.' "$work/real-open/fr/pricing/index.html" || die 'open French purchase copy is missing'
grep -Fq 'Used service is not refunded, except where' "$work/real-closed/legal/refunds/index.html" || die 'refund rule (English)'
grep -Fq 'werden nicht erstattet, außer' "$work/real-closed/de/legal/refunds/index.html" || die 'refund rule (German)'
grep -Fq 'no se reembolsa, salvo' "$work/real-closed/es/legal/refunds/index.html" || die 'refund rule (Spanish)'
grep -Fq 'n’est pas remboursé, sauf' "$work/real-closed/fr/legal/refunds/index.html" || die 'refund rule (French)'
if grep -Eqi 'documented (service )?defect|dokumentierten|defecto documentado|défaut (de service )?documenté|credited, not charged|15 minutes proposed|15 Minuten' "$work"/real-closed/legal/refunds/index.html "$work"/real-closed/*/legal/refunds/index.html; then die 'a refund page still promises the old rule'; fi

# H-4: how-it-works pages use Shared Session Compute Authorization terminology across all 4 locales.
for hiw in "$work/real-closed/how-it-works/index.html" "$work/real-closed/de/how-it-works/index.html" "$work/real-closed/es/how-it-works/index.html" "$work/real-closed/fr/how-it-works/index.html"; do
  grep -Fq 'Shared Session Compute Authorization' "$hiw" || die "how-it-works page missing Shared Session Compute Authorization: $hiw"
  if grep -Eiq 'with the pot|la cagnotte|el fondo común|topf' "$hiw"; then die "how-it-works page still uses legacy pot wording: $hiw"; fi
done

# H-5: every localized app placeholder page carries the verbatim SRD 5.2.1 CC-BY-4.0 attribution footer.
for lang_prefix in '' 'de/' 'es/' 'fr/'; do
  for app_sub in '' 'sign-in/' 'sign-up/'; do
    app_page="$root/docs/${lang_prefix}app/${app_sub}index.html"
    for needle in 'class="foot"' 'SRD 5.2.1' 'https://www.dndbeyond.com/srd' 'https://creativecommons.org/licenses/by/4.0/legalcode'; do
      grep -Fq "$needle" "$app_page" || die "app page lacks $needle: $app_page"
    done
  done
done

# M-12: pricing pages reflect the closed-loop 14-day untouched-pack refund policy and 30-day promotional expiry.
for pricing_page in "$work/real-closed/pricing/index.html" "$work/real-closed/de/pricing/index.html" "$work/real-closed/es/pricing/index.html" "$work/real-closed/fr/pricing/index.html"; do
  grep -Fq '14' "$pricing_page" && grep -Fq '30' "$pricing_page" || die "pricing page missing 14-day refund / 30-day promo expiry terms: $pricing_page"
  if grep -Eiq 'Unused purchased credit can be refunded|kann nicht verwendetes gekauftes Guthaben auf die ursprüngliche Zahlungsmethode zurückerstattet werden|el crédito comprado sin usar puede reembolsarse|le crédit acheté et inutilisé peut être remboursé' "$pricing_page"; then
    die "pricing page still promises broad refunds of all unused credit: $pricing_page"
  fi
done

# 4. The comparison with the portal's own answer (`df-portal-hosted --check-config`), from sandboxed readiness JSON.
readiness() {   # readiness <accounts> <purchases> <catalog-file> <published version or ""> <published proposed or "">
  local version=null proposed=null
  [[ -z $4 ]] || version=\"$4\"
  [[ -z $5 ]] || proposed=$5
  printf '{"profile":"demo","accounts_open":%s,"purchases_open":%s,"prices_approved":true,"price_version_id":"%s","price_catalog":"%s","published_price_version_id":%s,"published_proposed_pilot":%s}\n' "$1" "$2" "$(version_id 1)" "$3" "$version" "$proposed"
}
sandbox=$work/portal
mkdir -p "$sandbox/opt/portal"
cp "$work/catalog.json" "$sandbox/opt/portal/customer-prices.json"
catalog_path=/opt/portal/customer-prices.json
check() { DF_PORTAL_ROOT=$sandbox bash "$renderer" --check-portal "$1" "$2" "${3:-$work/catalog.json}"; }
printf 'DF_ACCOUNTS_OPEN=false\n' > "$work/business-closed.env"
printf '  DF_ACCOUNTS_OPEN = true  \n' > "$work/business-indented.env"
printf 'DF_ACCOUNTS_OPEN=true\n' > "$work/business-open.env"
printf 'DF_ACCOUNTS_OPEN=true\nDF_PURCHASES_OPEN=false\n' > "$work/business-conflict.env"
readiness false false "$catalog_path" "$(version_id 1)" false > "$work/ready-closed.json"
readiness true true "$catalog_path" "$(version_id 1)" false > "$work/ready-open.json"
check "$work/business-closed.env" "$work/ready-closed.json" | grep -Fxq 'DF_PURCHASES_OPEN=false' || die 'the matching closed portal was refused'
check "$work/business-open.env" "$work/ready-open.json" | grep -Fxq 'DF_PURCHASES_OPEN=true' || die 'the portal answer purchases_open=true was not carried'
refuses 'an indented open flag against a closed portal' check "$work/business-indented.env" "$work/ready-closed.json"
[[ $(bash "$renderer" --get "$work/business-indented.env" DF_ACCOUNTS_OPEN) == true ]] || die 'the shared parser did not trim whitespace'
refuses 'a purchase flag that disagrees with the portal' check "$work/business-conflict.env" "$work/ready-open.json"
catalog 2 3500000 true > "$sandbox/opt/portal/customer-prices.json"
refuses 'a different price version in the portal file' check "$work/business-closed.env" "$work/ready-closed.json"
catalog 1 4000000 true > "$sandbox/opt/portal/customer-prices.json"
refuses 'a different amount in the portal file' check "$work/business-closed.env" "$work/ready-closed.json"
catalog 1 3500000 false > "$sandbox/opt/portal/customer-prices.json"
refuses 'a different approval in the portal file' check "$work/business-closed.env" "$work/ready-closed.json"
cp "$work/catalog.json" "$sandbox/opt/portal/customer-prices.json"
readiness false false "$catalog_path" "$(version_id 2)" false > "$work/ready-newer.json"
refuses 'a later published price version in the database' check "$work/business-closed.env" "$work/ready-newer.json"
readiness false false "$catalog_path" "" "" > "$work/ready-none.json"
refuses 'no published price version in the database' check "$work/business-closed.env" "$work/ready-none.json"
readiness false false "$catalog_path" "$(version_id 1)" true > "$work/ready-proposed.json"
refuses 'a database version still published as proposed while the catalog is approved' check "$work/business-closed.env" "$work/ready-proposed.json"
printf 'not json\n' > "$work/ready-bad.json"
refuses 'a portal answer that is not JSON' check "$work/business-closed.env" "$work/ready-bad.json"
grep -Fq -- '--check-config' "$root/deploy/demo/deploy.sh" || die 'the remote deploy does not ask the portal for its configuration'

# 5. The remote render step (extracted from deploy.sh) in the sandbox; the lock comes first.
body=$work/remote-body.sh
awk "/<<'REMOTE'\$/ {capture = 1; next} /^REMOTE\$/ {capture = 0} capture" "$root/deploy/demo/deploy.sh" > "$body"
lock_line=$(grep -n '^flock -w 120 8' "$body" | cut -d: -f1)
render_line=$(grep -n '^\[\[ "\$mode" != deploy \]\] || render_public_site' "$body" | cut -d: -f1)
[[ -n $lock_line && -n $render_line && $lock_line -lt $render_line ]] || die 'the site is rendered before the portal-deploy lock is taken'
function_text=$(awk '/^render_public_site\(\) \{/ {capture = 1} capture {print} /^\}/ {if (capture) exit}' "$body")
[[ -n $function_text ]] || die 'render_public_site was not found in the remote body'
grep -q 'RuntimeMaxSec' "$body" || die 'the transient portal check is not time-limited'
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
remote_render() {   # remote_render <staging-dir> <readiness-json>
  (
    set -Eeuo pipefail
    export DF_PORTAL_ROOT=$sandbox
    staging=$1
    readiness_file=$2
    incoming_render_config=$1/incoming/render-config.tar.gz
    incoming_renderer=$renderer
    business_env=$1/business.env
    portal_unit=/nonexistent
    portal_readiness() { cat "$readiness_file"; }
    eval "$function_text"
    render_public_site
  )
}
stage "$work/stage-ok" "$work/catalog.json"
remote_render "$work/stage-ok" "$work/ready-closed.json" > "$work/remote-ok.log" 2>&1 || die "the remote render refused a matching portal: $(cat "$work/remote-ok.log")"
grep -Fq '<p class="sum-big">$3.50</p>' "$work/stage-ok/site.next/pricing/index.html" || die 'the remote render did not publish the catalog amounts'
stage "$work/stage-bad" "$work/catalog-v2.json"
if remote_render "$work/stage-bad" "$work/ready-closed.json" > "$work/remote-bad.log" 2>&1; then die 'the remote render accepted a site catalog that differs from the portal'; fi
grep -Fq 'data-df-money' "$work/stage-bad/site.next/pricing/index.html" || die 'the remote render changed the site before refusing'

# 6. The deploy entry point, in a scratch repository with fake ssh and scp.
repo=$work/repo
mkdir -p "$repo/deploy/demo" "$repo/deploy/scripts" "$repo/content" "$work/bin" "$work/home/.ssh"
cp "$root/deploy/demo/deploy.sh" "$root/deploy/demo/compose.yml" "$root/deploy/demo/site-release.env" "$repo/deploy/demo/"
cp "$renderer" "$root/deploy/scripts/site-tree.sh" "$repo/deploy/scripts/"
cp "$work/catalog.json" "$repo/content/customer-prices.json"
cp "$work/assets.json" "$repo/content/site-assets.json"
: > "$work/home/.ssh/id_ed25519_dungeonflux"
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
