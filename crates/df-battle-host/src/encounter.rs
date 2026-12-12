//! Dynamic scene-matched SRD 5.2.1 encounter contracts and catalog validation.
//!
//! Validates every `srd_statblock_id` against the 330 SRD 5.2.1 stat blocks loaded from
//! `assets/battle/data/monsters/cr_*.lua`, expands counted groups into concrete combatant entries
//! for `scripts/encounter.lua`, and sanitizes same-origin [`CombatantVisual`] URLs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use df_battlefield::models::{AnimStyle, SrdClass, SrdSpecies};
use df_battlefield::wire::CombatantVisual;

/// Maximum enemies instantiated for one dynamic encounter (keeps turn pacing readable).
pub const MAXIMUM_DYNAMIC_ENEMIES: usize = 12;
/// Maximum allied narrative NPCs instantiated for one dynamic encounter.
pub const MAXIMUM_DYNAMIC_ALLIES: usize = 6;
/// Maximum combatant count per single enemy template entry.
const MAXIMUM_ENEMY_GROUP_COUNT: u8 = 8;
/// Fallback SRD 5.2.1 stat block for an enemy when an unknown id is supplied.
pub const FALLBACK_ENEMY_STATBLOCK: &str = "bandit";
/// Fallback SRD 5.2.1 stat block for an ally when an unknown id is supplied.
pub const FALLBACK_ALLY_STATBLOCK: &str = "guard";
/// Maximum byte length of a sanitized same-origin visual URL.
const MAXIMUM_VISUAL_URL_BYTES: usize = 512;

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Encounter lighting condition matching `assets/battle/rules/init.lua` verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterLighting {
    #[default]
    Bright,
    Dim,
    Darkness,
    Sunlight,
}

impl EncounterLighting {
    pub const ALL: [Self; 4] = [Self::Bright, Self::Dim, Self::Darkness, Self::Sunlight];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Bright => "bright",
            Self::Dim => "dim",
            Self::Darkness => "darkness",
            Self::Sunlight => "sunlight",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.key() == key)
    }
}

/// Encounter surprise posture mapped to `rules/init.lua`'s `surprised_side`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterSurprise {
    #[default]
    None,
    PartySurprised,
    EnemiesSurprised,
}

impl EncounterSurprise {
    pub const ALL: [Self; 3] = [Self::None, Self::PartySurprised, Self::EnemiesSurprised];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PartySurprised => "party_surprised",
            Self::EnemiesSurprised => "enemies_surprised",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.key() == key)
    }

    /// Maps to `rules/init.lua`'s `surprised_side` (`"heroes"`, `"enemies"`, or `None`).
    #[must_use]
    pub fn surprised_side(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::PartySurprised => Some("heroes"),
            Self::EnemiesSurprised => Some("enemies"),
        }
    }
}

/// One enemy entry in a [`DynamicEncounter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicEnemy {
    /// Optional explicit combatant id (when omitted or duplicated, a slugged id is derived).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Display name shown on the battlefield and turn ladder (e.g. `"Orrin Pike"`).
    pub name: String,
    /// SRD 5.2.1 stat block id from `assets/battle/data/monsters/cr_*.lua`.
    pub srd_statblock_id: String,
    /// How many instances to spawn (defaults to 1, clamped to `1..=8`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u8>,
    /// Optional HP override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hp: Option<i64>,
    /// Optional AC override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ac: Option<i64>,
    /// Optional tactical starting zone (`frontline`, `flank_north`, `flank_south`,
    /// `midground_center`, `backline`, `backline_cover`, `ambush_behind`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_zone: Option<String>,
}

/// One allied narrative NPC entry in a [`DynamicEncounter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicAlly {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub srd_statblock_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ac: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_zone: Option<String>,
}

/// Dynamic scene-matched encounter roster supplied to `POST /battle/launch/{level}`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DynamicEncounter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<EncounterLighting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surprise: Option<EncounterSurprise>,
    #[serde(default)]
    pub enemies: Vec<DynamicEnemy>,
    #[serde(default)]
    pub allies: Vec<DynamicAlly>,
    /// Optional per-combatant portraits and cutout standees keyed by combatant id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub visuals: BTreeMap<String, CombatantVisual>,
}

/// SRD 5.2.1 monster ids loaded from `assets/battle/data/monsters/cr_*.lua`.
#[derive(Debug, Clone, Default)]
pub struct SrdMonsterCatalog {
    ids: BTreeSet<String>,
}

