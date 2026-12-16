use super::port::cancel_lobby_error;
use super::prices::{CustomerPace, CustomerPrices};

fn published_prices(page: &str) -> Vec<(CustomerPace, u64)> {
    page.split("class=\"pace-item\"")
        .skip(1)
        .map(|block| {
            let block = block.split("</div>").next().unwrap();
            let field = |class: &str| {
                block
                    .split(&format!("class=\"{class}\">"))
                    .nth(1)
                    .unwrap()
                    .split("</p>")
                    .next()
                    .unwrap()
            };
            let name = serde_json::from_value(serde_json::json!(field("pace-name"))).unwrap();
            let dollars: u64 = field("sum-big").strip_prefix('$').unwrap().parse().unwrap();
            assert_eq!(field("pace-per"), "per table-hour, at most");
            (name, dollars.checked_mul(1_000_000).unwrap())
        })
        .collect()
}

#[test]
fn fundingwire_cancel_refuses_a_non_host_and_keeps_other_outcomes() {
    use df_finance::host_funding::Error;
    use df_portal::app_api::ports::PortError;
    // Not the host, or not a lobby, is a refusal, as it was when the session was cancelled
    // first; every other outcome keeps the host-funding mapping.
    assert!(matches!(
        cancel_lobby_error(Error::NotHost),
        PortError::Forbidden
    ));
    assert!(matches!(
        cancel_lobby_error(Error::Closed),
        PortError::Refused(df_account_app::wire::Refusal::TableAlreadyOpen)
    ));
    assert!(matches!(
        cancel_lobby_error(Error::NotInLobby),
        PortError::Refused(df_account_app::wire::Refusal::TableRunning)
    ));
}

#[test]
fn fundingwire_customer_config_matches_the_three_published_pace_blocks() {
    let config =
        CustomerPrices::parse(include_bytes!("../../../../content/customer-prices.json")).unwrap();
    let page = include_str!("../../../../docs/pricing/index.html");
    let published = published_prices(page);
    assert_eq!(published.len(), 3);
    for price in &config.prices {
        assert_eq!(
            published
                .iter()
                .filter(|(name, _)| *name == price.name)
                .count(),
            1
        );
        assert_eq!(
            published
                .iter()
                .find(|(name, _)| *name == price.name)
                .unwrap()
                .1,
            price.micro_dollars_per_hour
        );
    }
}

#[test]
fn fundingwire_customer_config_rejects_duplicate_missing_and_unknown_prices() {
    let bytes = include_str!("../../../../content/customer-prices.json");
    assert!(CustomerPrices::parse(bytes.replace("Cinematic", "Story").as_bytes()).is_err());
    assert!(CustomerPrices::parse(bytes.replace("Cinematic", "Custom").as_bytes()).is_err());
}

#[test]
fn customer_prices_are_unapproved_unless_the_catalog_says_approved() {
    let bytes = include_str!("../../../../content/customer-prices.json");
    assert!(!CustomerPrices::parse(bytes.as_bytes()).unwrap().approved);
    let approved = bytes.replacen("\"approved\": false", "\"approved\": true", 1);
    assert!(CustomerPrices::parse(approved.as_bytes()).unwrap().approved);
    let unmarked = bytes.replacen("\"approved\": false,", "", 1);
    assert!(!CustomerPrices::parse(unmarked.as_bytes()).unwrap().approved);
}

#[test]
fn the_email_grant_key_is_hmac_sha256_of_the_normalized_address() {
    let key = df_customer::EmailGrantKey::new([0x33; 32]);
    assert_eq!(
        df_commerce::finance_ids::hex(&key.digest("robin@example.test")),
        "38ca89bd0e9092d002de54e0f1320b0565ea6c111f2f0f7d071b21f77222d61b"
    );
    assert_ne!(
        key.digest("robin@example.test"),
        df_customer::EmailGrantKey::new([0x34; 32]).digest("robin@example.test")
    );
}
