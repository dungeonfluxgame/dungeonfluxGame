use std::sync::Mutex;

use serde_json::json;

use df_campaign::table_link::descriptor::{ProviderCapability, ProviderGrant};

use crate::credentials::{HostCredentials, install, key};

/// The installed slot is the process's: these tests take turns.
static TURN: Mutex<()> = Mutex::new(());

const TEXT_KEY: &str = "text-key-canary-0001";
const FAL_KEY: &str = "fal-key-canary-0002";

fn grant() -> ProviderGrant {
    serde_json::from_value(json!({
        "selection": [
            {"capability": "text", "provider": "api", "model": "m"},
            {"capability": "image", "provider": "fal", "model": "f"},
            {"capability": "voice", "provider": "eleven", "model": "v"},
        ],
        "keys": [
            {"provider": "api", "key": TEXT_KEY},
            {"provider": "fal", "key": FAL_KEY},
        ],
    }))
    .expect("a provider grant")
}

#[test]
fn a_descriptor_gives_a_key_to_each_capability_it_chose_and_keyed_and_to_no_other() {
    let credentials = HostCredentials::from_grant(&grant());
    let text = credentials.key(ProviderCapability::Text).expect("text");
    assert_eq!(text.expose(), TEXT_KEY);
    let image = credentials.key(ProviderCapability::Image).expect("image");
    assert_eq!(image.expose(), FAL_KEY);
    // Chosen but not keyed, and not chosen: unavailable, never a key of another provider.
    for capability in [
        ProviderCapability::Voice,
        ProviderCapability::Music,
        ProviderCapability::Speech,
    ] {
        assert!(credentials.key(capability).is_none(), "{capability:?}");
    }
}

#[test]
fn the_debug_of_credentials_names_the_keyed_capabilities_and_no_key() {
    let shown = format!("{:?}", HostCredentials::from_grant(&grant()));
    assert!(shown.contains("text") && shown.contains("image"));
    assert!(!shown.contains(TEXT_KEY) && !shown.contains(FAL_KEY));
}

#[test]
fn installed_credentials_answer_for_the_host_and_are_removed_when_it_stops() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let held = install(HostCredentials::from_grant(&grant()));
    assert_eq!(
        key(ProviderCapability::Text)
            .expect("the text key")
            .as_str(),
        TEXT_KEY
    );
    // Installed credentials answer alone: a capability they lack has no key, whatever the
    // environment holds.
    assert!(key(ProviderCapability::Voice).is_none());
    drop(held);
    // The production build then has no key at all (the development build may read its
    // environment).
    #[cfg(not(feature = "dev-surfaces"))]
    assert!(key(ProviderCapability::Text).is_none());
}

#[test]
fn a_host_that_stopped_does_not_remove_the_credentials_of_the_one_that_replaced_it() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let first = install(HostCredentials::from_grant(&grant()));
    let second = install(HostCredentials::from_grant(&grant()));
    drop(first);
    assert!(
        key(ProviderCapability::Text).is_some(),
        "the second host's keys stand"
    );
    drop(second);
    #[cfg(not(feature = "dev-surfaces"))]
    assert!(key(ProviderCapability::Text).is_none());
}
