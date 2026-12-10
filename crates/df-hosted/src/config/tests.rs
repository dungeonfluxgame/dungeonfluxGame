use std::collections::HashMap;

use super::*;

fn environment() -> HashMap<String, String> {
    let mut values: HashMap<String, String> = [
        ("DF_PROFILE", "development"),
        ("DF_GAMEPLAY_PUBLIC_URL", "http://127.0.0.1:8099"),
        (
            "DF_PORTAL_DATABASE_URL",
            "host=127.0.0.1 port=55911 user=postgres dbname=hostedstack_config",
        ),
        ("DF_GAMEPLAY_DATABASE_TLS", "loopback-plaintext"),
        ("DF_PORTAL_BUNDLE_DIR", "artifacts/build/account-app-web"),
        (
            "DF_TRIAL_EMAIL_HMAC_KEY",
            "3333333333333333333333333333333333333333333333333333333333333333",
        ),
        (
            "DF_CAMPAIGN_IP_KEY",
            "1111111111111111111111111111111111111111111111111111111111111111",
        ),
        (
            "DF_CAMPAIGN_CODE_KEY",
            "2222222222222222222222222222222222222222222222222222222222222222",
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect();
    values.insert(
        "DF_TELEMETRY_DIR".to_owned(),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("telemetry-fixture-config-only")
            .display()
            .to_string(),
    );
    values
}

fn parse(values: &HashMap<String, String>) -> Result<Config, ConfigError> {
    Config::parse(|key| values.get(key).cloned())
}

#[test]
fn development_defaults_to_local_identity_and_outbox() {
    let parsed = parse(&environment()).expect("development config");
    assert!(matches!(parsed.identity, Identity::Local));
    assert!(matches!(parsed.mail, Mail::Outbox(_)));
}

#[test]
fn demo_refuses_missing_real_mail_and_partial_workos_settings() {
    let mut values = environment();
    values.insert("DF_PROFILE".to_owned(), "demo".to_owned());
    values.insert(
        "DF_GAMEPLAY_PUBLIC_URL".to_owned(),
        "https://dungeonfluxdnd.com".to_owned(),
    );
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Missing(
            "DF_WORKOS_CLIENT_ID/DF_WORKOS_API_KEY"
        ))
    ));
    values.insert(
        "DF_WORKOS_CLIENT_ID".to_owned(),
        "client_test_fixture".to_owned(),
    );
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid(
            "DF_WORKOS_CLIENT_ID/DF_WORKOS_API_KEY"
        ))
    ));
    values.insert("DF_WORKOS_API_KEY".to_owned(), "fixture-only".to_owned());
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Missing("DF_RESEND_API_KEY"))
    ));
}

#[test]
fn nondevelopment_profiles_refuse_fake_ports_and_development_controls() {
    for profile in ["demo", "production"] {
        for name in [
            "DF_PORTAL_FAKE_PORTS",
            "DF_PORTAL_FAKE_CHECKOUT",
            "DF_DEV_ACCOUNTS",
            "DF_GAMEPLAY_DEV_CONTROL",
            "DF_PORTAL_OUTBOX",
        ] {
            let mut values = environment();
            values.insert("DF_PROFILE".to_owned(), profile.to_owned());
            values.insert(name.to_owned(), "on".to_owned());
            assert!(
                matches!(parse(&values), Err(ConfigError::DevelopmentOnly(found)) if found == name)
            );
        }
    }
}

#[test]
fn remote_plaintext_and_public_listeners_are_refused() {
    let mut values = environment();
    values.insert(
        "DF_PORTAL_DATABASE_URL".to_owned(),
        "host=db.example.test user=portal dbname=portal".to_owned(),
    );
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_GAMEPLAY_DATABASE_TLS"))
    ));
    let mut values = environment();
    for address in ["0.0.0.0:8099", "127.0.0.1:63309", "127.0.0.1:0"] {
        values.insert("DF_PORTAL_LISTEN".to_owned(), address.to_owned());
        assert!(matches!(
            parse(&values),
            Err(ConfigError::Invalid("DF_PORTAL_LISTEN"))
        ));
    }
}

