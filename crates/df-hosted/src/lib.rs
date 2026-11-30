//! Hosted account composition. Domain services retain authority; unavailable owner ports refuse.
#![forbid(unsafe_code)]
#![cfg(not(target_arch = "wasm32"))]

mod account_records;
mod campaign_accounts;
mod campaign_funding;
mod campaign_media;
mod campaign_sessions;
mod campaign_views;
mod campaigns;
mod checkout;
pub mod config;
mod database;
mod draft_images;
#[cfg(test)]
#[path = "integration/draft_images_tests.rs"]
mod draft_images_tests;
mod finance;
mod mail;
mod operators;
mod ports;
pub mod table_placement;
mod table_placement_stub;

mod account_closure;
mod accounts_gate;
#[allow(
    dead_code,
    reason = "unchanged staged S1 adapter includes two unused private queries; remove when its owning crate exports it"
)]
#[path = "../../df-persistence/src/campaign_store/mod.rs"]
pub mod campaign_store;
mod runtime;
pub mod staff_command;
mod support_ingest;
mod telemetry;

pub use runtime::{Hosted, OpenError};

#[cfg(test)]
mod journey_tests;

mod draft_composition;
