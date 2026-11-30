#!/usr/bin/env bash
# Renders the public site's configuration into an allowlisted tree (see build-site.sh). Besides the render it
# has three read-only modes that share its parser, so the deploy's comparisons and the render never disagree:
#   render-site.sh --get <env-file> <KEY>
#   render-site.sh --compare-prices <portal-catalog> <site-catalog>
#   render-site.sh --check-portal <business.env> <portal.service> <site-catalog>
set -Eeuo pipefail

fail() { printf 'site renderer: %s\n' "$1" >&2; exit 1; }

# The one environment-file parser: KEY=VALUE lines, comments and blanks skipped, key and value trimmed of
# whitespace (and a trailing carriage return), a repeated key refused.
read_env_file() {
  local file=$1 line key value
  local -n target=$2
  [[ -r "$file" ]] || fail "environment file is missing or unreadable: $file"
  while IFS= read -r line || [[ -n "$line" ]]; do
    line=${line%$'\r'}
    [[ "$line" =~ ^[[:space:]]*(#|$) ]] && continue
    [[ "$line" == *=* ]] || fail "environment file has a malformed line: $file"
    key=${line%%=*}
    value=${line#*=}
    key=${key//[[:space:]]/}
    value=${value#"${value%%[![:space:]]*}"}
    value=${value%"${value##*[![:space:]]}"}
    [[ ! -v "target[$key]" ]] || fail "environment file repeats $key: $file"
    target["$key"]=$value
  done < "$file"
}

compare_catalogs() {
  perl -MJSON::PP -e '
    sub load { local $/; open my $h, "<", $_[0] or die "cannot read $_[0]\n"; my $c = decode_json(<$h>);
      return join("|", $c->{price_version_id} // "", $c->{effective_date} // "",
        map { "$_->{name}=$_->{micro_dollars_per_hour}" } sort { $a->{name} cmp $b->{name} } @{ $c->{prices} }); }
    exit(load($ARGV[0]) eq load($ARGV[1]) ? 0 : 1);' "$1" "$2"
}

# The portal's effective environment, composed the way its systemd unit composes it: Environment= and
# EnvironmentFile= lines in order (later wins), then the assignments after `/usr/bin/env` in ExecStart.
# DF_PORTAL_ROOT prefixes every absolute path the unit names (for tests).
load_portal_environment() {
  local unit=$1 line value entry key
  local -n result=$2
  local -a files=()
  local root=${DF_PORTAL_ROOT:-}
  [[ -r "$unit" ]] || fail "portal unit is missing or unreadable: $unit"
  while IFS= read -r line || [[ -n "$line" ]]; do
    line=${line%$'\r'}
    case "$line" in
      Environment=*)
        value=${line#Environment=}
        result["${value%%=*}"]=${value#*=}
        ;;
      EnvironmentFile=*)
        files+=("${line#EnvironmentFile=}")
        ;;
      WorkingDirectory=*)
        result[WorkingDirectory]=${line#WorkingDirectory=}
        ;;
      ExecStart=/usr/bin/env\ *)
        for entry in ${line#ExecStart=/usr/bin/env }; do
          [[ "$entry" =~ ^[A-Z][A-Z0-9_]*= ]] || break
          forced["${entry%%=*}"]=${entry#*=}
        done
        ;;
    esac
  done < "$unit"
  local file optional
  for file in "${files[@]}"; do
    optional=false
    if [[ $file == -* ]]; then optional=true; file=${file#-}; fi
    if [[ ! -r "$root$file" ]]; then
      [[ $optional == true ]] && continue
      fail "portal environment file is missing or unreadable: $file"
    fi
    declare -A loaded=()
    read_env_file "$root$file" loaded
    for key in "${!loaded[@]}"; do
      value=${loaded[$key]}
      if [[ "$value" =~ ^\"(.*)\"$ || "$value" =~ ^\'(.*)\'$ ]]; then value=${BASH_REMATCH[1]}; fi
      result["$key"]=$value
    done
    unset loaded
  done
  for key in "${!forced[@]}"; do
    result["$key"]=${forced[$key]}
  done
}

# Mirrors crates/df-hosted/src/checkout/settings.rs and paypal_settings.rs: prints none, test or live, or fails
# where the portal would refuse to start.
stripe_mode() {
  local -n env=$1
  local live=${env[DF_STRIPE_LIVE]:-} key=${env[DF_STRIPE_SECRET_KEY]:-} webhook=${env[DF_STRIPE_WEBHOOK_SECRET]:-}
  live=${live//[[:space:]]/}; key=${key//[[:space:]]/}; webhook=${webhook//[[:space:]]/}
  [[ -z $live || $live == true || $live == false ]] || fail 'DF_STRIPE_LIVE is invalid'
  if [[ -z $key && -z $webhook ]]; then printf 'none'; return; fi
  [[ -n $key && -n $webhook ]] || fail 'DF_STRIPE_SECRET_KEY and DF_STRIPE_WEBHOOK_SECRET must be set together'
  [[ $webhook == whsec_* ]] || fail 'DF_STRIPE_WEBHOOK_SECRET is invalid'
  if [[ $key == sk_test_* ]]; then printf 'test'; return; fi
  [[ $live == true && $key == sk_live_* ]] || fail 'DF_STRIPE_SECRET_KEY is invalid'
  printf 'live'
}

paypal_mode() {
  local -n env=$1
  local live=${env[DF_PAYPAL_LIVE]:-} mode=${env[DF_PAYPAL_ENV]:-} id=${env[DF_PAYPAL_CLIENT_ID]:-} secret=${env[DF_PAYPAL_CLIENT_SECRET]:-} webhook=${env[DF_PAYPAL_WEBHOOK_ID]:-}
  live=${live//[[:space:]]/}; mode=${mode//[[:space:]]/}; id=${id//[[:space:]]/}; secret=${secret//[[:space:]]/}; webhook=${webhook//[[:space:]]/}
  [[ -z $live || $live == true || $live == false ]] || fail 'DF_PAYPAL_LIVE is invalid'
  if [[ -z $mode && -z $id && -z $secret ]]; then
    [[ -z $webhook ]] || fail 'PayPal credentials are incomplete'
    printf 'none'
    return
  fi
  local result
  case "$mode" in
    ''|sandbox) result=test ;;
    live) [[ $live == true ]] || fail 'DF_PAYPAL_LIVE is invalid'; result=live ;;
    *) fail 'DF_PAYPAL_ENV is invalid' ;;
  esac
  [[ -n $id && -n $secret && -n $webhook ]] || fail 'PayPal credentials are incomplete'
  printf '%s' "$result"
}

check_portal() {
  local business_file=$1 unit=$2 site_catalog=$3
  declare -A business=() effective=() forced=()
  read_env_file "$business_file" business
  load_portal_environment "$unit" effective
  local profile=${effective[DF_PROFILE]:-}
  case "$profile" in development|demo|production) ;; *) fail 'the portal DF_PROFILE is missing or invalid' ;; esac
  local portal_accounts=${effective[DF_ACCOUNTS_OPEN]:-false}
  [[ $portal_accounts == true || $portal_accounts == false ]] || fail 'the portal DF_ACCOUNTS_OPEN must be true or false'
  [[ $profile != development ]] || portal_accounts=true
  local business_accounts=${business[DF_ACCOUNTS_OPEN]:-false}
  [[ $business_accounts == true || $business_accounts == false ]] || fail 'DF_ACCOUNTS_OPEN must be true or false'
  [[ $business_accounts == "$portal_accounts" ]] || fail 'the site DF_ACCOUNTS_OPEN differs from the portal DF_ACCOUNTS_OPEN'
  local stripe paypal
  stripe=$(stripe_mode effective)
  paypal=$(paypal_mode effective)
  if [[ $profile == production && ( $stripe == test || $paypal == test ) ]]; then fail 'the portal refuses test-mode checkout in production'; fi
  if [[ $stripe != none && $paypal != none && $stripe != "$paypal" ]]; then fail 'the portal refuses mixed test and live checkout'; fi
  local derived=false
  if [[ $stripe == live || $paypal == live ]]; then derived=true; fi
  if [[ -n ${business[DF_PURCHASES_OPEN]:-} && ${business[DF_PURCHASES_OPEN]} != "$derived" ]]; then
    fail "the site DF_PURCHASES_OPEN differs from the portal's live checkout ($derived)"
  fi
  [[ $derived == false || $business_accounts == true ]] || fail 'the portal has live checkout while accounts are closed'
  # The catalog the portal resolves: DF_CUSTOMER_PRICES, else customer-prices.json beside DF_PORTAL_CONFIG.
  local catalog=${effective[DF_CUSTOMER_PRICES]:-}
  if [[ -z $catalog ]]; then
    catalog=${effective[DF_PORTAL_CONFIG]:-content/portal.json}
    catalog=$(dirname -- "$catalog")/customer-prices.json
  fi
  [[ $catalog == /* ]] || catalog=${effective[WorkingDirectory]:-/}/$catalog
  compare_catalogs "${DF_PORTAL_ROOT:-}$catalog" "$site_catalog" || fail "the site price catalog differs from the portal's ($catalog): version, date or amounts"
  printf 'DF_PURCHASES_OPEN=%s\n' "$derived"
}

case "${1:-}" in
  --get)
    [[ $# -eq 3 ]] || fail 'usage: render-site.sh --get <env-file> <KEY>'
    declare -A read_values=()
    read_env_file "$2" read_values
    printf '%s\n' "${read_values[$3]-}"
    exit 0
    ;;
  --compare-prices)
    [[ $# -eq 3 ]] || fail 'usage: render-site.sh --compare-prices <portal-catalog> <site-catalog>'
    compare_catalogs "$2" "$3" || fail 'the site price catalog differs from the portal price catalog'
    exit 0
    ;;
  --check-portal)
    [[ $# -eq 4 ]] || fail 'usage: render-site.sh --check-portal <business.env> <portal.service> <site-catalog>'
    check_portal "$2" "$3" "$4"
    exit 0
    ;;
esac

[[ $# -ge 1 && $# -le 2 ]] || fail 'usage: render-site.sh <site-directory> [business-env-file]'
site_dir=$1
env_file=${2:-/etc/dungeonflux/business.env}
[[ -d "$site_dir" ]] || fail 'site directory does not exist'

declare -A parsed=() values=()
read_env_file "$env_file" parsed
for key in "${!parsed[@]}"; do
  [[ "$key" =~ ^DF_(LEGAL_ENTITY_NAME|LEGAL_ENTITY_KIND(_ES|_DE|_FR)?|TRADING_NAME|SUPPORT_EMAIL|BILLING_EMAIL|PRIVACY_EMAIL|SECURITY_EMAIL|STATEMENT_DESCRIPTOR|SELLER_PUBLISHED|PILOT_OPEN|ACCOUNTS_OPEN|PURCHASES_OPEN)$ ]] && values["$key"]=${parsed[$key]}
done

for key in DF_LEGAL_ENTITY_NAME DF_LEGAL_ENTITY_KIND DF_TRADING_NAME DF_SUPPORT_EMAIL DF_BILLING_EMAIL DF_PRIVACY_EMAIL DF_SECURITY_EMAIL DF_STATEMENT_DESCRIPTOR DF_SELLER_PUBLISHED; do
  [[ -n ${values[$key]-} ]] || fail "$key is missing"
done
[[ ${values[DF_SELLER_PUBLISHED]} == true || ${values[DF_SELLER_PUBLISHED]} == false ]] || fail 'DF_SELLER_PUBLISHED must be true or false'
pilot_open=${DF_PILOT_OPEN:-${values[DF_PILOT_OPEN]:-false}}
[[ $pilot_open == true || $pilot_open == false ]] || fail 'DF_PILOT_OPEN must be true or false'
accounts_open=${DF_ACCOUNTS_OPEN:-${values[DF_ACCOUNTS_OPEN]:-false}}
[[ $accounts_open == true || $accounts_open == false ]] || fail 'DF_ACCOUNTS_OPEN must be true or false'
purchases_open=${DF_PURCHASES_OPEN:-${values[DF_PURCHASES_OPEN]:-false}}
[[ $purchases_open == true || $purchases_open == false ]] || fail 'DF_PURCHASES_OPEN must be true or false'
[[ $purchases_open == false || $accounts_open == true ]] || fail 'DF_PURCHASES_OPEN=true requires DF_ACCOUNTS_OPEN=true'
[[ ${#values[DF_STATEMENT_DESCRIPTOR]} -ge 5 && ${#values[DF_STATEMENT_DESCRIPTOR]} -le 22 ]] || fail 'DF_STATEMENT_DESCRIPTOR must be 5-22 characters'
[[ ${values[DF_STATEMENT_DESCRIPTOR]} =~ ^[A-Z0-9\ -]+$ ]] || fail 'DF_STATEMENT_DESCRIPTOR has invalid characters'
email_pattern='^[^[:space:]<>@]+@[^[:space:]<>@]+\.[^[:space:]<>@]+$'
for key in DF_SUPPORT_EMAIL DF_BILLING_EMAIL DF_PRIVACY_EMAIL DF_SECURITY_EMAIL; do
  [[ ${values[$key]} =~ $email_pattern ]] || fail "$key is invalid"
done
for key in DF_LEGAL_ENTITY_NAME DF_LEGAL_ENTITY_KIND DF_TRADING_NAME; do
  [[ ${values[$key]} != *$'\n'* && ${values[$key]} != *$'\r'* && -n ${values[$key]//[[:space:]]/} ]] || fail "$key is invalid"
done
for key in DF_LEGAL_ENTITY_KIND_ES DF_LEGAL_ENTITY_KIND_DE DF_LEGAL_ENTITY_KIND_FR; do
  if [[ -v "values[$key]" ]]; then
    [[ ${values[$key]} != *$'\n'* && ${values[$key]} != *$'\r'* && -n ${values[$key]//[[:space:]]/} ]] || fail "$key is invalid"
  fi
done

# Render-time configuration. The price catalog is the hosted contract (DF_CUSTOMER_PRICES, the file the portal
# publishes at start-up); the site assets file maps asset ids to published paths and names the font entry
# (DF_SITE_ASSETS). Both default to the repository's copies; the deploy uploads and names them explicitly.
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
prices_file=${DF_CUSTOMER_PRICES:-$script_dir/../../content/customer-prices.json}
assets_file=${DF_SITE_ASSETS:-$script_dir/../../content/site-assets.json}
[[ -r $prices_file ]] || fail 'the customer price catalog (DF_CUSTOMER_PRICES) is missing or unreadable'
[[ -r $assets_file ]] || fail 'the site assets file (DF_SITE_ASSETS) is missing or unreadable'
export DF_PRICES_JSON=$prices_file DF_ASSETS_JSON=$assets_file

# Purchases open means an approved, effective price version: the assets file records the version the owner
# approved (approved_price_version) and it must be the catalog's version, whose effective date has arrived.
if [[ $purchases_open == true ]]; then
  perl -MJSON::PP -e '
    sub load { local $/; open my $h, "<", $_[0] or die "cannot read $_[0]\n"; return decode_json(<$h>); }
    my ($catalog, $site, $today) = (load($ARGV[0]), load($ARGV[1]), $ARGV[2]);
    my $approved = $site->{approved_price_version} // "";
    $approved ne "" and $approved eq $catalog->{price_version_id} or die "the catalog price version is not the approved one\n";
    ($catalog->{effective_date} // "9999-12-31") le $today or die "the catalog price version is not effective yet\n";' \
    "$prices_file" "$assets_file" "$(date -u +%F)" || fail 'DF_PURCHASES_OPEN=true needs an approved, effective price version'
fi

# Per page: amounts (data-df-money="Pace*n/d") come from the catalog by pace id, exactly; pictures
# (data-df-asset) and the font links (data-df-font) come from the assets file by id; the default support
# address is replaced by the configured one. Anything unknown or inexact stops the render.
read -r -d '' config_script <<'PERL' || true
use strict; use warnings; use JSON::PP;
sub slurp { local $/; open my $h, '<', $_[0] or die "cannot read $_[0]\n"; return <$h>; }
my $site_dir = $ENV{DF_SITE_DIR};
my $purchase = $ENV{DF_PURCHASE_STATE};
my $lang = '';
my $catalog = decode_json(slurp($ENV{DF_PRICES_JSON}));
my %micro = map { $_->{name} => $_->{micro_dollars_per_hour} } @{ $catalog->{prices} };
my $site = decode_json(slurp($ENV{DF_ASSETS_JSON}));
sub money {
  my ($expr) = @_;
  $expr =~ m{^(\w+)(?:\*(\d+))?(?:/(\d+))?$} or die "bad amount expression $expr\n";
  my ($id, $mul, $div) = ($1, $2 // 1, $3 // 1);
  defined $micro{$id} or die "pace $id is not in the price catalog\n";
  my $m = $micro{$id} * $mul;
  $m % $div == 0 or die "amount $expr is not a whole number of micro-dollars\n";
  $m /= $div;
  my $text;
  if ($m % 1000000 == 0) { $text = $m / 1000000; }
  elsif ($m % 10000 == 0) { $text = sprintf('%.2f', $m / 1000000); }
  else { die "amount $expr is not a whole number of cents\n"; }
  $text =~ s/\./,/ if $lang ne '';
  return $text;
}
local $/;
for my $file (@ARGV) {
$lang = $file =~ m{^\Q$site_dir\E/(de|es|fr)/} ? $1 : '';
open my $in, '<', $file or die "cannot read $file\n";
$_ = <$in>;
close $in;
if ($file =~ /\.webmanifest$/) {
  my $manifest = decode_json($_);
  for my $icon (@{ $manifest->{icons} // [] }) {
    my ($stem) = $icon->{src} =~ m{([^/]+)\.[a-z]+$} or die "icon $icon->{src} has no name\n";
    $icon->{src} = $site->{assets}{$stem} // die "icon $stem is not in the site assets file\n";
  }
  open my $mout, '>', $file or die "cannot write $file\n";
  print {$mout} JSON::PP->new->canonical->pretty->encode($manifest);
  close $mout;
  next;
}
s{<(p|li|div) data-df="purchase-copy" data-df-state="\Q$purchase\E"(?: hidden)?>(.*?)</\1>}{<$1>$2</$1>}gs;
s{<(p|li|div) data-df="purchase-copy" data-df-state="(?:open|closed)"(?: hidden)?>(.*?)</\1>}{}gs;
s{<span data-df="purchase-copy" data-df-state="\Q$purchase\E"(?: hidden)?>(.*?)</span>}{$1}gs;
s{<span data-df="purchase-copy" data-df-state="(?:open|closed)"(?: hidden)?>(.*?)</span>}{}gs;
s{<(p|td|span)\b([^>]*?)\sdata-df-money="([^"]+)"([^>]*)>(.*?)</\1>}{
  my ($tag, $before, $expr, $after, $content) = ($1, $2, $3, $4, $5);
  my $value = money($expr);
  $content =~ s/\d+(?:[.,]\d+)?/$value/ or die "no amount to replace in $expr\n";
  "<$tag$before$after>$content</$tag>";
}gse;
s{<(img|link|meta)\b([^>]*?)\sdata-df-asset="([^"]+)"([^>]*)>}{
  my ($name, $before, $id, $after) = ($1, $2, $3, $4);
  my $path = $site->{assets}{$id} // die "asset $id is not in the site assets file\n";
  my $attribute = $name eq 'img' ? 'src' : $name eq 'link' ? 'href' : 'content';
  my $tag = "<$name$before$after>";
  $tag =~ s{\s$attribute="([^"]*)"}{ ' ' . $attribute . '="' . ($1 =~ m{^https?://} ? ($site->{origin} // die "no origin in the site assets file\n") . $path : $path) . '"' }e
    or die "asset $id has no $attribute\n";
  $tag;
}gse;
s{<span data-df-catalog="(\w+)">[^<]*</span>}{ $catalog->{$1} // die "the catalog has no $1\n" }ge;
s{("logo":\s*")[^"]*(")}{ $1 . ($site->{origin} // die "no origin in the site assets file\n") . ($site->{assets}{'icon-512'} // die "asset icon-512 is not in the site assets file\n") . $2 }ge;
my $first = 1;
s{<link\b[^>]*data-df-font="preconnect"[^>]*>\n?}{
  my $out = '';
  if ($first) { $first = 0; $out = join('', map { '<link rel="preconnect" href="' . $_->{href} . '"' . ($_->{crossorigin} ? ' crossorigin' : '') . ">\n" } @{ $site->{fonts}{preconnect} // [] }); }
  $out;
}gse;
s{<link\b[^>]*data-df-font="stylesheet"[^>]*>}{
  my $href = $site->{fonts}{stylesheet} // '';
  $href ne '' ? qq{<link href="$href" rel="stylesheet">} : '';
}gse;
s/support\@dungeonfluxdnd\.com/$ENV{DF_SUPPORT_HTML}/g;
die "unresolved configuration marker in $file\n" if /data-df-(?:money|asset|font|catalog)=/;
open my $out, '>', $file or die "cannot write $file\n";
print {$out} $_;
close $out;
}
PERL

html_escape() {
  local value=$1
  value=${value//&/\&amp;}
  value=${value//</\&lt;}
  value=${value//>/\&gt;}
  value=${value//\"/\&quot;}
  printf '%s' "$value"
}

# Open accounts: the localized coming-soon stubs are not part of the site; the links go to the app itself.
if [[ $accounts_open == true ]]; then
  rm -rf "$site_dir/de/app" "$site_dir/es/app" "$site_dir/fr/app"
fi

while IFS= read -r -d '' file; do
  if [[ $pilot_open == true ]]; then
    export DF_PILOT_STATE=open
  else
    export DF_PILOT_STATE=closed
  fi
  perl -0pi -e 's{<span data-df="pilot-copy" data-df-state="\Q$ENV{DF_PILOT_STATE}\E"(?: hidden)?>(.*?)</span>}{$1}gs; s{<span data-df="pilot-copy" data-df-state="(?:open|closed)"(?: hidden)?>(.*?)</span>}{}gs' "$file"
  if [[ $accounts_open == true ]]; then
    export DF_ACCOUNTS_STATE=open
  else
    export DF_ACCOUNTS_STATE=closed
  fi
  perl -0pi -e 's{<span data-df="accounts-cta" data-df-state="\Q$ENV{DF_ACCOUNTS_STATE}\E"([^>]*)>(.*?)</span>}{$ENV{DF_ACCOUNTS_STATE} eq "closed" ? "<span$1>$2</span>" : $2}gse; s{<span data-df="accounts-cta" data-df-state="(?:open|closed)"[^>]*>(.*?)</span>}{}gs; s{<p class="account-follow" data-df="accounts-follow" data-df-state="(?:open|closed)"(?: hidden)?>(.*?)</p>}{$ENV{DF_ACCOUNTS_STATE} eq "closed" ? $1 : ""}gse' "$file"
  case "$file" in
    "$site_dir"/de/*) sentence='wird betrieben von'; kind_key=DF_LEGAL_ENTITY_KIND_DE ;;
    "$site_dir"/es/*) sentence='es operado por'; kind_key=DF_LEGAL_ENTITY_KIND_ES ;;
    "$site_dir"/fr/*) sentence='est exploité par'; kind_key=DF_LEGAL_ENTITY_KIND_FR ;;
    *) sentence='is operated by'; kind_key= ;;
  esac
  kind=${values[DF_LEGAL_ENTITY_KIND]}
  if [[ -n $kind_key && -v "values[$kind_key]" ]]; then
    kind=${values[$kind_key]}
  fi
  export DF_ENTITY_HTML DF_KIND_HTML
  DF_ENTITY_HTML=$(html_escape "${values[DF_LEGAL_ENTITY_NAME]}")
  DF_KIND_HTML=$(html_escape "$kind")
  if [[ ${values[DF_SELLER_PUBLISHED]} == true ]]; then
    export DF_SELLER_LINE="$(html_escape "${values[DF_TRADING_NAME]}") $sentence $DF_ENTITY_HTML$(html_escape ', ')$DF_KIND_HTML."
    perl -0pi -e 's{<p class="seller-line" data-df="seller-line" hidden></p>}{<p class="seller-line" data-df="seller-line">$ENV{DF_SELLER_LINE}</p>}g; s{<span data-df="entity-copy" data-df-state="unnamed"(?: hidden)?>(.*?)</span>}{}gs; s{<span data-df="entity-copy" data-df-state="named"(?: hidden)?>(.*?)</span>}{$1}gs; s/\{\{entity\}\}/$ENV{DF_ENTITY_HTML}/g; s/\{\{kind\}\}/$ENV{DF_KIND_HTML}/g' "$file"
  else
    perl -0pi -e 's{<p class="seller-line" data-df="seller-line"(?: hidden)?>(.*?)</p>}{<p class="seller-line" data-df="seller-line" hidden></p>}gs; s{<span data-df="entity-copy" data-df-state="named"(?: hidden)?>(.*?)</span>}{}gs; s{<span data-df="entity-copy" data-df-state="unnamed"(?: hidden)?>(.*?)</span>}{$1}gs' "$file"
  fi
done < <(find "$site_dir" -type f -name '*.html' -print0)

if [[ $purchases_open == true ]]; then
  export DF_PURCHASE_STATE=open
else
  export DF_PURCHASE_STATE=closed
fi
DF_SUPPORT_HTML=$(html_escape "${values[DF_SUPPORT_EMAIL]}")
export DF_SUPPORT_HTML DF_SITE_DIR="${site_dir%/}"
find "$site_dir" -type f \( -name '*.html' -o -name '*.webmanifest' \) -print0 | xargs -0 perl -e "$config_script" || fail 'cannot render the configuration into the site'
# Every path the assets file names must exist in the published tree.
while IFS= read -r asset_path; do
  [[ -e "$site_dir$asset_path" ]] || fail "the site assets file names a missing file: $asset_path"
done < <(perl -MJSON::PP -e 'local $/; open my $h, "<", $ARGV[0] or die; print "$_\n" for sort values %{ decode_json(<$h>)->{assets} };' "$assets_file")

mkdir -p "$site_dir/.well-known"
printf 'Contact: mailto:%s\n' "${values[DF_SECURITY_EMAIL]}" > "$site_dir/.well-known/security.txt"
