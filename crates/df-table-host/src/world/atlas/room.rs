//! Room blueprints, persistent room state, scene-plate continuity, and NPC portrait/condition tracking.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::error::AtlasError;
use super::types::{
    AtlasNpc, CachedPlate, MAXIMUM_BLUEPRINT_FEATURES, MAXIMUM_NPCS_PER_PLACE,
    MAXIMUM_OCCUPANTS_PER_ROOM, MAXIMUM_ROOM_STATE_CHANGES, MAXIMUM_TRACKED_NPC_CONDITIONS,
    MAXIMUM_ZONES_PER_ROOM, PlaceNode, WorldAtlas, impl_closed_keys, is_valid_atlas_id,
    normalize_optional_text, push_unique_ci, trimmed_nonempty, validate_id,
};

/// Closed screen-space anchor used by [`RoomZone`] so scene plates keep furniture and exits
/// visually anchored across turns and revisits (`ALPHA-063`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenPosition {
    Left,
    Center,
    Right,
    Foreground,
    Midground,
    Background,
}

impl_closed_keys!(
    ScreenPosition,
    6,
    [
        (Left, "left"),
        (Center, "center"),
        (Right, "right"),
        (Foreground, "foreground"),
        (Midground, "midground"),
        (Background, "background"),
    ]
);

/// Fixed spatial zone or affordance inside a room blueprint (counter, hearth, doorway, stairs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomZone {
    pub id: String,
    pub name: String,
    pub screen_position: ScreenPosition,
    pub description: String,
}

/// Canonical write-once room layout designed by the Storyteller on first visit (`ALPHA-063`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomBlueprint {
    pub architecture: String,
    pub lighting: String,
    pub palette: String,
    pub entry_threshold: String,
    #[serde(default)]
    pub zones: Vec<RoomZone>,
    /// Additive architectural features revealed after initial blueprint lock (e.g. a hidden
    /// trapdoor behind the hearth) so they persist visually without altering core room geometry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered_features: Vec<String>,
}

impl RoomBlueprint {
    /// Appends a newly revealed architectural feature to `discovered_features` without mutating
    /// the locked base architecture, lighting, or palette. Deduplicates case-insensitively and
    /// enforces [`MAXIMUM_BLUEPRINT_FEATURES`]. Returns `true` when newly recorded.
    pub fn append_feature(&mut self, feature: String) -> bool {
        push_unique_ci(
            &mut self.discovered_features,
            &feature,
            Some(MAXIMUM_BLUEPRINT_FEATURES),
        )
    }

    /// Appends a newly discovered spatial [`RoomZone`] to `zones`, enforcing
    /// [`MAXIMUM_ZONES_PER_ROOM`], valid canonical `zone.id`, non-empty `zone.name`, and id/name
    /// deduplication. Returns `true` when newly recorded.
    pub fn append_zone(&mut self, zone: RoomZone) -> bool {
        if self.zones.len() >= MAXIMUM_ZONES_PER_ROOM {
            return false;
        }
        let id = zone.id.trim().to_owned();
        let name = zone.name.trim().to_owned();
        let description = zone.description.trim().to_owned();
        if !is_valid_atlas_id(&id) || name.is_empty() {
            return false;
        }
        if self
            .zones
            .iter()
            .any(|existing| existing.id == id || existing.name.eq_ignore_ascii_case(&name))
        {
            return false;
        }
        self.zones.push(RoomZone {
            id,
            name,
            screen_position: zone.screen_position,
            description,
        });
        true
    }
}

/// Anchored NPC currently occupying a zone inside a room (`ALPHA-063`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomOccupant {
    pub name: String,
    pub look: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_gender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_age: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_media: Option<String>,
    pub zone_id: String,
    pub activity: String,
}

/// Server-tracked party staging posture inside a room (`ALPHA-062`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PartyStaging {
    /// Default for voluntary arrivals: standing at the room's opening to observe and choose.
    Threshold { entrance: String },
    /// Voluntary in-room positioning chosen by the players.
    InZone { zone_id: String, posture: String },
    /// Storyteller-authored involuntary world event (ambush, interception, teleport/abduction).
    ForcedEvent { description: String },
}

/// Persistent mutable state of a room paired with its locked [`RoomBlueprint`] (`ALPHA-063`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomState {
    pub party_staging: PartyStaging,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub occupants: Vec<RoomOccupant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_changes: Vec<String>,
}

