//! Parses deployment settings without exposing credential values in diagnostics.

use std::{net::SocketAddr, path::PathBuf, time::Duration};

use df_customer::{HostConfig, LinkStyle, MailIdentity, PublicOrigin};
use df_persistence::postgres_tls::{PostgresTransport, check_transport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Development,
    Demo,
    Production,
}

pub(crate) enum Identity {
    Local,
    WorkOs { client_id: String, api_key: String },
}

pub(crate) enum Mail {
    Outbox(PathBuf),
    Resend(String),
}

/// Development-only seeded account configuration (`DF_DEV_ACCOUNTS=on`).
/// Deliberately has no `Debug` implementation so credentials never appear in diagnostics.
pub(crate) struct DevAccountConfig {
    pub(crate) label: String,
    pub(crate) email: String,
    pub(crate) password: String,
}

/// Validated native configuration. Deliberately has no Debug implementation.
pub struct Config {
    pub(crate) profile: Profile,
    pub(crate) accounts_open: bool,
    pub(crate) listen: SocketAddr,
    pub(crate) origin: String,
    /// The host tables are served under, `<session>.<domain>` (`DF_TABLE_DOMAIN`, `host` or
    /// `host:port`); none means no table link validates.
    pub(crate) table_domain: Option<String>,
    pub(crate) bundle: PathBuf,
    pub(crate) database: tokio_postgres::Config,
    pub(crate) transport: PostgresTransport,
    pub(crate) migrate_database: Option<tokio_postgres::Config>,
    pub(crate) hosts: HostConfig,
    pub(crate) identity: Identity,
    pub(crate) mail: Mail,
    pub(crate) proxies: df_portal::TrustedProxies,
    pub(crate) telemetry_dir: Option<PathBuf>,
    pub(crate) trial_email_key: [u8; 32],
    pub(crate) campaign_keys: df_campaign::service::ServiceKeys,
    pub(crate) stripe: Option<crate::checkout::Settings>,
    /// PayPal checkout settings (`DF_PAYPAL_*`); sandbox unless `DF_PAYPAL_ENV=live` and
    /// `DF_PAYPAL_LIVE=true`.
    pub(crate) paypal: Option<crate::checkout::PaypalSettings>,
    /// Where the portal's owner-tunable values are read from (`DF_PORTAL_CONFIG`, default
    /// `content/portal.json` relative to the working directory).
    pub(crate) portal_config: PathBuf,
    /// The customer price file (`DF_CUSTOMER_PRICES`, default `customer-prices.json` beside the
    /// portal config).
    pub(crate) customer_prices: PathBuf,
    pub(crate) drafts: crate::draft_composition::Settings,
    /// The adventure catalog file (`DF_ADVENTURE_CATALOG`, default `content/adventures.json`).
    pub(crate) adventure_catalog: PathBuf,
    /// The campaign storage adapter (`DF_CAMPAIGN_STORAGE`: `media` (default) or `off`).
    pub(crate) campaign_storage: crate::campaign_media::StorageMode,
    /// Staff authenticator seal keys (`DF_PORTAL_OPERATOR_SEAL_KEYS`, `id:hex64,...`, current
    /// first). Absent: staff two-step is off and every staff route answers unavailable.
    pub(crate) operator_seal_keys: Option<std::sync::Arc<df_customer::seal::SealKeys>>,
    /// The staff roles file (`DF_STAFF_ROLES`, default `content/staff-roles.json`;
    /// `planning/admin-controls.md` section 1). Missing or broken: staff features are off.
    pub(crate) staff_roles: PathBuf,
    /// Initial profit margin in basis points (`DF_PROFIT_MARGIN_BPS`, default `2_000` = 20.00%,
    /// valid range `0..=10_000`).
    #[allow(dead_code, reason = "validated at startup for portal AppApiState")]
    pub(crate) profit_margin_bps: u32,
    /// Development-only opt-in (`DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS=true`) permitting
    /// `Identity::Local` on an `https://` public origin. Rejected in `Demo` and `Production`.
    pub(crate) dev_allow_local_passwords_on_https: bool,
    /// Development-only seeded quick sign-in account (`DF_DEV_ACCOUNTS=on`). Always `None` in
    /// `Demo` and `Production`.
    pub(crate) dev_accounts: Option<DevAccountConfig>,
}