#[test]
fn production_requires_verified_tls_and_provider_selections_must_agree() {
    let mut values = environment();
    values.extend(
        [
            ("DF_PROFILE", "production"),
            ("DF_GAMEPLAY_PUBLIC_URL", "https://dungeonfluxdnd.com"),
            ("DF_WORKOS_CLIENT_ID", "client_fixture"),
            ("DF_WORKOS_API_KEY", "fixture-only"),
            ("DF_RESEND_API_KEY", "fixture-only"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    );
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_GAMEPLAY_DATABASE_TLS"))
    ));
    values.insert(
        "DF_GAMEPLAY_DATABASE_TLS".to_owned(),
        "verify-full".to_owned(),
    );
    values.insert(
        "DF_PORTAL_DATABASE_CA_FILE".to_owned(),
        "artifacts/tmp/test-ca.pem".to_owned(),
    );
    assert!(parse(&values).is_ok());
    values.insert("DF_GAMEPLAY_IDENTITY".to_owned(), "local".to_owned());
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_GAMEPLAY_IDENTITY"))
    ));
}

#[test]
fn live_payment_keys_fail_closed_and_paired_test_keys_are_accepted() {
    let mut values = environment();
    values.insert(
        "DF_STRIPE_SECRET_KEY".to_owned(),
        "sk_live_fixture_only".to_owned(),
    );
    values.insert(
        "DF_STRIPE_WEBHOOK_SECRET".to_owned(),
        "whsec_fixture_only".to_owned(),
    );
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_STRIPE_SECRET_KEY"))
    ));
    values.insert(
        "DF_STRIPE_SECRET_KEY".to_owned(),
        "sk_test_fixture_only".to_owned(),
    );
    assert!(parse(&values).is_ok());
}

#[test]
fn demo_accepts_test_checkout_settings_with_real_identity_and_mail_configuration() {
    let mut values = environment();
    for (key, value) in [
        ("DF_PROFILE", "demo"),
        ("DF_GAMEPLAY_PUBLIC_URL", "https://dungeonfluxdnd.com"),
        ("DF_WORKOS_CLIENT_ID", "client_fixture"),
        ("DF_WORKOS_API_KEY", "fixture_only"),
        ("DF_RESEND_API_KEY", "fixture_only"),
        ("DF_STRIPE_SECRET_KEY", "sk_test_fixture_only"),
        ("DF_STRIPE_WEBHOOK_SECRET", "whsec_fixture_only"),
    ] {
        values.insert(key.to_owned(), value.to_owned());
    }
    assert!(parse(&values).unwrap().stripe.is_some());
}

#[test]
fn production_refuses_fixture_builds_and_demo_accepts_only_its_explicit_exception() {
    let mut values = environment();
    values.insert("DF_PROFILE".to_owned(), "production".to_owned());
    for fixture in ["on", "demo-exception:df-transport-fixture --gameplay-demo"] {
        values.insert("DF_FIXTURE_BUILD".to_owned(), fixture.to_owned());
        assert!(matches!(
            parse(&values),
            Err(ConfigError::DevelopmentOnly("DF_FIXTURE_BUILD"))
        ));
    }
    values.insert("DF_PROFILE".to_owned(), "demo".to_owned());
    values.insert("DF_FIXTURE_BUILD".to_owned(), "on".to_owned());
    assert!(matches!(
        parse(&values),
        Err(ConfigError::DevelopmentOnly("DF_FIXTURE_BUILD"))
    ));
    values.insert(
        "DF_FIXTURE_BUILD".to_owned(),
        "demo-exception:df-transport-fixture --gameplay-demo".to_owned(),
    );
    assert!(!matches!(
        parse(&values),
        Err(ConfigError::DevelopmentOnly("DF_FIXTURE_BUILD"))
    ));
}

#[test]
fn proxy_network_configuration_is_validated_before_serving() {
    let mut values = environment();
    values.insert(
        "DF_PORTAL_TRUSTED_PROXIES".to_owned(),
        "127.0.0.1/99".to_owned(),
    );
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_PORTAL_TRUSTED_PROXIES"))
    ));
    values.insert(
        "DF_PORTAL_TRUSTED_PROXIES".to_owned(),
        "127.0.0.1/32,::1/128".to_owned(),
    );
    assert!(parse(&values).is_ok());
}