/// Single occupant upsert or removal inside a [`RoomStateDelta`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum OccupantDelta {
    Upsert {
        name: String,
        look: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice_gender: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice_age: Option<String>,
        zone_id: String,
        activity: String,
    },
    Remove {
        name: String,
    },
}

/// Compact per-turn delta applied to a place's [`RoomState`] (`ALPHA-063`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomStateDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party_staging: Option<PartyStaging>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub occupant_updates: Vec<OccupantDelta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_changes_added: Vec<String>,
    #[serde(default)]
    pub plate_dirty: bool,
}

/// Returns a compact, filename-safe room slug used to scope scene-plate media files to a single
/// place (`ALPHA-128`).
#[must_use]
pub(crate) fn plate_place_slug(place_id: &str) -> String {
    let slug: String = place_id
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(24)
        .collect();
    if slug.is_empty() {
        "room".to_owned()
    } else {
        slug
    }
}

fn plate_stem(media: &str) -> &str {
    let trimmed = media.trim();
    trimmed.rsplit_once('.').map_or(trimmed, |(base, _)| base)
}

/// Detects legacy un-timestamped multi-session plate names (`plate-<8hex>-<kind>-<ordinal>.png`)
/// whose in-memory ordinal reset to `1` across container deploys and could overwrite earlier
/// rooms' anchor plates (`ALPHA-128`).
#[must_use]
pub(crate) fn is_legacy_colliding_plate_name(media: &str) -> bool {
    let parts: Vec<&str> = plate_stem(media).split('-').collect();
    parts.len() == 4
        && parts[0] == "plate"
        && parts[1].len() == 8
        && parts[1].bytes().all(|byte| byte.is_ascii_hexdigit())
        && matches!(parts[2], "opening" | "turn" | "clock")
        && !parts[3].is_empty()
        && parts[3].bytes().all(|byte| byte.is_ascii_digit())
}

/// Verifies that `media` is neither a legacy restart-colliding plate filename nor a room-scoped
/// plate belonging to a different `place_id` (`ALPHA-128`).
#[must_use]
pub(crate) fn plate_media_matches_place(media: &str, place_id: &str) -> bool {
    if is_legacy_colliding_plate_name(media) {
        return false;
    }
    if place_id.trim().is_empty() {
        return true;
    }
    let parts: Vec<&str> = plate_stem(media).split('-').collect();
    if parts.first() == Some(&"plate") && parts.len() >= 5 {
        let ordinal = parts[parts.len() - 1];
        let epoch_secs = parts[parts.len() - 2];
        let embedded_slug = parts[parts.len() - 3];
        if !ordinal.is_empty()
            && ordinal.bytes().all(|byte| byte.is_ascii_digit())
            && epoch_secs.len() >= 9
            && epoch_secs.bytes().all(|byte| byte.is_ascii_digit())
        {
            return embedded_slug == plate_place_slug(place_id);
        }
    }
    true
}

impl WorldAtlas {
    /// Stores a fresh rendered scene plate on `place_id`, clearing its `dirty` flag.
    pub fn record_plate(
        &mut self,
        place_id: &str,
        media: impl Into<String>,
        has_layout: bool,
        turn: u64,
    ) -> Result<(), AtlasError> {
        let media = media.into();
        if media.trim().is_empty() {
            return Err(AtlasError::EmptyMedia);
        }
        let node = self.require_node_mut(place_id)?;
        let trimmed = media.trim().to_owned();
        let anchor_media = node
            .cached_plate
            .as_ref()
            .and_then(|existing| {
                existing
                    .anchor_media
                    .as_deref()
                    .filter(|name| {
                        !name.trim().is_empty() && plate_media_matches_place(name, place_id)
                    })
                    .or_else(|| {
                        (!existing.media.trim().is_empty()
                            && plate_media_matches_place(&existing.media, place_id))
                        .then_some(existing.media.as_str())
                    })
                    .map(str::to_owned)
            })
            .or_else(|| Some(trimmed.clone()));
        node.cached_plate = Some(CachedPlate {
            media: trimmed,
            anchor_media,
            has_layout,
            captured_turn: turn,
            dirty: false,
        });
        Ok(())
    }

    /// Replaces the persistent NPC roster recorded at `place_id`, bounded to
    /// [`MAXIMUM_NPCS_PER_PLACE`].
    pub fn set_place_npcs(
        &mut self,
        place_id: &str,
        mut npcs: Vec<AtlasNpc>,
    ) -> Result<(), AtlasError> {
        npcs.truncate(MAXIMUM_NPCS_PER_PLACE);
        let node = self.require_node_mut(place_id)?;
        node.npcs = npcs;
        Ok(())
    }