/// Configuration failures identify names only; they never retain an environment value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    Missing(&'static str),
    Invalid(&'static str),
    DevelopmentOnly(&'static str),
    PaymentsNotConfigured,
}

fn present(get: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    get(key).filter(|value| !value.trim().is_empty())
}

fn required(
    get: &impl Fn(&str) -> Option<String>,
    key: &'static str,
) -> Result<String, ConfigError> {
    present(get, key).ok_or(ConfigError::Missing(key))
}

impl Config {
    /// Checkout readiness as this configuration validates it, for `df-portal-hosted
    /// --check-config`: the profile, whether accounts are open, whether a processor is configured
    /// and live, the price catalog file's version and approval, and the effective published price
    /// version in the database (the one quotes use). `purchases_open` is true only for live-mode
    /// checkout on open accounts with an approved price version. It holds no secret.
    pub async fn checkout_readiness_json(&self) -> String {
        let live = [
            self.stripe.as_ref().map(|settings| settings.is_test_mode),
            self.paypal.as_ref().map(|settings| settings.is_test_mode),
        ]
        .into_iter()
        .flatten()
        .any(|is_test_mode| !is_test_mode);
        let configured = self.stripe.is_some() || self.paypal.is_some();
        let catalog = match crate::finance::customer_prices_summary(&self.customer_prices) {
            Ok(summary) => Some(summary),
            Err(error) => {
                df_observe::record_audit_line(
                    "CONFIG",
                    format!("CONFIG customer_prices_unreadable error={error:?}"),
                );
                None
            }
        };
        let approved = catalog.as_ref().is_some_and(|summary| summary.approved);
        let profile = match self.profile {
            Profile::Development => "development",
            Profile::Demo => "demo",
            Profile::Production => "production",
        };
        let published =
            match crate::database::Connection::open(&self.database, &self.transport).await {
                Ok(connection) => connection
                    .client
                    .query_opt(
                        concat!(
                            "SELECT encode(price_version_id, 'hex'), proposed_pilot ",
                            "FROM finance.price_version ",
                            "WHERE status = 'published' AND currency = 'USD' ",
                            "AND effective_from_ms <= (extract(epoch FROM now()) * 1000)::bigint ",
                            "ORDER BY effective_from_ms DESC, price_version_id DESC LIMIT 1"
                        ),
                        &[],
                    )
                    .await
                    .ok()
                    .flatten()
                    .map(|row| (row.get::<_, String>(0), row.get::<_, bool>(1))),
                Err(_) => None,
            };
        serde_json::json!({
            "profile": profile,
            "accounts_open": self.accounts_open,
            "checkout_configured": configured,
            "checkout_live": live,
            "prices_approved": approved,
            "price_version_id": catalog.as_ref().map(|summary| summary.price_version_id.clone()),
            "effective_date": catalog.as_ref().map(|summary| summary.effective_date.clone()),
            "price_catalog": self.customer_prices.display().to_string(),
            "published_price_version_id": published.as_ref().map(|(id, _)| id.clone()),
            "published_proposed_pilot": published.as_ref().map(|(_, proposed)| *proposed),
            "purchases_open": self.accounts_open && live && approved,
        })
        .to_string()
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        Self::parse(|key| std::env::var(key).ok())
    }

    pub fn parse(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let profile = match required(&get, "DF_PROFILE")?.as_str() {
            "development" => Profile::Development,
            "demo" => Profile::Demo,
            "production" => Profile::Production,
            _ => return Err(ConfigError::Invalid("DF_PROFILE")),
        };
        let configured_accounts_open = match get("DF_ACCOUNTS_OPEN").as_deref() {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err(ConfigError::Invalid("DF_ACCOUNTS_OPEN")),
        };
        let accounts_open = profile == Profile::Development || configured_accounts_open;
        reject_development_ports(&get, profile)?;
        let stripe = crate::checkout::Settings::parse(&get)?;
        let paypal = crate::checkout::PaypalSettings::parse(&get)?;
        if profile == Profile::Production {
            // Sandbox or test-mode money must never become spendable credit in production.
            if stripe
                .as_ref()
                .is_some_and(|settings| settings.is_test_mode)
            {
                return Err(ConfigError::Invalid("DF_STRIPE_SECRET_KEY"));
            }
            if paypal
                .as_ref()
                .is_some_and(|settings| settings.is_test_mode)
            {
                return Err(ConfigError::Invalid("DF_PAYPAL_ENV"));
            }
        }
        if let (Some(stripe), Some(paypal)) = (&stripe, &paypal)
            && stripe.is_test_mode != paypal.is_test_mode
        {
            // One browser mode must fit every processor, so a replayed checkout of either shows.
            return Err(ConfigError::Invalid("DF_PAYPAL_ENV"));
        }
        let listen: SocketAddr = present(&get, "DF_PORTAL_LISTEN")
            .unwrap_or_else(|| "127.0.0.1:8099".to_owned())
            .parse()
            .map_err(|_| ConfigError::Invalid("DF_PORTAL_LISTEN"))?;
        if !listen.ip().is_loopback() || listen.port() == 0 || listen.port() == 63309 {
            return Err(ConfigError::Invalid("DF_PORTAL_LISTEN"));
        }
        let origin = required(&get, "DF_GAMEPLAY_PUBLIC_URL")?;
        let public_origin = PublicOrigin::parse(&origin)
            .map_err(|_| ConfigError::Invalid("DF_GAMEPLAY_PUBLIC_URL"))?;
        if profile != Profile::Development && !origin.starts_with("https://") {
            return Err(ConfigError::Invalid("DF_GAMEPLAY_PUBLIC_URL"));
        }
        let hosts = HostConfig::new(
            public_origin,
            MailIdentity::new(
                "DungeonFlux",
                &present(&get, "DF_MAIL_FROM")
                    .unwrap_or_else(|| "accounts@mail.dungeonflux.com".to_owned()),
                &present(&get, "DF_MAIL_REPLY_TO")
                    .unwrap_or_else(|| "support@dungeonflux.com".to_owned()),
            )
            .map_err(|_| ConfigError::Invalid("DF_MAIL_FROM/DF_MAIL_REPLY_TO"))?,
            LinkStyle::App,
        );
        let campaign_keys = df_campaign::service::ServiceKeys::from_hex(
            &required(&get, "DF_CAMPAIGN_IP_KEY")?,
            &required(&get, "DF_CAMPAIGN_CODE_KEY")?,
        )
        .map_err(|_| ConfigError::Invalid("DF_CAMPAIGN_IP_KEY/DF_CAMPAIGN_CODE_KEY"))?;
        let trial_email_key =
            df_campaign::secrets::unhex(&required(&get, "DF_TRIAL_EMAIL_HMAC_KEY")?)
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .filter(|key| {
                    key != &[0; 32]
                        && key != campaign_keys.ip_key()
                        && key != campaign_keys.code_key()
                })
                .ok_or(ConfigError::Invalid("DF_TRIAL_EMAIL_HMAC_KEY"))?;
        let identity = identity(&get, profile)?;
        if let Some(selected) = present(&get, "DF_GAMEPLAY_IDENTITY") {
            let agrees = matches!(
                (&identity, selected.as_str()),
                (Identity::Local, "local")
                    | (Identity::Local, "local-passwords")
                    | (Identity::Local, "local-password")
                    | (Identity::WorkOs { .. }, "workos")
            );
            if !agrees {
                return Err(ConfigError::Invalid("DF_GAMEPLAY_IDENTITY"));
            }
        }
        if let Some(selected) = present(&get, "DF_GAMEPLAY_MAIL_MODE") {
            let configured = present(&get, "DF_RESEND_API_KEY").is_some();
            if !matches!(
                (configured, selected.as_str()),
                (true, "real") | (false, "outbox") | (false, "dev") | (false, "dev-outbox")
            ) {
                return Err(ConfigError::Invalid("DF_GAMEPLAY_MAIL_MODE"));
            }
        }
        let mail = match present(&get, "DF_RESEND_API_KEY") {
            Some(key) => Mail::Resend(key),
            None if profile == Profile::Development => Mail::Outbox(PathBuf::from(
                present(&get, "DF_PORTAL_OUTBOX")
                    .unwrap_or_else(|| "artifacts/tmp/hosted/outbox".to_owned()),
            )),
            None => return Err(ConfigError::Missing("DF_RESEND_API_KEY")),
        };
        let mut database: tokio_postgres::Config = required(&get, "DF_PORTAL_DATABASE_URL")?
            .parse()
            .map_err(|_| ConfigError::Invalid("DF_PORTAL_DATABASE_URL"))?;
        database.connect_timeout(Duration::from_secs(5));
        let transport = match required(&get, "DF_GAMEPLAY_DATABASE_TLS")?.as_str() {
            "loopback-plaintext" if profile != Profile::Production => {
                PostgresTransport::PlaintextLoopbackOnly
            }
            "verify-full" => PostgresTransport::VerifiedTls {
                ca_file: PathBuf::from(required(&get, "DF_PORTAL_DATABASE_CA_FILE")?),
            },
            _ => return Err(ConfigError::Invalid("DF_GAMEPLAY_DATABASE_TLS")),
        };
        check_transport(&database, &transport)
            .map_err(|_| ConfigError::Invalid("DF_GAMEPLAY_DATABASE_TLS"))?;
        let migrate_database = present(&get, "DF_PORTAL_MIGRATOR_DATABASE_URL")
            .map(|value| value.parse::<tokio_postgres::Config>())
            .transpose()
            .map_err(|_| ConfigError::Invalid("DF_PORTAL_MIGRATOR_DATABASE_URL"))?;
        if let Some(migrator) = &migrate_database {
            if migrator.get_hosts() != database.get_hosts()
                || migrator.get_ports() != database.get_ports()
                || migrator.get_dbname() != database.get_dbname()
            {
                return Err(ConfigError::Invalid("DF_PORTAL_MIGRATOR_DATABASE_URL"));
            }
            check_transport(migrator, &transport)
                .map_err(|_| ConfigError::Invalid("DF_GAMEPLAY_DATABASE_TLS"))?;
        }
        let networks = present(&get, "DF_PORTAL_TRUSTED_PROXIES").unwrap_or_else(|| {
            if profile == Profile::Development {
                String::new()
            } else {
                "127.0.0.1/32,::1/128".to_owned()
            }
        });
        let networks: Vec<&str> = networks
            .split(',')
            .filter(|network| !network.is_empty())
            .collect();
        let proxies = df_portal::TrustedProxies::parse(&networks)
            .map_err(|_| ConfigError::Invalid("DF_PORTAL_TRUSTED_PROXIES"))?;
        let telemetry_dir = match present(&get, "DF_TELEMETRY_DIR") {
            Some(path) if PathBuf::from(&path).is_absolute() => Some(PathBuf::from(path)),
            Some(_) => return Err(ConfigError::Invalid("DF_TELEMETRY_DIR")),
            None if profile == Profile::Development => None,
            None => return Err(ConfigError::Missing("DF_TELEMETRY_DIR")),
        };
        let drafts = crate::draft_composition::Settings::parse(&get, &database, &transport)?;
        let profit_margin_bps = match present(&get, "DF_PROFIT_MARGIN_BPS") {
            Some(raw) => {
                let parsed = raw
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| ConfigError::Invalid("DF_PROFIT_MARGIN_BPS"))?;
                df_commerce::margin::validate_margin_bps(parsed)
                    .map_err(|_| ConfigError::Invalid("DF_PROFIT_MARGIN_BPS"))?
            }
            None => df_commerce::margin::DEFAULT_PROFIT_MARGIN_BPS,
        };
        let dev_allow_local_passwords_on_https = if profile == Profile::Development {
            match present(&get, "DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS").as_deref() {
                None | Some("off" | "false" | "0") => false,
                Some("on" | "true" | "1") => true,
                Some(_) => {
                    return Err(ConfigError::Invalid(
                        "DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS",
                    ));
                }
            }
        } else {
            false
        };
        let dev_accounts = if profile == Profile::Development {
            match present(&get, "DF_DEV_ACCOUNTS").as_deref() {
                None | Some("off" | "false" | "0") => None,
                Some("on" | "true" | "1") => {
                    let email = present(&get, "DF_DEV_ACCOUNT_EMAIL")
                        .unwrap_or_else(|| "alpha@dungeonflux.local".to_owned());
                    df_customer::EmailAddress::parse(&email)
                        .map_err(|_| ConfigError::Invalid("DF_DEV_ACCOUNT_EMAIL"))?;
                    let password = present(&get, "DF_DEV_ACCOUNT_PASSWORD")
                        .unwrap_or_else(|| "lantern-alpha-dev-pass".to_owned());
                    if password.chars().count() < 12 {
                        return Err(ConfigError::Invalid("DF_DEV_ACCOUNT_PASSWORD"));
                    }
                    Some(DevAccountConfig {
                        label: "Alpha Dev".to_owned(),
                        email,
                        password,
                    })
                }
                Some(_) => return Err(ConfigError::Invalid("DF_DEV_ACCOUNTS")),
            }
        } else {
            None
        };
        Ok(Self {
            profile,
            accounts_open,
            listen,
            origin,
            table_domain: present(&get, "DF_TABLE_DOMAIN"),
            bundle: PathBuf::from(required(&get, "DF_PORTAL_BUNDLE_DIR")?),
            database,
            transport,
            migrate_database,
            hosts,
            identity,
            mail,
            campaign_keys,
            trial_email_key,
            proxies,
            telemetry_dir,
            stripe,
            paypal,
            // The price catalog is chosen on its own; unset, it is the file beside the portal
            // config.
            customer_prices: present(&get, "DF_CUSTOMER_PRICES").map_or_else(
                || {
                    PathBuf::from(
                        present(&get, "DF_PORTAL_CONFIG")
                            .unwrap_or_else(|| "content/portal.json".to_owned()),
                    )
                    .with_file_name("customer-prices.json")
                },
                PathBuf::from,
            ),
            portal_config: PathBuf::from(
                present(&get, "DF_PORTAL_CONFIG")
                    .unwrap_or_else(|| "content/portal.json".to_owned()),
            ),
            drafts,
            campaign_storage: match present(&get, "DF_CAMPAIGN_STORAGE") {
                Some(text) => crate::campaign_media::StorageMode::parse(&text)
                    .ok_or(ConfigError::Invalid("DF_CAMPAIGN_STORAGE"))?,
                None => crate::campaign_media::StorageMode::Media,
            },
            adventure_catalog: present(&get, "DF_ADVENTURE_CATALOG")
                .map_or_else(|| PathBuf::from("content/adventures.json"), PathBuf::from),
            operator_seal_keys: present(&get, "DF_PORTAL_OPERATOR_SEAL_KEYS")
                .map(|text| {
                    df_customer::seal::SealKeys::parse(&text)
                        .map(std::sync::Arc::new)
                        .map_err(|_| ConfigError::Invalid("DF_PORTAL_OPERATOR_SEAL_KEYS"))
                })
                .transpose()?,
            staff_roles: present(&get, "DF_STAFF_ROLES")
                .map_or_else(|| PathBuf::from("content/staff-roles.json"), PathBuf::from),
            profit_margin_bps,
            dev_allow_local_passwords_on_https,
            dev_accounts,
        })
    }
}