#[test]
fn development_profile_uses_the_existing_identity_and_mail_spellings() {
    let mut values = environment();
    values.insert(
        "DF_GAMEPLAY_IDENTITY".to_owned(),
        "local-password".to_owned(),
    );
    values.insert("DF_GAMEPLAY_MAIL_MODE".to_owned(), "dev-outbox".to_owned());
    assert!(parse(&values).is_ok());
}

fn hosted_profile(profile: &str, accounts_open: Option<&str>) -> HashMap<String, String> {
    let mut values = environment();
    values.extend(
        [
            ("DF_PROFILE", profile),
            ("DF_GAMEPLAY_PUBLIC_URL", "https://dungeonfluxdnd.com"),
            ("DF_WORKOS_CLIENT_ID", "client_fixture"),
            ("DF_WORKOS_API_KEY", "fixture_only"),
            ("DF_RESEND_API_KEY", "fixture_only"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    );
    if profile == "production" {
        values.insert(
            "DF_GAMEPLAY_DATABASE_TLS".to_owned(),
            "verify-full".to_owned(),
        );
        values.insert(
            "DF_PORTAL_DATABASE_CA_FILE".to_owned(),
            "artifacts/tmp/test-ca.pem".to_owned(),
        );
    }
    if let Some(value) = accounts_open {
        values.insert("DF_ACCOUNTS_OPEN".to_owned(), value.to_owned());
    }
    values
}

#[test]
fn accounts_open_is_explicit_for_hosted_profiles_and_forced_for_development() {
    for profile in ["demo", "production"] {
        for (setting, expected) in [(None, false), (Some("false"), false), (Some("true"), true)] {
            let values = hosted_profile(profile, setting);
            let parsed = parse(&values).expect("valid hosted config");
            assert_eq!(parsed.accounts_open, expected, "{profile} {setting:?}");
        }
    }

    for setting in [None, Some("false"), Some("true")] {
        let mut values = environment();
        if let Some(setting) = setting {
            values.insert("DF_ACCOUNTS_OPEN".to_owned(), setting.to_owned());
        }
        let parsed = parse(&values).expect("valid development config");
        assert!(parsed.accounts_open, "development {setting:?}");
    }
}

#[test]
fn telemetry_dir_must_be_absolute_when_configured() {
    let mut values = environment();
    values.insert(
        "DF_TELEMETRY_DIR".to_owned(),
        "relative/telemetry".to_owned(),
    );
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_TELEMETRY_DIR"))
    ));
    values.insert(
        "DF_TELEMETRY_DIR".to_owned(),
        std::env::temp_dir()
            .join("df-hosted-telemetry")
            .display()
            .to_string(),
    );
    let parsed = parse(&values).expect("absolute telemetry dir");
    assert!(parsed.telemetry_dir.is_some());
    let mut unconfigured = environment();
    unconfigured.remove("DF_TELEMETRY_DIR");
    let parsed = parse(&unconfigured).expect("development telemetry is optional");
    assert!(parsed.telemetry_dir.is_none());
}

#[test]
fn accounts_open_rejects_values_other_than_true_or_false() {
    for value in ["", "TRUE", "yes", "1"] {
        let mut values = environment();
        values.insert("DF_ACCOUNTS_OPEN".to_owned(), value.to_owned());
        assert!(matches!(
            parse(&values),
            Err(ConfigError::Invalid("DF_ACCOUNTS_OPEN"))
        ));
    }
}

#[test]
fn hosted_profiles_require_a_configured_telemetry_directory() {
    for profile in ["demo", "production"] {
        let mut values = hosted_profile(profile, None);
        values.remove("DF_TELEMETRY_DIR");
        assert!(matches!(
            parse(&values),
            Err(ConfigError::Missing("DF_TELEMETRY_DIR"))
        ));
    }
}

