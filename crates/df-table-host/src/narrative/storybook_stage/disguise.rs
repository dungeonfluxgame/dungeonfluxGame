//! Visual disguise/illusion state registry for staged TV storybook actors (`V41`, `V46`).

use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Maximum tracked actor disguise overrides in process-wide state so stale entries cannot grow
/// unbounded across long-running host sessions.
const MAX_DISGUISED_ACTORS: usize = 256;

/// Process-wide registry of actor keys currently under an active visual disguise effect (e.g.
/// `Disguise Self`), allowing callers such as `turn_loop.rs` to toggle the TV arcane shimmer
/// indicator without coupling directly to stage internals (`V41`, `V46`).
static DISGUISED_ACTORS: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();

fn disguised_actor_registry() -> &'static Mutex<BTreeSet<String>> {
    DISGUISED_ACTORS.get_or_init(|| Mutex::new(BTreeSet::new()))
}

fn insert_bounded(registry: &mut BTreeSet<String>, normalized: String) {
    if !registry.contains(&normalized) {
        while registry.len() >= MAX_DISGUISED_ACTORS {
            registry.pop_first();
        }
        registry.insert(normalized);
    }
}

#[must_use]
pub(super) fn normalize_actor_key(actor_key: &str) -> String {
    actor_key.trim().to_ascii_lowercase()
}

/// Marks or clears `actor_key` as visually disguised on the live TV storybook stage (`V41`, `V46`).
pub(crate) fn set_actor_disguised(actor_key: &str, disguised: bool) {
    let normalized = normalize_actor_key(actor_key);
    if normalized.is_empty() {
        return;
    }
    let mut guard = disguised_actor_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if disguised {
        insert_bounded(&mut guard, normalized);
    } else {
        guard.remove(&normalized);
    }
}

/// Returns `true` when `actor_key` is currently marked as visually disguised (`V41`, `V46`).
#[must_use]
pub(crate) fn is_actor_disguised(actor_key: &str) -> bool {
    let normalized = normalize_actor_key(actor_key);
    if normalized.is_empty() {
        return false;
    }
    disguised_actor_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&normalized)
}

/// Clears all tracked actor disguise overrides (e.g. on session reset).
pub(crate) fn clear_disguised_actors() {
    disguised_actor_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// Clears all tracked actor disguise overrides so session resets cleanly wipe process-level state.
#[allow(
    dead_code,
    reason = "session reset helper for process-wide disguise registry"
)]
pub(crate) fn clear_all_disguises() {
    clear_disguised_actors();
}

/// Pure presentational helper checking whether a server-authored `visual_condition` tag describes
/// an active disguise/illusion appearance (`V41`, `V46`).
#[must_use]
pub(crate) fn visual_condition_indicates_disguise(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    lower.contains("disguis") || lower.contains("illusion") || lower.contains("glamour")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{MAX_DISGUISED_ACTORS, insert_bounded};

    #[test]
    fn disguise_registry_enforces_bounded_cap() {
        let mut set = BTreeSet::new();
        for idx in 0..(MAX_DISGUISED_ACTORS + 16) {
            insert_bounded(&mut set, format!("actor-{idx:04}"));
        }
        assert_eq!(set.len(), MAX_DISGUISED_ACTORS);
        assert!(set.contains(&format!("actor-{:04}", MAX_DISGUISED_ACTORS + 15)));
    }
}
