//! Faithful in-memory fakes for tests: an `AccountStore` with the same uniqueness, revision,
//! single-use and scoping rules as the PostgreSQL adapter (both pass `contract`), and a mail
//! sender that records messages. Not for production.

mod account_store;
mod credentials;
mod identities;
mod identity_provider;
mod lifecycle;
mod mail;
mod moderation;
mod oauth;
mod operators;
mod state;
#[cfg(test)]
mod tests;

pub use identity_provider::FakeIdentityProvider;
pub use mail::{NoMoneyHeld, RecordingMail};
pub use operators::MemoryOperatorStore;
pub use state::{CampaignSeed, CampaignSeeding, MemoryAccountStore};
