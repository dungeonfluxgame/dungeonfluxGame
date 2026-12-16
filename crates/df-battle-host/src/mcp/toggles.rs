//! Thread-safe live battle toggle registry ([`ToggleRegistry`]) with bounded custom toggles.
use std::collections::BTreeMap;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

/// Maximum number of custom (non-built-in) toggles allowed in [`ToggleRegistry`].
pub const MAX_CUSTOM_TOGGLES: usize = 128;
/// Maximum byte length of a toggle key.
pub const MAX_TOGGLE_KEY_LEN: usize = 64;
/// Maximum byte length of a toggle category.
pub const MAX_TOGGLE_CATEGORY_LEN: usize = 64;
/// Maximum byte length of a toggle description.
pub const MAX_TOGGLE_DESCRIPTION_LEN: usize = 256;

/// One feature/runtime toggle stored in [`ToggleRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToggleEntry {
    pub key: String,
    pub enabled: bool,
    pub category: String,
    pub description: String,
    pub built_in: bool,
}

/// Why a [`ToggleRegistry`] mutation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToggleError {
    InvalidKey,
    TooLong { field: &'static str, max: usize },
    InvalidField(&'static str),
    LimitReached(usize),
    AlreadyExists(String),
    NotFound(String),
}

impl std::fmt::Display for ToggleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidKey => {
                formatter.write_str("toggle key must be non-empty without whitespace")
            }
            Self::TooLong { field, max } => {
                write!(formatter, "toggle {field} exceeds maximum length of {max}")
            }
            Self::InvalidField(field) => {
                write!(
                    formatter,
                    "toggle {field} contains invalid control characters"
                )
            }
            Self::LimitReached(max) => {
                write!(formatter, "custom toggle limit reached ({max})")
            }
            Self::AlreadyExists(key) => write!(formatter, "toggle '{key}' already exists"),
            Self::NotFound(key) => write!(formatter, "toggle '{key}' not found"),
        }
    }
}

impl std::error::Error for ToggleError {}

/// Thread-safe registry of live battle toggles and dynamic user/agent toggles.
pub struct ToggleRegistry {
    toggles: RwLock<BTreeMap<String, ToggleEntry>>,
}

impl Default for ToggleRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToggleRegistry {
    /// Creates the registry pre-populated with all built-in live battle toggles.
    pub fn new() -> Self {
        let mut map = BTreeMap::new();
        for (key, enabled, category, description) in [
            (
                "paused",
                false,
                "battle",
                "Pause or resume paced ticks across active battle arenas",
            ),
            (
                "narration_enabled",
                true,
                "narration",
                "Enable DM narration cues during live combat",
            ),
            (
                "grpc_streaming",
                true,
                "transport",
                "Enable live gRPC-over-WebSocket WatchBattle and WatchHand streams",
            ),
            (
                "audio_enabled",
                true,
                "audio",
                "Enable battle music and audio cue playback",
            ),
            (
                "fog_of_war",
                true,
                "battle",
                "Enforce server-authoritative 3D line-of-sight fog of war and enemy hiding",
            ),
            (
                "gauntlet_auto_advance",
                false,
                "gauntlet",
                "Automatically advance to the next gauntlet wave on hero victory",
            ),
            (
                "show_debug_telemetry",
                false,
                "diagnostics",
                "Expose verbose debug telemetry in battle views and logs",
            ),
        ] {
            map.insert(
                key.to_owned(),
                ToggleEntry {
                    key: key.to_owned(),
                    enabled,
                    category: category.to_owned(),
                    description: description.to_owned(),
                    built_in: true,
                },
            );
        }
        Self {
            toggles: RwLock::new(map),
        }
    }

    /// Lists all toggles sorted by key, optionally filtered by `category`.
    pub fn list(&self, category: Option<&str>) -> Vec<ToggleEntry> {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .values()
            .filter(|entry| category.is_none_or(|cat| entry.category.eq_ignore_ascii_case(cat)))
            .cloned()
            .collect()
    }

    /// Reads one toggle by `key`.
    pub fn get(&self, key: &str) -> Option<ToggleEntry> {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(key).cloned()
    }