#[test]
fn paypal_settings_load_in_sandbox_by_default_and_fail_typed_when_incomplete_or_live_unconfirmed() {
    assert!(parse(&environment()).unwrap().paypal.is_none());
    let mut values = environment();
    values.insert("DF_PAYPAL_CLIENT_ID".to_owned(), "client".to_owned());
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Missing("DF_PAYPAL_CLIENT_SECRET"))
    ));
    values.insert("DF_PAYPAL_CLIENT_SECRET".to_owned(), "secret".to_owned());
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Missing("DF_PAYPAL_WEBHOOK_ID"))
    ));
    values.insert("DF_PAYPAL_WEBHOOK_ID".to_owned(), "webhook".to_owned());
    let paypal = parse(&values).unwrap().paypal.expect("paypal configured");
    assert!(paypal.is_test_mode);
    values.insert("DF_PAYPAL_ENV".to_owned(), "bogus".to_owned());
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_PAYPAL_ENV"))
    ));
    let mut hosted = hosted_profile("production", None);
    hosted.insert("DF_PAYPAL_CLIENT_ID".to_owned(), "client".to_owned());
    hosted.insert("DF_PAYPAL_CLIENT_SECRET".to_owned(), "secret".to_owned());
    hosted.insert("DF_PAYPAL_WEBHOOK_ID".to_owned(), "webhook".to_owned());
    hosted.insert("DF_PAYPAL_ENV".to_owned(), "live".to_owned());
    assert!(matches!(
        parse(&hosted),
        Err(ConfigError::Invalid("DF_PAYPAL_LIVE"))
    ));
}

#[test]
fn production_refuses_sandbox_and_test_mode_processors_with_typed_errors() {
    let mut paypal = hosted_profile("production", None);
    for (key, value) in [
        ("DF_PAYPAL_CLIENT_ID", "client"),
        ("DF_PAYPAL_CLIENT_SECRET", "secret"),
        ("DF_PAYPAL_WEBHOOK_ID", "webhook"),
    ] {
        paypal.insert(key.to_owned(), value.to_owned());
    }
    assert!(matches!(
        parse(&paypal),
        Err(ConfigError::Invalid("DF_PAYPAL_ENV"))
    ));
    let mut stripe = hosted_profile("production", None);
    stripe.insert(
        "DF_STRIPE_SECRET_KEY".to_owned(),
        "sk_test_fixture".to_owned(),
    );
    stripe.insert(
        "DF_STRIPE_WEBHOOK_SECRET".to_owned(),
        "whsec_fixture".to_owned(),
    );
    assert!(matches!(
        parse(&stripe),
        Err(ConfigError::Invalid("DF_STRIPE_SECRET_KEY"))
    ));
    paypal.insert("DF_PROFILE".to_owned(), "demo".to_owned());
    assert!(parse(&paypal).is_ok());
}

#[test]
fn processors_of_different_modes_and_a_live_paypal_without_its_flag_are_refused() {
    let mut values = environment();
    for (key, value) in [
        ("DF_PAYPAL_CLIENT_ID", "client"),
        ("DF_PAYPAL_CLIENT_SECRET", "secret"),
        ("DF_PAYPAL_WEBHOOK_ID", "webhook"),
        ("DF_STRIPE_SECRET_KEY", "sk_live_fixture"),
        ("DF_STRIPE_WEBHOOK_SECRET", "whsec_fixture"),
        ("DF_STRIPE_LIVE", "true"),
    ] {
        values.insert(key.to_owned(), value.to_owned());
    }
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_PAYPAL_ENV"))
    ));
    // A live PayPal needs its own opt-in on every profile, development included.
    values.insert("DF_PAYPAL_ENV".to_owned(), "live".to_owned());
    assert!(matches!(
        parse(&values),
        Err(ConfigError::Invalid("DF_PAYPAL_LIVE"))
    ));
    values.insert("DF_PAYPAL_LIVE".to_owned(), "true".to_owned());
    assert!(parse(&values).is_ok());
}