fn identity(
    get: &impl Fn(&str) -> Option<String>,
    profile: Profile,
) -> Result<Identity, ConfigError> {
    match (
        present(get, "DF_WORKOS_CLIENT_ID"),
        present(get, "DF_WORKOS_API_KEY"),
    ) {
        (Some(client_id), Some(api_key)) => Ok(Identity::WorkOs { client_id, api_key }),
        (None, None) if profile == Profile::Development => Ok(Identity::Local),
        (None, None) => Err(ConfigError::Missing(
            "DF_WORKOS_CLIENT_ID/DF_WORKOS_API_KEY",
        )),
        _ => Err(ConfigError::Invalid(
            "DF_WORKOS_CLIENT_ID/DF_WORKOS_API_KEY",
        )),
    }
}

fn reject_development_ports(
    get: &impl Fn(&str) -> Option<String>,
    profile: Profile,
) -> Result<(), ConfigError> {
    if let Some(fixture) = present(get, "DF_FIXTURE_BUILD") {
        let allowed = matches!(fixture.as_str(), "off" | "false" | "0")
            || (profile == Profile::Demo
                && fixture == "demo-exception:df-transport-fixture --gameplay-demo")
            || profile == Profile::Development;
        if !allowed {
            return Err(ConfigError::DevelopmentOnly("DF_FIXTURE_BUILD"));
        }
    }
    if profile == Profile::Development {
        return Ok(());
    }
    for name in [
        "DF_DEV_ACCOUNTS",
        "DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS",
        "DF_GAMEPLAY_DEV_CONTROL",
        "DF_GAMEPLAY_DEV_CONTROL_PUBLIC",
        "DF_GAMEPLAY_DEV_OVERRIDES",
        "DF_DEV_CONTROL",
        "DF_DEVCTL_ENABLED",
    ] {
        if present(get, name).is_some_and(|value| !matches!(value.as_str(), "off" | "false" | "0"))
        {
            return Err(ConfigError::DevelopmentOnly(name));
        }
    }
    for name in [
        "DF_PORTAL_OUTBOX",
        "DF_DEV_ACCOUNT_EMAIL",
        "DF_DEV_ACCOUNT_PASSWORD",
    ] {
        if present(get, name).is_some() {
            return Err(ConfigError::DevelopmentOnly(name));
        }
    }
    for name in ["DF_PORTAL_FAKE_PORTS", "DF_PORTAL_FAKE_CHECKOUT"] {
        if present(get, name).is_some_and(|value| !matches!(value.as_str(), "off" | "false" | "0"))
        {
            return Err(ConfigError::DevelopmentOnly(name));
        }
    }
    if present(get, "DF_GAMEPLAY_PROVIDER_MODE").is_some_and(|value| value.starts_with("fake")) {
        return Err(ConfigError::DevelopmentOnly("DF_GAMEPLAY_PROVIDER_MODE"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod alpha_dev_config_tests {
    use std::collections::HashMap;

    use super::*;

    fn dev_env() -> HashMap<String, String> {
        let mut values: HashMap<String, String> = [
            ("DF_PROFILE", "development"),
            ("DF_GAMEPLAY_PUBLIC_URL", "https://dungeonflux.com"),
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
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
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
    fn development_defaults_keep_https_local_passwords_and_dev_accounts_off() {
        let parsed = parse(&dev_env()).expect("development config");
        assert!(!parsed.dev_allow_local_passwords_on_https);
        assert!(parsed.dev_accounts.is_none());
    }

    #[test]
    fn development_accepts_explicit_https_local_password_and_dev_account_opt_ins() {
        let mut values = dev_env();
        values.insert(
            "DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS".to_owned(),
            "true".to_owned(),
        );
        values.insert("DF_DEV_ACCOUNTS".to_owned(), "on".to_owned());
        let parsed = parse(&values).expect("development alpha opt-in config");
        assert!(parsed.dev_allow_local_passwords_on_https);
        let account = parsed.dev_accounts.expect("seeded dev account");
        assert_eq!(account.email, "alpha@dungeonflux.local");
        assert!(account.password.chars().count() >= 12);

        values.insert(
            "DF_DEV_ACCOUNT_EMAIL".to_owned(),
            "tester@dungeonflux.com".to_owned(),
        );
        values.insert(
            "DF_DEV_ACCOUNT_PASSWORD".to_owned(),
            "custom-alpha-passphrase".to_owned(),
        );
        let custom = parse(&values).expect("custom dev account");
        let account = custom.dev_accounts.expect("custom dev account");
        assert_eq!(account.email, "tester@dungeonflux.com");
        assert_eq!(account.password, "custom-alpha-passphrase");
    }

    #[test]
    fn development_rejects_invalid_dev_auth_settings() {
        let mut bad_flag = dev_env();
        bad_flag.insert(
            "DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS".to_owned(),
            "maybe".to_owned(),
        );
        assert_eq!(
            parse(&bad_flag).err(),
            Some(ConfigError::Invalid(
                "DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS"
            ))
        );

        let mut short_pass = dev_env();
        short_pass.insert("DF_DEV_ACCOUNTS".to_owned(), "on".to_owned());
        short_pass.insert("DF_DEV_ACCOUNT_PASSWORD".to_owned(), "too-short".to_owned());
        assert_eq!(
            parse(&short_pass).err(),
            Some(ConfigError::Invalid("DF_DEV_ACCOUNT_PASSWORD"))
        );

        let mut bad_email = dev_env();
        bad_email.insert("DF_DEV_ACCOUNTS".to_owned(), "on".to_owned());
        bad_email.insert("DF_DEV_ACCOUNT_EMAIL".to_owned(), "not-an-email".to_owned());
        assert_eq!(
            parse(&bad_email).err(),
            Some(ConfigError::Invalid("DF_DEV_ACCOUNT_EMAIL"))
        );
    }

    #[test]
    fn demo_and_production_reject_dev_https_local_passwords_and_dev_account_vars() {
        for profile in ["demo", "production"] {
            for (name, value) in [
                ("DF_DEV_ALLOW_LOCAL_PASSWORDS_ON_HTTPS", "true"),
                ("DF_DEV_ACCOUNTS", "on"),
                ("DF_DEV_ACCOUNT_EMAIL", "alpha@dungeonflux.local"),
                ("DF_DEV_ACCOUNT_PASSWORD", "lantern-alpha-dev-pass"),
            ] {
                let mut values = dev_env();
                values.insert("DF_PROFILE".to_owned(), profile.to_owned());
                values.insert(name.to_owned(), value.to_owned());
                assert_eq!(
                    parse(&values).err(),
                    Some(ConfigError::DevelopmentOnly(name)),
                    "profile={profile} should reject {name}"
                );
            }
        }
    }
}