    /// Returns whether `key` exists and is enabled.
    pub fn is_enabled(&self, key: &str) -> bool {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(key).is_some_and(|entry| entry.enabled)
    }

    /// Creates a new custom toggle; rejects empty, duplicate, oversized, or excessive keys.
    pub fn create(
        &self,
        key: String,
        enabled: bool,
        category: String,
        description: String,
    ) -> Result<ToggleEntry, ToggleError> {
        let key = key.trim().to_owned();
        if key.is_empty() || key.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
            return Err(ToggleError::InvalidKey);
        }
        if key.len() > MAX_TOGGLE_KEY_LEN {
            return Err(ToggleError::TooLong {
                field: "key",
                max: MAX_TOGGLE_KEY_LEN,
            });
        }
        let category_trimmed = category.trim();
        if category_trimmed.len() > MAX_TOGGLE_CATEGORY_LEN {
            return Err(ToggleError::TooLong {
                field: "category",
                max: MAX_TOGGLE_CATEGORY_LEN,
            });
        }
        if category_trimmed.chars().any(char::is_control) {
            return Err(ToggleError::InvalidField("category"));
        }
        if description.len() > MAX_TOGGLE_DESCRIPTION_LEN {
            return Err(ToggleError::TooLong {
                field: "description",
                max: MAX_TOGGLE_DESCRIPTION_LEN,
            });
        }
        if description.chars().any(char::is_control) {
            return Err(ToggleError::InvalidField("description"));
        }
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.contains_key(&key) {
            return Err(ToggleError::AlreadyExists(key));
        }
        let custom_count = guard.values().filter(|entry| !entry.built_in).count();
        if custom_count >= MAX_CUSTOM_TOGGLES {
            return Err(ToggleError::LimitReached(MAX_CUSTOM_TOGGLES));
        }
        let entry = ToggleEntry {
            key: key.clone(),
            enabled,
            category: if category_trimmed.is_empty() {
                "custom".to_owned()
            } else {
                category_trimmed.to_owned()
            },
            description,
            built_in: false,
        };
        guard.insert(key, entry.clone());
        Ok(entry)
    }

    /// Updates `enabled`, `description`, and/or `category` of an existing toggle.
    /// Returns `(updated_entry, previous_enabled)`.
    pub fn update(
        &self,
        key: &str,
        enabled: Option<bool>,
        description: Option<String>,
        category: Option<String>,
    ) -> Result<(ToggleEntry, bool), ToggleError> {
        if let Some(ref desc) = description {
            if desc.len() > MAX_TOGGLE_DESCRIPTION_LEN {
                return Err(ToggleError::TooLong {
                    field: "description",
                    max: MAX_TOGGLE_DESCRIPTION_LEN,
                });
            }
            if desc.chars().any(char::is_control) {
                return Err(ToggleError::InvalidField("description"));
            }
        }
        if let Some(ref cat) = category {
            let trimmed = cat.trim();
            if trimmed.len() > MAX_TOGGLE_CATEGORY_LEN {
                return Err(ToggleError::TooLong {
                    field: "category",
                    max: MAX_TOGGLE_CATEGORY_LEN,
                });
            }
            if trimmed.chars().any(char::is_control) {
                return Err(ToggleError::InvalidField("category"));
            }
        }
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = guard.get_mut(key) else {
            return Err(ToggleError::NotFound(key.to_owned()));
        };
        let previous = entry.enabled;
        if let Some(enabled) = enabled {
            entry.enabled = enabled;
        }
        if let Some(description) = description {
            entry.description = description;
        }
        if let Some(category) = category
            && !category.trim().is_empty()
        {
            entry.category = category.trim().to_owned();
        }
        Ok((entry.clone(), previous))
    }

    /// Updates a toggle's `enabled` state silently when driven from non-MCP routes (for example,
    /// dev pause).
    pub fn set_enabled_if_present(&self, key: &str, enabled: bool) {
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get_mut(key) {
            entry.enabled = enabled;
        }
    }

    /// Deletes a toggle by `key`, returning the removed entry.
    pub fn delete(&self, key: &str) -> Result<ToggleEntry, ToggleError> {
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .remove(key)
            .ok_or_else(|| ToggleError::NotFound(key.to_owned()))
    }
}