    /// Stores a persistent portrait media filename for `npc_name`, caching it in
    /// `self.npc_portraits` and updating every matching [`RoomOccupant`] and [`AtlasNpc`] across
    /// all regions (`ALPHA-113`). Returns `true` when recorded.
    pub fn set_npc_portrait(&mut self, npc_name: &str, media: String) -> bool {
        let clean_name = npc_name.trim();
        let clean_media = media.trim();
        let Some(slug) = npc_portrait_key(clean_name) else {
            return false;
        };
        if clean_media.is_empty() {
            return false;
        }
        let media_owned = clean_media.to_owned();
        self.npc_portraits.insert(slug.clone(), media_owned.clone());
        for region in self.regions.values_mut() {
            for node in region.nodes.values_mut() {
                if let Some(room_state) = node.room_state.as_mut() {
                    for occ in &mut room_state.occupants {
                        if npc_name_matches(&occ.name, clean_name, &slug) {
                            occ.portrait_media = Some(media_owned.clone());
                        }
                    }
                }
                for npc in &mut node.npcs {
                    if npc_name_matches(&npc.name, clean_name, &slug) {
                        npc.portrait_media = Some(media_owned.clone());
                    }
                }
            }
        }
        true
    }

    /// Looks up the cached persistent portrait media filename for `npc_name` (matching exact
    /// display name or canonical NPC slug; `ALPHA-113`).
    #[must_use]
    pub fn npc_portrait(&self, npc_name: &str) -> Option<&str> {
        let clean_name = npc_name.trim();
        let slug = npc_portrait_key(clean_name)?;
        if let Some(current) = self.current_node()
            && let Some(found) = node_npc_portrait(current, clean_name, &slug)
        {
            return Some(found);
        }
        if let Some(cached) = trimmed_nonempty(self.npc_portraits.get(&slug).map(String::as_str)) {
            return Some(cached);
        }
        if let Some(region) = self.active_region() {
            for node in region.nodes.values() {
                if let Some(found) = node_npc_portrait(node, clean_name, &slug) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// Sets or clears a persistent visual wear/condition string for `npc_name` (keyed by canonical
    /// NPC slug, bounded to [`MAXIMUM_TRACKED_NPC_CONDITIONS`]; `ALPHA-141`).
    pub fn set_npc_visual_condition(&mut self, npc_name: &str, condition: Option<&str>) -> bool {
        let clean_name = npc_name.trim();
        let Some(slug) = npc_portrait_key(clean_name) else {
            return false;
        };
        let normalized = normalize_optional_text(condition);
        let changed = match &normalized {
            Some(text) => {
                let inserted = self
                    .npc_visual_conditions
                    .insert(slug.clone(), text.clone());
                while self.npc_visual_conditions.len() > MAXIMUM_TRACKED_NPC_CONDITIONS {
                    let Some(evict) = self
                        .npc_visual_conditions
                        .keys()
                        .find(|key| key.as_str() != slug.as_str())
                        .cloned()
                    else {
                        break;
                    };
                    self.npc_visual_conditions.remove(&evict);
                }
                inserted.as_deref() != Some(text.as_str())
            }
            None => self.npc_visual_conditions.remove(&slug).is_some(),
        };
        for region in self.regions.values_mut() {
            for node in region.nodes.values_mut() {
                for npc in &mut node.npcs {
                    if npc_name_matches(&npc.name, clean_name, &slug) {
                        npc.visual_condition = normalized.clone();
                    }
                }
            }
        }
        changed
    }

    /// Looks up the active persistent visual condition for `npc_name` (`ALPHA-141`).
    #[must_use]
    pub fn npc_visual_condition(&self, npc_name: &str) -> Option<&str> {
        let slug = npc_portrait_key(npc_name.trim())?;
        trimmed_nonempty(self.npc_visual_conditions.get(&slug).map(String::as_str))
    }

    /// Returns all active NPC visual conditions keyed by canonical NPC slug (`ALPHA-141`).
    #[must_use]
    pub fn npc_visual_conditions(&self) -> &BTreeMap<String, String> {
        &self.npc_visual_conditions
    }

    /// Reconciles an unnamed/placeholder NPC (e.g. `"Woman Beneath the Stall"`) being revealed
    /// under their real name (e.g. `"Nell Bracken"`), migrating cached portrait & visual
    /// condition and renaming or deduplicating occupants across every region (`ALPHA-144`).
    pub fn rename_npc(&mut self, old_name: &str, new_name: &str, new_look: Option<&str>) -> bool {
        let clean_old = old_name.trim();
        let clean_new = new_name.trim();
        let (Some(old_slug), Some(new_slug)) =
            (npc_portrait_key(clean_old), npc_portrait_key(clean_new))
        else {
            return false;
        };
        if old_slug == new_slug && clean_old.eq_ignore_ascii_case(clean_new) {
            return false;
        }
        let clean_look = normalize_optional_text(new_look);
        let mut changed = false;

        if old_slug != new_slug {
            if let Some(portrait) = self.npc_portraits.remove(&old_slug) {
                self.npc_portraits
                    .entry(new_slug.clone())
                    .or_insert(portrait);
                changed = true;
            }
            if let Some(condition) = self.npc_visual_conditions.remove(&old_slug) {
                self.npc_visual_conditions
                    .entry(new_slug.clone())
                    .or_insert(condition);
                changed = true;
            }
        }

        let rename = NpcRename {
            old_name: clean_old,
            old_slug: &old_slug,
            new_name: clean_new,
            new_slug: &new_slug,
            look: clean_look.as_deref(),
            portrait: self.npc_portraits.get(&new_slug).map(String::as_str),
            condition: self
                .npc_visual_conditions
                .get(&new_slug)
                .map(String::as_str),
        };
        let conditions = self.npc_visual_conditions.clone();

        for region in self.regions.values_mut() {
            for node in region.nodes.values_mut() {
                if node.room_state.is_some() {
                    rename_room_occupant(node, &rename, &conditions, &mut changed);
                } else {
                    rename_place_npc(&mut node.npcs, &rename, &mut changed);
                }
            }
        }
        changed
    }

    /// Marks `place_id`'s cached scene plate dirty so the next visit re-renders from it.
    pub fn mark_plate_dirty(&mut self, place_id: &str) -> Result<(), AtlasError> {
        let node = self.require_node_mut(place_id)?;
        if let Some(plate) = node.cached_plate.as_mut() {
            plate.dirty = true;
        }
        Ok(())
    }

    /// Updates `has_layout` on `place_id`'s cached scene plate after background SAM3 scanning.
    pub fn set_plate_has_layout(
        &mut self,
        place_id: &str,
        has_layout: bool,
    ) -> Result<(), AtlasError> {
        let node = self.require_node_mut(place_id)?;
        if let Some(plate) = node.cached_plate.as_mut() {
            plate.has_layout = has_layout;
        }
        Ok(())
    }

    /// Returns `true` when `place_id` exists in the active region and does not yet have a locked
    /// [`RoomBlueprint`].
    #[must_use]
    pub fn needs_room_blueprint(&self, place_id: &str) -> bool {
        self.node(place_id)
            .is_some_and(|node| node.room_blueprint.is_none())
    }

    /// Installs a canonical write-once [`RoomBlueprint`] and initial [`RoomState`] on `place_id`,
    /// mirroring initial occupants into `node.npcs`.
    ///
    /// Returns `Ok(true)` when newly installed, or `Ok(false)` without mutating when `place_id`
    /// already holds a locked blueprint.
    pub fn install_room_blueprint(
        &mut self,
        place_id: &str,
        blueprint: RoomBlueprint,
        initial_state: RoomState,
    ) -> Result<bool, AtlasError> {
        let cached_portraits = self.npc_portraits.clone();
        let conditions = self.npc_visual_conditions.clone();
        let node = self.require_node_mut(place_id)?;
        if node.room_blueprint.is_some() {
            return Ok(false);
        }

        let clean_blueprint = sanitize_room_blueprint(blueprint)?;
        let valid_zones: BTreeSet<&str> = clean_blueprint
            .zones
            .iter()
            .map(|zone| zone.id.as_str())
            .collect();
        let mut clean_state = sanitize_room_state(place_id, initial_state, &valid_zones)?;
        let mut discovered_portraits: Vec<(String, String)> = Vec::new();
        for occ in &mut clean_state.occupants {
            if let Some(slug) = npc_portrait_key(&occ.name) {
                if let Some(media) = occ.portrait_media.as_deref() {
                    discovered_portraits.push((slug, media.to_owned()));
                } else if let Some(cached) = cached_portraits.get(&slug) {
                    occ.portrait_media = Some(cached.clone());
                }
            }
        }
        let mirrored_npcs = mirror_occupants_to_npcs(&clean_state.occupants, &conditions);

        node.room_blueprint = Some(clean_blueprint);
        node.room_state = Some(clean_state);
        if !mirrored_npcs.is_empty() {
            node.npcs = mirrored_npcs;
        }
        for (slug, media) in discovered_portraits {
            self.npc_portraits.entry(slug).or_insert(media);
        }
        Ok(true)
    }

    /// Appends a newly revealed architectural feature to `place_id`'s locked [`RoomBlueprint`]
    /// without altering its base architecture, lighting, or palette, and marks any cached plate
    /// dirty so the next render includes it visually. Returns `true` when newly recorded.
    pub fn append_room_feature(&mut self, place_id: &str, feature: String) -> bool {
        let Some(node) = self.node_mut(place_id) else {
            return false;
        };
        let Some(blueprint) = node.room_blueprint.as_mut() else {
            return false;
        };
        if !blueprint.append_feature(feature) {
            return false;
        }
        if let Some(plate) = node.cached_plate.as_mut() {
            plate.dirty = true;
        }
        true
    }

    /// Atomically applies a [`RoomStateDelta`] to `place_id`, validating `zone_id` references
    /// against any installed [`RoomBlueprint`], mirroring updated occupants into `node.npcs`, and
    /// marking `cached_plate.dirty = true` when `delta.plate_dirty` or non-empty
    /// `state_changes_added` are present.
    pub fn apply_room_state_delta(
        &mut self,
        place_id: &str,
        delta: &RoomStateDelta,
    ) -> Result<(), AtlasError> {
        let cached_portraits = self.npc_portraits.clone();
        let conditions = self.npc_visual_conditions.clone();
        let node = self.require_node_mut(place_id)?;
        let valid_zones: Option<BTreeSet<String>> = node.room_blueprint.as_ref().map(|bp| {
            bp.zones
                .iter()
                .map(|zone| zone.id.clone())
                .collect::<BTreeSet<_>>()
        });

        if let Some(PartyStaging::InZone { zone_id, .. }) = &delta.party_staging {
            validate_zone_ref(place_id, zone_id, valid_zones.as_ref())?;
        }
        for update in &delta.occupant_updates {
            if let OccupantDelta::Upsert { zone_id, .. } = update {
                validate_zone_ref(place_id, zone_id, valid_zones.as_ref())?;
            }
        }

        let default_entrance = node
            .room_blueprint
            .as_ref()
            .map_or("the entrance", |bp| bp.entry_threshold.as_str())
            .to_owned();
        let mut staged = node.room_state.clone().unwrap_or(RoomState {
            party_staging: PartyStaging::Threshold {
                entrance: default_entrance,
            },
            occupants: Vec::new(),
            state_changes: Vec::new(),
        });

        if let Some(staging) = &delta.party_staging {
            staged.party_staging = trim_party_staging(staging.clone());
        }

        let mut occupants_changed = false;
        for update in &delta.occupant_updates {
            match update {
                OccupantDelta::Remove { name } => {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        let before = staged.occupants.len();
                        staged
                            .occupants
                            .retain(|occ| !occ.name.eq_ignore_ascii_case(trimmed));
                        if staged.occupants.len() != before {
                            occupants_changed = true;
                        }
                    }
                }
                OccupantDelta::Upsert {
                    name,
                    look,
                    voice_gender,
                    voice_age,
                    zone_id,
                    activity,
                } => {
                    let clean_name = name.trim();
                    if clean_name.is_empty() {
                        continue;
                    }
                    let clean_look = look.trim();
                    let clean_zone = zone_id.trim();
                    let clean_activity = activity.trim();
                    let clean_gender = normalize_optional_text(voice_gender.as_deref());
                    let clean_age = normalize_optional_text(voice_age.as_deref());
                    let cached_portrait = npc_portrait_key(clean_name)
                        .and_then(|slug| cached_portraits.get(&slug).cloned());
                    if let Some(existing) = staged
                        .occupants
                        .iter_mut()
                        .find(|occ| occ.name.eq_ignore_ascii_case(clean_name))
                    {
                        if !clean_look.is_empty() {
                            existing.look = clean_look.to_owned();
                        }
                        if clean_gender.is_some() {
                            existing.voice_gender = clean_gender;
                        }
                        if clean_age.is_some() {
                            existing.voice_age = clean_age;
                        }
                        if existing.portrait_media.is_none() {
                            existing.portrait_media = cached_portrait;
                        }
                        existing.zone_id = clean_zone.to_owned();
                        existing.activity = clean_activity.to_owned();
                        occupants_changed = true;
                    } else if staged.occupants.len() < MAXIMUM_OCCUPANTS_PER_ROOM {
                        staged.occupants.push(RoomOccupant {
                            name: clean_name.to_owned(),
                            look: clean_look.to_owned(),
                            voice_gender: clean_gender,
                            voice_age: clean_age,
                            portrait_media: cached_portrait,
                            zone_id: clean_zone.to_owned(),
                            activity: clean_activity.to_owned(),
                        });
                        occupants_changed = true;
                    }
                }
            }
        }

        let mut added_state_change = false;
        for change in &delta.state_changes_added {
            if push_unique_ci(&mut staged.state_changes, change, None) {
                added_state_change = true;
            }
        }
        if staged.state_changes.len() > MAXIMUM_ROOM_STATE_CHANGES {
            let excess = staged.state_changes.len() - MAXIMUM_ROOM_STATE_CHANGES;
            staged.state_changes.drain(..excess);
        }

        if occupants_changed {
            node.npcs = mirror_occupants_to_npcs(&staged.occupants, &conditions);
        }
        if (delta.plate_dirty || added_state_change)
            && let Some(plate) = node.cached_plate.as_mut()
        {
            plate.dirty = true;
        }
        node.room_state = Some(staged);
        Ok(())
    }

    /// Renders structured JSON describing the current place's locked [`RoomBlueprint`] and
    /// [`RoomState`] (plus `needs_blueprint` and active occupant `npc_visual_conditions`) for
    /// Storyteller turn-fact injection (`ALPHA-063`, `ALPHA-141`).
    #[must_use]
    pub fn render_room_context_json(&self) -> Value {
        let Some(current) = self.current_node() else {
            return Value::Null;
        };
        let npc_conditions: BTreeMap<String, String> = current
            .room_state
            .as_ref()
            .map(|rs| {
                rs.occupants
                    .iter()
                    .filter_map(|occ| {
                        self.npc_visual_condition(&occ.name)
                            .map(|cond| (occ.name.clone(), cond.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "place_id": current.id,
            "place_name": current.name,
            "needs_blueprint": current.room_blueprint.is_none(),
            "room_blueprint": current.room_blueprint,
            "room_state": current.room_state,
            "npc_visual_conditions": npc_conditions,
        })
    }
}

struct NpcRename<'a> {
    old_name: &'a str,
    old_slug: &'a str,
    new_name: &'a str,
    new_slug: &'a str,
    look: Option<&'a str>,
    portrait: Option<&'a str>,
    condition: Option<&'a str>,
}

fn rename_room_occupant(
    node: &mut PlaceNode,
    rename: &NpcRename<'_>,
    conditions: &BTreeMap<String, String>,
    changed: &mut bool,
) {
    let Some(room_state) = node.room_state.as_mut() else {
        return;
    };
    let old_idx = room_state
        .occupants
        .iter()
        .position(|occ| npc_name_matches(&occ.name, rename.old_name, rename.old_slug));
    let new_idx = room_state
        .occupants
        .iter()
        .position(|occ| npc_name_matches(&occ.name, rename.new_name, rename.new_slug));
    match (old_idx, new_idx) {
        (Some(oi), Some(ni)) if oi != ni => {
            let old_occ = room_state.occupants.remove(oi);
            let target_idx = if oi < ni { ni - 1 } else { ni };
            if let Some(target) = room_state.occupants.get_mut(target_idx) {
                if target.portrait_media.is_none() {
                    target.portrait_media = old_occ
                        .portrait_media
                        .or_else(|| rename.portrait.map(str::to_owned));
                }
                if target.look.trim().is_empty() {
                    target.look = rename.look.map(str::to_owned).unwrap_or(old_occ.look);
                }
                if target.voice_gender.is_none() {
                    target.voice_gender = old_occ.voice_gender;
                }
                if target.voice_age.is_none() {
                    target.voice_age = old_occ.voice_age;
                }
            }
            node.npcs = mirror_occupants_to_npcs(&room_state.occupants, conditions);
            *changed = true;
        }
        (Some(oi), _) => {
            if let Some(occ) = room_state.occupants.get_mut(oi) {
                occ.name = rename.new_name.to_owned();
                if let Some(look) = rename.look {
                    occ.look = look.to_owned();
                }
                if occ.portrait_media.is_none() {
                    occ.portrait_media = rename.portrait.map(str::to_owned);
                }
            }
            node.npcs = mirror_occupants_to_npcs(&room_state.occupants, conditions);
            *changed = true;
        }
        (None, Some(ni)) => {
            if let Some(occ) = room_state.occupants.get_mut(ni)
                && occ.portrait_media.is_none()
                && let Some(portrait) = rename.portrait
            {
                occ.portrait_media = Some(portrait.to_owned());
                *changed = true;
            }
            if *changed {
                node.npcs = mirror_occupants_to_npcs(&room_state.occupants, conditions);
            }
        }
        (None, None) => {}
    }
}

fn rename_place_npc(npcs: &mut Vec<AtlasNpc>, rename: &NpcRename<'_>, changed: &mut bool) {
    let old_idx = npcs
        .iter()
        .position(|npc| npc_name_matches(&npc.name, rename.old_name, rename.old_slug));
    let new_idx = npcs
        .iter()
        .position(|npc| npc_name_matches(&npc.name, rename.new_name, rename.new_slug));
    match (old_idx, new_idx) {
        (Some(oi), Some(ni)) if oi != ni => {
            let old_npc = npcs.remove(oi);
            let target_idx = if oi < ni { ni - 1 } else { ni };
            if let Some(target) = npcs.get_mut(target_idx) {
                if target.portrait_media.is_none() {
                    target.portrait_media = old_npc
                        .portrait_media
                        .or_else(|| rename.portrait.map(str::to_owned));
                }
                if target.visual_condition.is_none() {
                    target.visual_condition = old_npc
                        .visual_condition
                        .or_else(|| rename.condition.map(str::to_owned));
                }
                if target.look.trim().is_empty() {
                    target.look = rename.look.map(str::to_owned).unwrap_or(old_npc.look);
                }
            }
            *changed = true;
        }
        (Some(oi), _) => {
            if let Some(npc) = npcs.get_mut(oi) {
                npc.name = rename.new_name.to_owned();
                if let Some(look) = rename.look {
                    npc.look = look.to_owned();
                }
                if npc.portrait_media.is_none() {
                    npc.portrait_media = rename.portrait.map(str::to_owned);
                }
                if npc.visual_condition.is_none() {
                    npc.visual_condition = rename.condition.map(str::to_owned);
                }
            }
            *changed = true;
        }
        _ => {}
    }
}

fn sanitize_room_blueprint(blueprint: RoomBlueprint) -> Result<RoomBlueprint, AtlasError> {
    let architecture = blueprint.architecture.trim().to_owned();
    let lighting = blueprint.lighting.trim().to_owned();
    let palette = blueprint.palette.trim().to_owned();
    let entry_threshold = blueprint.entry_threshold.trim().to_owned();
    if architecture.is_empty() || entry_threshold.is_empty() {
        return Err(AtlasError::EmptyRoomBlueprint);
    }

    let mut seen_ids = BTreeSet::new();
    let mut zones = Vec::new();
    for zone in blueprint.zones {
        if zones.len() >= MAXIMUM_ZONES_PER_ROOM {
            break;
        }
        let id = zone.id.trim().to_owned();
        validate_id(&id)?;
        let name = zone.name.trim().to_owned();
        let description = zone.description.trim().to_owned();
        if name.is_empty() || !seen_ids.insert(id.clone()) {
            continue;
        }
        zones.push(RoomZone {
            id,
            name,
            screen_position: zone.screen_position,
            description,
        });
    }
    if zones.is_empty() {
        return Err(AtlasError::EmptyRoomBlueprint);
    }

    let mut discovered_features = Vec::new();
    for feature in blueprint.discovered_features {
        if discovered_features.len() >= MAXIMUM_BLUEPRINT_FEATURES {
            break;
        }
        push_unique_ci(
            &mut discovered_features,
            &feature,
            Some(MAXIMUM_BLUEPRINT_FEATURES),
        );
    }

    Ok(RoomBlueprint {
        architecture,
        lighting,
        palette,
        entry_threshold,
        zones,
        discovered_features,
    })
}

fn sanitize_room_state(
    place_id: &str,
    state: RoomState,
    valid_zones: &BTreeSet<&str>,
) -> Result<RoomState, AtlasError> {
    let party_staging = trim_party_staging(state.party_staging);
    if let PartyStaging::InZone { zone_id, .. } = &party_staging
        && !valid_zones.contains(zone_id.as_str())
    {
        return Err(AtlasError::UnknownZone {
            place_id: place_id.to_owned(),
            zone_id: zone_id.clone(),
        });
    }

    let mut occupants = Vec::new();
    for occupant in state.occupants {
        if occupants.len() >= MAXIMUM_OCCUPANTS_PER_ROOM {
            break;
        }
        let name = occupant.name.trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let zone_id = occupant.zone_id.trim().to_owned();
        if !valid_zones.contains(zone_id.as_str()) {
            return Err(AtlasError::UnknownZone {
                place_id: place_id.to_owned(),
                zone_id,
            });
        }
        occupants.push(RoomOccupant {
            name,
            look: occupant.look.trim().to_owned(),
            voice_gender: normalize_optional_text(occupant.voice_gender.as_deref()),
            voice_age: normalize_optional_text(occupant.voice_age.as_deref()),
            portrait_media: normalize_optional_text(occupant.portrait_media.as_deref()),
            zone_id,
            activity: occupant.activity.trim().to_owned(),
        });
    }

    let mut state_changes = Vec::new();
    for change in state.state_changes {
        if state_changes.len() >= MAXIMUM_ROOM_STATE_CHANGES {
            break;
        }
        push_unique_ci(
            &mut state_changes,
            &change,
            Some(MAXIMUM_ROOM_STATE_CHANGES),
        );
    }

    Ok(RoomState {
        party_staging,
        occupants,
        state_changes,
    })
}

fn validate_zone_ref(
    place_id: &str,
    zone_id: &str,
    valid_zones: Option<&BTreeSet<String>>,
) -> Result<(), AtlasError> {
    let trimmed = zone_id.trim();
    validate_id(trimmed)?;
    if let Some(zones) = valid_zones
        && !zones.contains(trimmed)
    {
        return Err(AtlasError::UnknownZone {
            place_id: place_id.to_owned(),
            zone_id: trimmed.to_owned(),
        });
    }
    Ok(())
}

fn trim_party_staging(staging: PartyStaging) -> PartyStaging {
    match staging {
        PartyStaging::Threshold { entrance } => PartyStaging::Threshold {
            entrance: entrance.trim().to_owned(),
        },
        PartyStaging::InZone { zone_id, posture } => PartyStaging::InZone {
            zone_id: zone_id.trim().to_owned(),
            posture: posture.trim().to_owned(),
        },
        PartyStaging::ForcedEvent { description } => PartyStaging::ForcedEvent {
            description: description.trim().to_owned(),
        },
    }
}

fn mirror_occupants_to_npcs(
    occupants: &[RoomOccupant],
    conditions: &BTreeMap<String, String>,
) -> Vec<AtlasNpc> {
    occupants
        .iter()
        .take(MAXIMUM_NPCS_PER_PLACE)
        .map(|occ| AtlasNpc {
            name: occ.name.clone(),
            look: occ.look.clone(),
            voice_gender: occ.voice_gender.clone(),
            voice_age: occ.voice_age.clone(),
            portrait_media: occ.portrait_media.clone(),
            visual_condition: npc_portrait_key(&occ.name)
                .and_then(|slug| conditions.get(&slug).cloned()),
        })
        .collect()
}

fn npc_portrait_key(npc_name: &str) -> Option<String> {
    let mut slug = String::new();
    let mut prev_underscore = false;
    for ch in npc_name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !slug.is_empty() && !prev_underscore {
            slug.push('_');
            prev_underscore = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    (!slug.is_empty()).then_some(slug)
}

fn npc_name_matches(candidate: &str, wanted_name: &str, wanted_slug: &str) -> bool {
    candidate.trim().eq_ignore_ascii_case(wanted_name)
        || npc_portrait_key(candidate)
            .as_deref()
            .is_some_and(|slug| slug == wanted_slug)
}

fn node_npc_portrait<'a>(
    node: &'a PlaceNode,
    wanted_name: &str,
    wanted_slug: &str,
) -> Option<&'a str> {
    if let Some(room_state) = node.room_state.as_ref()
        && let Some(media) = trimmed_nonempty(
            room_state
                .occupants
                .iter()
                .find(|occ| npc_name_matches(&occ.name, wanted_name, wanted_slug))
                .and_then(|occ| occ.portrait_media.as_deref()),
        )
    {
        return Some(media);
    }
    trimmed_nonempty(
        node.npcs
            .iter()
            .find(|npc| npc_name_matches(&npc.name, wanted_name, wanted_slug))
            .and_then(|npc| npc.portrait_media.as_deref()),
    )
}
