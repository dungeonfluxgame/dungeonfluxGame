#!/usr/bin/env bash
# Renders the public site's configuration into an allowlisted tree (see build-site.sh). Besides the render it
# has three read-only modes that share its parser, so the deploy's comparisons and the render never disagree:
#   render-site.sh --get <env-file> <KEY>
#   render-site.sh --compare-prices <portal-catalog> <site-catalog>
#   render-site.sh --check-portal <business.env> <portal-readiness.json> <site-catalog>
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
      return join("|", $c->{price_version_id} // "", $c->{effective_date} // "", $c->{approved} ? "approved" : "proposed",
        map { "$_->{name}=$_->{micro_dollars_per_hour}" } sort { $a->{name} cmp $b->{name} } @{ $c->{prices} }); }
    exit(load($ARGV[0]) eq load($ARGV[1]) ? 0 : 1);' "$1" "$2"
}

# Compares the site with the portal's own answer: the JSON that `df-portal-hosted --check-config` prints (its
# environment validated by the portal, the checkout it would offer, the catalog file it resolves, and the
# effective published price version in the database). Nothing about the portal's configuration is
# re-derived here.
check_portal() {
  local business_file=$1 readiness=$2 site_catalog=$3
  declare -A business=() portal=()
  read_env_file "$business_file" business
  local key value
  while IFS='=' read -r key value; do portal["$key"]=$value; done < <(perl -MJSON::PP -e '
    local $/; open my $h, "<", $ARGV[0] or die "cannot read the portal readiness $ARGV[0]\n";
    my $r = decode_json(<$h>);
    for my $k (qw(accounts_open purchases_open prices_approved price_version_id price_catalog published_price_version_id published_proposed_pilot)) {
      my $v = $r->{$k}; $v = JSON::PP::is_bool($v) ? ($v ? "true" : "false") : (defined $v ? $v : "");
      print "$k=$v\n";
    }' "$readiness")
  local business_accounts=${business[DF_ACCOUNTS_OPEN]:-false}
  [[ $business_accounts == true || $business_accounts == false ]] || fail 'DF_ACCOUNTS_OPEN must be true or false'
  [[ $business_accounts == "${portal[accounts_open]}" ]] || fail 'the site DF_ACCOUNTS_OPEN differs from the portal'"'"'s accounts_open'
  if [[ -n ${business[DF_PURCHASES_OPEN]:-} && ${business[DF_PURCHASES_OPEN]} != "${portal[purchases_open]}" ]]; then
    fail "the site DF_PURCHASES_OPEN differs from the portal's purchases_open (${portal[purchases_open]})"
  fi
  # The portal's catalog file, and the effective published version in its database, must be the site's catalog.
  compare_catalogs "${DF_PORTAL_ROOT:-}${portal[price_catalog]}" "$site_catalog" \
    || fail "the site price catalog differs from the portal's (${portal[price_catalog]}): version, date, approval or amounts"
  local site_version site_approved
  site_version=$(perl -MJSON::PP -e 'local $/; open my $h, "<", $ARGV[0] or die; my $c = decode_json(<$h>); print $c->{price_version_id}' "$site_catalog")
  site_approved=$(perl -MJSON::PP -e 'local $/; open my $h, "<", $ARGV[0] or die; my $c = decode_json(<$h>); print $c->{approved} ? "true" : "false"' "$site_catalog")
  [[ ${portal[published_price_version_id]} == "$site_version" ]] \
    || fail 'the effective published price version in the portal database differs from the site catalog'
  if [[ $site_approved == true && ${portal[published_proposed_pilot]} != false ]] || [[ $site_approved == false && ${portal[published_proposed_pilot]} != true ]]; then
    fail 'the published price version approval in the portal database differs from the site catalog'
  fi
  printf 'DF_PURCHASES_OPEN=%s\n' "${portal[purchases_open]}"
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
    [[ $# -eq 4 ]] || fail 'usage: render-site.sh --check-portal <business.env> <portal-readiness.json> <site-catalog>'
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

# Purchases open means an approved, effective price version: the catalog the portal loads says so itself
# (approved) and its effective date has arrived. The portal withholds payment methods until it does.
if [[ $purchases_open == true ]]; then
  perl -MJSON::PP -e '
    local $/; open my $h, "<", $ARGV[0] or die "cannot read $ARGV[0]\n"; my $catalog = decode_json(<$h>);
    $catalog->{approved} or die "the catalog price version is not approved\n";
    ($catalog->{effective_date} // "9999-12-31") le $ARGV[1] or die "the catalog price version is not effective yet\n";' \
    "$prices_file" "$(date -u +%F)" || fail 'DF_PURCHASES_OPEN=true needs an approved, effective price version'
fi

# Per page: amounts (data-df-money="Pace*n/d") come from the catalog by pace id, exactly; pictures
# (data-df-asset) and the font links (data-df-font) come from the assets file by id; the default support
# address is replaced by the configured one. Anything unknown or inexact stops the render.
read -r -d '' config_script <<'PERL' || true
use strict; use warnings; use JSON::PP;
sub slurp { local $/; open my $h, '<', $_[0] or die "cannot read $_[0]\n"; return <$h>; }
my $site_dir = $ENV{DF_SITE_DIR};
my $purchase = $ENV{DF_PURCHASE_STATE};
my $approval = 'unapproved';
my $lang = '';
my $catalog = decode_json(slurp($ENV{DF_PRICES_JSON}));
$approval = $catalog->{approved} ? 'approved' : 'unapproved';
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
s{<(p|li|div) data-df="approval-copy" data-df-state="\Q$approval\E"(?: hidden)?>(.*?)</\1>}{<$1>$2</$1>}gs;
s{<(p|li|div) data-df="approval-copy" data-df-state="(?:approved|unapproved)"(?: hidden)?>(.*?)</\1>}{}gs;
s{<span data-df="approval-copy" data-df-state="\Q$approval\E"(?: hidden)?>(.*?)</span>}{$1}gs;
s{<span data-df="approval-copy" data-df-state="(?:approved|unapproved)"(?: hidden)?>(.*?)</span>}{}gs;
s{<(title|script) data-df="approval-copy" data-df-state="\Q$approval\E"(?: hidden)?([^>]*)>(.*?)</\1>}{<$1$2>$3</$1>}gs;
s{<(?:title|script) data-df="approval-copy" data-df-state="(?:approved|unapproved)"(?: hidden)?[^>]*>.*?</(?:title|script)>\n?}{}gs;
s{<meta data-df="approval-copy" data-df-state="\Q$approval\E"(?: hidden)?([^>]*)>}{<meta$1>}gs;
s{<meta data-df="approval-copy" data-df-state="(?:approved|unapproved)"(?: hidden)?[^>]*>\n?}{}gs;
s{<(title|script) data-df="purchase-copy" data-df-state="\Q$purchase\E"(?: hidden)?([^>]*)>(.*?)</\1>}{<$1$2>$3</$1>}gs;
s{<(?:title|script) data-df="purchase-copy" data-df-state="(?:open|closed)"(?: hidden)?[^>]*>.*?</(?:title|script)>\n?}{}gs;
s{<meta data-df="purchase-copy" data-df-state="\Q$purchase\E"(?: hidden)?([^>]*)>}{<meta$1>}gs;
s{<meta data-df="purchase-copy" data-df-state="(?:open|closed)"(?: hidden)?[^>]*>\n?}{}gs;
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
s{<img\b([^>]*?)\sdata-df-srcset="([^"]+)"([^>]*)>}{
  my ($before, $list, $after) = ($1, $2, $3);
  my $set = join(", ", map { my ($id, $width) = split(/ /, $_, 2); ($site->{assets}{$id} // die "asset $id is not in the site assets file\n") . " $width" } split(/, */, $list));
  my $tag = "<img$before$after>";
  $tag =~ s{\ssrcset="[^"]*"}{ srcset="$set"} or die "no srcset to replace\n";
  $tag;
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
s/support\@dungeonflux(?:dnd)?\.com/$ENV{DF_SUPPORT_HTML}/g;
die "unresolved configuration marker in $file\n" if /data-df-(?:money|asset|srcset|font|catalog)=/;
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
done < <(perl -MJSON::PP -e 'local $/; open my $h, "<", $ARGV[0] or die; my $site = decode_json(<$h>); my $css = $site->{fonts}{stylesheet} // ""; print "$_\n" for sort(values %{ $site->{assets} }), ($css =~ m{^/} ? $css : ());' "$assets_file")

mkdir -p "$site_dir/.well-known"
printf 'Contact: mailto:%s\n' "${values[DF_SECURITY_EMAIL]}" > "$site_dir/.well-known/security.txt"