#[test]
fn the_price_catalog_is_chosen_on_its_own_and_defaults_beside_the_portal_config() {
    let mut values = environment();
    let parsed = parse(&values).expect("config");
    assert_eq!(
        parsed.customer_prices,
        PathBuf::from("content/customer-prices.json")
    );
    values.insert(
        "DF_PORTAL_CONFIG".to_owned(),
        "/etc/df/portal.json".to_owned(),
    );
    assert_eq!(
        parse(&values).expect("config").customer_prices,
        PathBuf::from("/etc/df/customer-prices.json")
    );
    values.insert(
        "DF_CUSTOMER_PRICES".to_owned(),
        "/srv/prices/book.json".to_owned(),
    );
    let parsed = parse(&values).expect("config");
    assert_eq!(
        parsed.customer_prices,
        PathBuf::from("/srv/prices/book.json")
    );
    assert_eq!(parsed.portal_config, PathBuf::from("/etc/df/portal.json"));
}

#[test]
fn development_requires_no_payment_secrets_and_all_profiles_support_dual_matching_processors() {
    // Development boots with zero Stripe/PayPal env vars and keeps accounts open.
    let dev = parse(&environment()).expect("zero-config development");
    assert_eq!(dev.profile, Profile::Development);
    assert!(dev.accounts_open);
    assert!(dev.stripe.is_none());
    assert!(dev.paypal.is_none());

    // Demo accepts Stripe test + PayPal sandbox simultaneously.
    let mut demo_dual = hosted_profile("demo", Some("true"));
    for (key, value) in [
        ("DF_STRIPE_SECRET_KEY", "sk_test_dual_fixture"),
        ("DF_STRIPE_WEBHOOK_SECRET", "whsec_dual_fixture"),
        ("DF_PAYPAL_CLIENT_ID", "sandbox-client"),
        ("DF_PAYPAL_CLIENT_SECRET", "sandbox-secret"),
        ("DF_PAYPAL_WEBHOOK_ID", "sandbox-webhook"),
    ] {
        demo_dual.insert(key.to_owned(), value.to_owned());
    }
    let parsed_demo = parse(&demo_dual).expect("demo dual test/sandbox");
    assert!(parsed_demo.stripe.as_ref().is_some_and(|s| s.is_test_mode));
    assert!(parsed_demo.paypal.as_ref().is_some_and(|p| p.is_test_mode));

    // Production accepts Stripe live + PayPal live simultaneously when both opt in.
    let mut prod_dual = hosted_profile("production", Some("true"));
    for (key, value) in [
        ("DF_STRIPE_SECRET_KEY", "sk_live_dual_fixture"),
        ("DF_STRIPE_WEBHOOK_SECRET", "whsec_dual_fixture"),
        ("DF_STRIPE_LIVE", "true"),
        ("DF_PAYPAL_CLIENT_ID", "live-client"),
        ("DF_PAYPAL_CLIENT_SECRET", "live-secret"),
        ("DF_PAYPAL_WEBHOOK_ID", "live-webhook"),
        ("DF_PAYPAL_ENV", "live"),
        ("DF_PAYPAL_LIVE", "true"),
    ] {
        prod_dual.insert(key.to_owned(), value.to_owned());
    }
    let parsed_prod = parse(&prod_dual).expect("production dual live");
    assert!(parsed_prod.stripe.as_ref().is_some_and(|s| !s.is_test_mode));
    assert!(parsed_prod.paypal.as_ref().is_some_and(|p| !p.is_test_mode));
}

#[test]
fn profit_margin_bps_defaults_to_2000_and_rejects_invalid_or_out_of_range_values() {
    let mut values = environment();
    assert_eq!(
        parse(&values).expect("default margin").profit_margin_bps,
        df_commerce::margin::DEFAULT_PROFIT_MARGIN_BPS
    );

    for (raw, expected) in [
        ("0", 0),
        ("2000", 2_000),
        ("3500", 3_500),
        ("10000", 10_000),
    ] {
        values.insert("DF_PROFIT_MARGIN_BPS".to_owned(), raw.to_owned());
        assert_eq!(
            parse(&values).expect("valid margin").profit_margin_bps,
            expected
        );
    }

    for invalid in ["abc", "-1", "10001", "999999", "20.5"] {
        values.insert("DF_PROFIT_MARGIN_BPS".to_owned(), invalid.to_owned());
        assert_eq!(
            parse(&values).err(),
            Some(ConfigError::Invalid("DF_PROFIT_MARGIN_BPS")),
            "expected invalid for {invalid:?}"
        );
    }
}
