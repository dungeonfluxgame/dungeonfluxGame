//! The provider keys a host may use (`planning/hosted-placement.md` 5.1; slice note
//! `planning/placement-slices/H2-credentials-boot.md`).
//!
//! A placed production host has exactly one source of keys: the `providers` section of its
//! descriptor frame, copied here into zeroizing [`SecretText`]s and installed for the life of the
//! host ([`install`]). The production build (no `dev-surfaces`) contains no code that reads a key
//! from the environment: [`key`] answers from what was installed and from nothing else. The
//! development build, when nothing is installed, reads the same variables the host always read,
//! so local work is unchanged.
//!
//! The keys sit in a process-wide slot because the supplier adapters are composed lazily, deep
//! inside request handlers, with no placement in reach; the slot is filled once by the start and
//! emptied (and wiped) when the host stops. Callers get a [`Zeroizing`] copy for the length of
//! one call; what a supplier library does with its own copy is that library's (listed in the
//! slice note's gaps).

use std::sync::{Arc, PoisonError, RwLock};

use zeroize::Zeroizing;

use df_campaign::table_link::SecretText;
use df_campaign::table_link::descriptor::{ProviderCapability, ProviderGrant};

/// Environment variable opting a standalone (non-placed) host into process environment credentials.
pub const ENV_CREDENTIALS_VARIABLE: &str = "DF_TABLE_ENV_CREDENTIALS";

/// Whether standalone process environment credentials (`DF_TABLE_ENV_CREDENTIALS=true|1`) are on.
pub(crate) fn env_credentials_enabled() -> bool {
    matches!(
        crate::environment::text(ENV_CREDENTIALS_VARIABLE).as_deref(),
        Some("true" | "1")
    )
}

/// Every capability a descriptor can key, in the order of `ProviderCapability`.
const CAPABILITIES: [ProviderCapability; 5] = [
    ProviderCapability::Text,
    ProviderCapability::Image,
    ProviderCapability::Voice,
    ProviderCapability::Music,
    ProviderCapability::Speech,
];

/// The keys of one placed host, one per capability the descriptor chose and keyed. It has no
/// `Clone`, and its `Debug` names the capabilities that hold a key, never a key.
pub struct HostCredentials {
    keys: Vec<(ProviderCapability, SecretText)>,
}

impl HostCredentials {
    /// The keys of the providers `grant` chose. A capability with no chosen provider or no key
    /// has none: that medium is unavailable (5.1, #1867). Scans use the image capability's key.
    pub fn from_grant(grant: &ProviderGrant) -> Self {
        let keys = CAPABILITIES
            .into_iter()
            .filter_map(|capability| {
                let key = grant.key_for(capability)?;
                Some((capability, SecretText::new(key.expose().to_owned())?))
            })
            .collect();
        Self { keys }
    }

    /// Reads provider keys from process environment variables for a standalone (non-placed) host
    /// that explicitly opted in (`DF_TABLE_ENV_CREDENTIALS=true`). Placed hosts never call this.
    pub fn from_environment() -> Self {
        let keys = CAPABILITIES
            .into_iter()
            .filter_map(|capability| {
                let variables = env_variables_for(capability);
                let value = crate::environment::first_text(variables)?;
                Some((capability, SecretText::new(value)?))
            })
            .collect();
        Self { keys }
    }

    /// The key for `capability`, when the descriptor gave one.
    pub fn key(&self, capability: ProviderCapability) -> Option<&SecretText> {
        self.keys
            .iter()
            .find(|(held, _)| *held == capability)
            .map(|(_, key)| key)
    }
}

impl std::fmt::Debug for HostCredentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let held: Vec<&str> = self
            .keys
            .iter()
            .map(|(capability, _)| capability.key())
            .collect();
        formatter
            .debug_struct("HostCredentials")
            .field("keyed", &held)
            .finish()
    }
}

static INSTALLED: RwLock<Option<Arc<HostCredentials>>> = RwLock::new(None);

/// Serializes unit tests that install process-wide credentials into [`INSTALLED`].
#[cfg(test)]
pub(crate) static TEST_CREDENTIALS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Holds installed credentials: dropping it removes them (and wipes them once no call holds a
/// copy), but only if they are still the installed ones.
#[derive(Debug)]
pub struct CredentialsHeld(Arc<HostCredentials>);

impl Drop for CredentialsHeld {
    fn drop(&mut self) {
        let mut slot = INSTALLED.write().unwrap_or_else(PoisonError::into_inner);
        if slot
            .as_ref()
            .is_some_and(|installed| Arc::ptr_eq(installed, &self.0))
        {
            *slot = None;
        }
    }
}

/// Makes `credentials` the host's keys until the returned value is dropped.
pub fn install(credentials: HostCredentials) -> CredentialsHeld {
    let credentials = Arc::new(credentials);
    *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&credentials));
    CredentialsHeld(credentials)
}

fn env_variables_for(capability: ProviderCapability) -> &'static [&'static str] {
    match capability {
        ProviderCapability::Text => &crate::text::KEY_VARIABLES,
        ProviderCapability::Image => &crate::locate::FAL_KEY_VARIABLES,
        ProviderCapability::Voice | ProviderCapability::Music | ProviderCapability::Speech => {
            &crate::speech::limits::KEY_VARIABLES
        }
    }
}

/// The key for `capability`: the installed one; and, only in a build with `dev-surfaces` and
/// only when nothing is installed, the environment's.
pub fn key(capability: ProviderCapability) -> Option<Zeroizing<String>> {
    let installed = INSTALLED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(credentials) = installed {
        return credentials
            .key(capability)
            .map(|key| Zeroizing::new(key.expose().to_owned()));
    }
    #[cfg(feature = "dev-surfaces")]
    {
        crate::environment::first_text(env_variables_for(capability)).map(Zeroizing::new)
    }
    #[cfg(not(feature = "dev-surfaces"))]
    None
}
