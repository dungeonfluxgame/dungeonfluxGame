//! Direct Google composition; password identities remain in their existing provider adapter.

use df_customer::{
    AccountStore, CustomerService, EmailSender, GoogleStore, HostConfig, OAuthSecret,
};
use df_google::{Config, ConfigError, Google, KeySourceConfig};

pub(super) fn configure<S: AccountStore + GoogleStore + Clone, M: EmailSender>(
    service: CustomerService<S, M>,
    accounts: S,
    hosts: &HostConfig,
) -> Result<CustomerService<S, M>, ConfigError> {
    let client_id = credential("DF_GOOGLE_CLIENT_ID")?;
    let client_secret = credential("DF_GOOGLE_CLIENT_SECRET")?;
    match client_id.zip(client_secret) {
        Some((client_id, client_secret)) => {
            let provider = Google::new(
                Config::new(client_id, OAuthSecret::new(client_secret), hosts)?
                    .with_key_source(key_source()?),
            )?;
            Ok(service.with_google(provider, accounts))
        }
        None => Ok(service.with_google_store(accounts)),
    }
}

fn credential(name: &str) -> Result<Option<String>, ConfigError> {
    std::env::var_os(name)
        .map(|value| value.into_string().map_err(|_| ConfigError::Invalid))
        .transpose()
        .map(|value| value.filter(|text| !text.is_empty()))
}

/// `DF_GOOGLE_KEY_SOURCE`: `google_certs` (the default) or `jwks_file:<path>`.
fn key_source() -> Result<KeySourceConfig, ConfigError> {
    match credential("DF_GOOGLE_KEY_SOURCE")?.as_deref() {
        None | Some("google_certs") => Ok(KeySourceConfig::GoogleCerts),
        Some(other) => other
            .strip_prefix("jwks_file:")
            .filter(|path| !path.is_empty())
            .map(|path| KeySourceConfig::JwksFile(path.into()))
            .ok_or(ConfigError::Invalid),
    }
}
