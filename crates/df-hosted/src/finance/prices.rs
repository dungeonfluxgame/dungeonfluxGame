//! Customer price catalog parsing, summary reading, and publishing into finance.

use df_commerce::ledger::CurrencyTag;
use df_portal::app_api::ports::{PortError, PortResult};

use super::port::host_funding_error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub(super) enum CustomerPace {
    Story,
    Immersive,
    Cinematic,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CustomerPrice {
    pub(super) name: CustomerPace,
    pub(super) micro_dollars_per_hour: u64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CustomerPrices {
    price_version_id: String,
    effective_date: String,
    /// Whether the owner has approved this price version. Until it is true the version is
    /// published as a proposed pilot and the portal offers no payment method (see
    /// `customer_prices_summary`).
    #[serde(default)]
    pub(super) approved: bool,
    pub(super) prices: [CustomerPrice; 3],
}

/// What the portal reads from the customer price file: the version, its effective date and its
/// approval.
pub(crate) struct CatalogSummary {
    pub(crate) price_version_id: String,
    pub(crate) effective_date: String,
    pub(crate) approved: bool,
}

/// Reads the customer price file at `path` (the caller's, from `Config::customer_prices`) and
/// returns its version, date and approval, or `PortError::Unavailable` when it is unreadable or
/// invalid.
pub(crate) fn customer_prices_summary(path: &std::path::Path) -> PortResult<CatalogSummary> {
    let bytes = std::fs::read(path).map_err(|_| PortError::Unavailable)?;
    let prices = CustomerPrices::parse(&bytes)?;
    Ok(CatalogSummary {
        price_version_id: prices.price_version_id,
        effective_date: prices.effective_date,
        approved: prices.approved,
    })
}

impl CustomerPrices {
    pub(super) fn parse(bytes: &[u8]) -> PortResult<Self> {
        let prices: Self = serde_json::from_slice(bytes).map_err(|_| PortError::Unavailable)?;
        let date = prices.effective_date.as_bytes();
        if date.len() != 10
            || date.iter().enumerate().any(|(index, byte)| {
                if index == 4 || index == 7 {
                    *byte != b'-'
                } else {
                    !byte.is_ascii_digit()
                }
            })
        {
            return Err(PortError::Unavailable);
        }
        for name in [
            CustomerPace::Story,
            CustomerPace::Immersive,
            CustomerPace::Cinematic,
        ] {
            if prices
                .prices
                .iter()
                .filter(|price| price.name == name)
                .count()
                != 1
            {
                return Err(PortError::Unavailable);
            }
        }
        Ok(prices)
    }

    fn amount(&self, name: CustomerPace) -> PortResult<u64> {
        self.prices
            .iter()
            .find(|price| price.name == name)
            .map(|price| price.micro_dollars_per_hour)
            .ok_or(PortError::Unavailable)
    }
}

/// Where the customer price file is read from when no configuration says otherwise.
#[cfg(test)]
pub(crate) const DEFAULT_CUSTOMER_PRICES: &str = "content/customer-prices.json";

/// Publishes the customer price version in the file at `path` (found by configuration, beside the
/// portal config, never by a path written in the code that deploys it).
///
/// `path` is the caller's: this reads the file (on a blocking thread) and never chooses a location.
/// Callers pass `Config::customer_prices`: hosted startup (`runtime.rs`) and
/// `database::migrate_with_prices`. An unreadable file is `PortError::Unavailable`; a parse or
/// publish failure returns that step's port error.
pub(crate) async fn publish_customer_prices(
    client: &mut tokio_postgres::Client,
    path: &std::path::Path,
) -> PortResult<()> {
    let path = path.to_owned();
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(|_| PortError::Unavailable)?
        .map_err(|_| PortError::Unavailable)?;
    let config = CustomerPrices::parse(&bytes)?;
    let version_id = df_commerce::finance_ids::PriceVersionId::from_hex(&config.price_version_id)
        .ok_or(PortError::Unavailable)?;
    let effective: i64 = client
        .query_one(
            "SELECT (extract(epoch FROM ($1::text::date::timestamp AT TIME ZONE 'UTC')) \
             * 1000)::bigint",
            &[&config.effective_date],
        )
        .await
        .map_err(|_| PortError::Unavailable)?
        .try_get(0)
        .map_err(|_| PortError::Unavailable)?;
    let version = df_commerce::price_schedule::PriceVersion {
        id: version_id,
        label: format!("customer-{}", config.effective_date),
        currency: CurrencyTag::USD,
        platform_rate_micro_dollars_per_hour: 0,
        markup_numerator: 1,
        markup_denominator: 1,
        tariff: Vec::new(),
        proposed_pilot: !config.approved,
    };
    df_finance::host_funding::publish_host_price_version(
        client,
        &version,
        df_finance::host_funding::HostPrices {
            story_micro_dollars: config.amount(CustomerPace::Story)?,
            immersive_micro_dollars: config.amount(CustomerPace::Immersive)?,
            cinematic_micro_dollars: config.amount(CustomerPace::Cinematic)?,
        },
        effective,
    )
    .await
    .map_err(host_funding_error)?;
    df_observe::record_audit_line(
        "hosted.customer_prices_published",
        format!(
            "SPEND customer_prices_published version={} effective_date={}",
            config.price_version_id, config.effective_date,
        ),
    );
    Ok(())
}