impl SrdMonsterCatalog {
    /// Reads every `cr_*.lua` band file under `assets_root/data/monsters` and collects the exact
    /// top-level SRD 5.2.1 stat block identifiers.
    #[must_use]
    pub fn load(assets_root: &Path) -> Self {
        let dir = assets_root.join("data").join("monsters");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Self::default();
        };
        let mut ids = BTreeSet::new();
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !name.starts_with("cr_") || !name.ends_with(".lua") {
                continue;
            }
            if let Ok(source) = std::fs::read_to_string(entry.path()) {
                parse_monster_ids_from_lua(&source, &mut ids);
            }
        }
        Self { ids }
    }

    #[must_use]
    pub fn from_ids<I: IntoIterator<Item = String>>(ids: I) -> Self {
        Self {
            ids: ids.into_iter().collect(),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Resolves `requested` against the SRD 5.2.1 catalog, falling back to `fallback` (or
    /// `"bandit"` / `"guard"`) when an unknown stat block id is supplied.
    #[must_use]
    pub fn resolve_or_fallback(&self, requested: &str, fallback: &str) -> (String, bool) {
        let clean = requested.trim();
        if self.ids.is_empty() {
            let chosen = if clean.is_empty() { fallback } else { clean };
            return (chosen.to_owned(), !clean.is_empty());
        }
        if self.ids.contains(clean) {
            return (clean.to_owned(), true);
        }
        if self.ids.contains(fallback) {
            return (fallback.to_owned(), false);
        }
        if self.ids.contains(FALLBACK_ENEMY_STATBLOCK) {
            return (FALLBACK_ENEMY_STATBLOCK.to_owned(), false);
        }
        if self.ids.contains(FALLBACK_ALLY_STATBLOCK) {
            return (FALLBACK_ALLY_STATBLOCK.to_owned(), false);
        }
        let first = self
            .ids
            .iter()
            .next()
            .cloned()
            .unwrap_or_else(|| fallback.to_owned());
        (first, false)
    }
}

fn parse_monster_ids_from_lua(source: &str, out: &mut BTreeSet<String>) {
    let mut in_table = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if !in_table {
            if trimmed == "return {" {
                in_table = true;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("    ")
            && !rest.starts_with(' ')
            && let Some((lhs, rhs)) = rest.split_once(" = {")
            && rhs.trim().is_empty()
            && is_lua_identifier(lhs)
        {
            out.insert(lhs.to_owned());
        }
    }
}

fn is_lua_identifier(text: &str) -> bool {
    let mut bytes = text.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_lowercase() || first == b'_')
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Converts a display name into a clean lowercase ASCII combatant id slug.
#[must_use]
pub fn slugify_combatant_id(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_sep = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_sep = false;
        } else if !last_sep {
            out.push('_');
            last_sep = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.chars().take(40).collect()
    }
}

/// Validates and compiles a [`DynamicEncounter`] into the normalized JSON table consumed by
/// `assets/battle/scripts/encounter.lua`, logging a warning whenever an unknown SRD stat block id
/// falls back safely. Returns `None` when `encounter` has zero enemies.
#[must_use]
pub fn compile_encounter_for_lua(
    encounter: &DynamicEncounter,
    catalog: &SrdMonsterCatalog,
    level: &str,
) -> Option<Value> {
    if encounter.enemies.is_empty() {
        return None;
    }
    let mut used_ids = BTreeSet::new();
    let mut enemies_out = Vec::new();
    for enemy in &encounter.enemies {
        if enemies_out.len() >= MAXIMUM_DYNAMIC_ENEMIES {
            break;
        }
        let (kind, matched) =
            catalog.resolve_or_fallback(&enemy.srd_statblock_id, FALLBACK_ENEMY_STATBLOCK);
        if !matched {
            record(format!(
                "BATTLE encounter_unknown_statblock level={level} side=enemies requested={} \
                 fallback={kind}",
                crate::routes::sanitize_log_token(&enemy.srd_statblock_id)
            ));
        }
        let count = enemy.count.unwrap_or(1).clamp(1, MAXIMUM_ENEMY_GROUP_COUNT);
        let display_base = enemy.name.trim();
        let display_base = if display_base.is_empty() {
            kind.as_str()
        } else {
            display_base
        };
        let id_base = enemy
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| slugify_combatant_id(display_base, &kind));
        for idx in 1..=count {
            if enemies_out.len() >= MAXIMUM_DYNAMIC_ENEMIES {
                break;
            }
            let base_candidate = if count == 1 {
                id_base.clone()
            } else {
                format!("{id_base}_{idx}")
            };
            let id = allocate_unique_id(&base_candidate, &mut used_ids);
            let label = if count == 1 {
                display_base.to_owned()
            } else {
                format!("{display_base} {idx}")
            };
            let mut entry = serde_json::Map::new();
            entry.insert("id".to_owned(), json!(id));
            entry.insert("name".to_owned(), json!(label));
            entry.insert("kind".to_owned(), json!(kind));
            if let Some(hp) = enemy.hp.filter(|&hp| hp > 0) {
                entry.insert("hp".to_owned(), json!(hp));
            }
            if let Some(ac) = enemy.ac.filter(|&ac| ac > 0) {
                entry.insert("ac".to_owned(), json!(ac));
            }
            if let Some(zone) = enemy
                .starting_zone
                .as_deref()
                .map(str::trim)
                .filter(|z| !z.is_empty())
            {
                entry.insert("starting_zone".to_owned(), json!(zone));
            }
            enemies_out.push(Value::Object(entry));
        }
    }
    if enemies_out.is_empty() {
        return None;
    }

    let mut allies_out = Vec::new();
    for ally in &encounter.allies {
        if allies_out.len() >= MAXIMUM_DYNAMIC_ALLIES {
            break;
        }
        let (kind, matched) =
            catalog.resolve_or_fallback(&ally.srd_statblock_id, FALLBACK_ALLY_STATBLOCK);
        if !matched {
            record(format!(
                "BATTLE encounter_unknown_statblock level={level} side=allies requested={} \
                 fallback={kind}",
                crate::routes::sanitize_log_token(&ally.srd_statblock_id)
            ));
        }
        let display = ally.name.trim();
        let display = if display.is_empty() {
            kind.as_str()
        } else {
            display
        };
        let id_base = ally
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| slugify_combatant_id(display, &kind));
        let id = allocate_unique_id(&id_base, &mut used_ids);
        let mut entry = serde_json::Map::new();
        entry.insert("id".to_owned(), json!(id));
        entry.insert("name".to_owned(), json!(display));
        entry.insert("kind".to_owned(), json!(kind));
        entry.insert("ally".to_owned(), json!(true));
        if let Some(role) = ally
            .role
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
        {
            entry.insert("role".to_owned(), json!(role));
        }
        if let Some(hp) = ally.hp.filter(|&hp| hp > 0) {
            entry.insert("hp".to_owned(), json!(hp));
        }
        if let Some(ac) = ally.ac.filter(|&ac| ac > 0) {
            entry.insert("ac".to_owned(), json!(ac));
        }
        if let Some(zone) = ally
            .starting_zone
            .as_deref()
            .map(str::trim)
            .filter(|z| !z.is_empty())
        {
            entry.insert("starting_zone".to_owned(), json!(zone));
        }
        allies_out.push(Value::Object(entry));
    }

    let lighting = encounter.lighting.unwrap_or(EncounterLighting::Bright);
    let surprise = encounter.surprise.unwrap_or(EncounterSurprise::None);
    let mut table = serde_json::Map::new();
    if let Some(title) = encounter
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        table.insert("title".to_owned(), json!(title));
    }
    table.insert("lighting".to_owned(), json!(lighting.key()));
    table.insert("surprise".to_owned(), json!(surprise.key()));
    if let Some(side) = surprise.surprised_side() {
        table.insert("surprised_side".to_owned(), json!(side));
    }
    table.insert("enemies".to_owned(), Value::Array(enemies_out));
    if !allies_out.is_empty() {
        table.insert("allies".to_owned(), Value::Array(allies_out));
    }
    Some(Value::Object(table))
}

fn allocate_unique_id(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    for suffix in 2_u32..=999 {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    format!("{base}_extra")
}

/// Validates that a visual URL is a safe same-origin relative path (never external scheme,
/// protocol-relative `//`, traversal `..`, quotes, whitespace, or control chars).
#[must_use]
pub fn sanitize_same_origin_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAXIMUM_VISUAL_URL_BYTES
        || !trimmed.starts_with('/')
        || trimmed.starts_with("//")
        || trimmed.contains("..")
        || trimmed.bytes().any(|b| {
            b.is_ascii_control()
                || b.is_ascii_whitespace()
                || matches!(b, b'"' | b'\'' | b'(' | b')' | b'<' | b'>' | b'\\')
        })
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Sanitizes a [`CombatantVisual`] map, dropping any unsafe URLs or unknown closed animation keys.
#[must_use]
pub fn sanitize_visuals(
    raw: BTreeMap<String, CombatantVisual>,
) -> BTreeMap<String, CombatantVisual> {
    let mut out = BTreeMap::new();
    for (id, visual) in raw {
        let clean_id = id.trim();
        if clean_id.is_empty() {
            continue;
        }
        let cleaned = CombatantVisual {
            portrait_url: visual
                .portrait_url
                .as_deref()
                .and_then(sanitize_same_origin_url),
            standee_url: visual
                .standee_url
                .as_deref()
                .and_then(sanitize_same_origin_url),
            visual_condition: visual
                .visual_condition
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(|c| c.chars().take(120).collect()),
            model_url: visual
                .model_url
                .as_deref()
                .and_then(sanitize_same_origin_url),
            class_id: visual
                .class_id
                .as_deref()
                .and_then(SrdClass::from_key)
                .map(|class| class.key().to_owned()),
            species_id: visual
                .species_id
                .as_deref()
                .and_then(SrdSpecies::from_key)
                .map(|species| species.key().to_owned()),
            anim_style: visual
                .anim_style
                .as_deref()
                .and_then(AnimStyle::from_key)
                .map(|style| style.key().to_owned()),
            loadout: visual
                .loadout
                .as_ref()
                .and_then(df_battlefield::weapons::sanitize_loadout),
        };
        if !cleaned.is_empty() {
            out.insert(clean_id.to_owned(), cleaned);
        }
    }
    out
}
