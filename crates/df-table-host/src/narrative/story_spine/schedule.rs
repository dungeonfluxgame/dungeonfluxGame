//! Server-only spatial location plans (`LocationPlan`, `LocationPov`), temporal NPC
//! `cast_schedule` entries, `PrewarmPlan` lookahead, bidirectional location graph integrity,
//! overdue schedule reconciliation, town dossier merge, and DM town roster projection.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::clock::WorldTimestamp;
use super::text_util::normalize_obstacle_key;
use super::types::StorySpineState;

/// Maximum planned locations persisted in `StorySpineState::location_plans`.
pub(in crate::narrative) const MAXIMUM_PLANNED_LOCATIONS: usize = 12;
/// Maximum planned camera POVs persisted per `LocationPlan`.
pub(in crate::narrative) const MAXIMUM_POVS_PER_LOCATION: usize = 4;
/// Maximum temporal cast schedule entries persisted in `StorySpineState::cast_schedule`.
pub(in crate::narrative) const MAXIMUM_CAST_SCHEDULE_ENTRIES: usize = 32;
/// Temporal lookahead window (in in-world minutes) for pre-warming scheduled cast.
#[allow(dead_code, reason = "used by pre-warmer and tests")]
pub(crate) const PREWARM_LOOKAHEAD_MINUTES: u32 = 120;

/// Lighting behavior of a planned location for scene-plate and 3D battle lighting hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LocationLightingMode {
    #[default]
    IndoorFixed,
    OutdoorWindowed,
}

impl LocationLightingMode {
    pub(crate) const ALL: [Self; 2] = [Self::IndoorFixed, Self::OutdoorWindowed];

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::IndoorFixed => "indoor_fixed",
            Self::OutdoorWindowed => "outdoor_windowed",
        }
    }
}

/// Single planned camera angle / point of view for a location (e.g. `establishing`, `approach`,
/// `focal`, `dramatic`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LocationPov {
    pub(crate) pov_id: String,
    pub(crate) label: String,
    pub(crate) camera_prompt: String,
    pub(crate) framing_hint: String,
}

/// Server-only spatial plan for one campaign location, its multi-POV angles, and 1-hop exits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LocationPlan {
    pub(crate) location_id: String,
    pub(crate) name: String,
    pub(crate) style_anchor: String,
    pub(crate) lighting_mode: LocationLightingMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) adjacent_locations: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) povs: Vec<LocationPov>,
}

/// Narrative and pre-warm priority role of a scheduled NPC or antagonist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CastScheduleRole {
    QuestGiver,
    Merchant,
    Ally,
    #[default]
    Neutral,
    Patrol,
    Rival,
    Boss,
    Antagonist,
}

impl CastScheduleRole {
    pub(crate) const ALL: [Self; 8] = [
        Self::QuestGiver,
        Self::Merchant,
        Self::Ally,
        Self::Neutral,
        Self::Patrol,
        Self::Rival,
        Self::Boss,
        Self::Antagonist,
    ];

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::QuestGiver => "quest_giver",
            Self::Merchant => "merchant",
            Self::Ally => "ally",
            Self::Neutral => "neutral",
            Self::Patrol => "patrol",
            Self::Rival => "rival",
            Self::Boss => "boss",
            Self::Antagonist => "antagonist",
        }
    }

    /// Whether this role warrants early 2-hop pre-warming (3D rigs, voice bindings, combat music).
    #[allow(dead_code, reason = "used by pre-warmer and tests")]
    #[must_use]
    pub(crate) const fn is_boss_or_antagonist(self) -> bool {
        matches!(self, Self::Boss | Self::Antagonist)
    }
}

/// Server-only temporal schedule entry describing where a character is stationed, until what
/// in-world time, and where they move next.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CastScheduleEntry {
    pub(crate) actor_id: String,
    pub(crate) display_name: String,
    pub(crate) location_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) preferred_pov: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) from: Option<WorldTimestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) until: Option<WorldTimestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) departure_condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) next_location_id: Option<String>,
    pub(crate) role: CastScheduleRole,
    pub(crate) visual_brief: String,
}

impl CastScheduleEntry {
    /// Returns `false` when both `from` and `until` are present and inverted (`from >= until`).
    #[must_use]
    fn has_valid_window(&self) -> bool {
        !matches!((self.from, self.until), (Some(start), Some(end)) if start >= end)
    }

    /// Whether this schedule entry is active at `now` (`[from, until)`, with `None` open-ended).
    #[allow(dead_code, reason = "used by pre-warmer and tests")]
    #[must_use]
    pub(crate) fn is_active_at(&self, now: WorldTimestamp) -> bool {
        self.has_valid_window()
            && self.from.is_none_or(|start| now >= start)
            && self.until.is_none_or(|end| now < end)
    }

    /// Whether this schedule entry has already departed at `now` (`until <= now`).
    #[allow(dead_code, reason = "used by pre-warmer and tests")]
    #[must_use]
    pub(crate) fn is_departed_at(&self, now: WorldTimestamp) -> bool {
        self.until.is_some_and(|end| end <= now)
    }

    /// Whether this schedule entry is active at `now` or starts within `[now, lookahead_end]`.
    #[allow(dead_code, reason = "used by pre-warmer and tests")]
    #[must_use]
    pub(crate) fn is_active_within(
        &self,
        now: WorldTimestamp,
        lookahead_end: WorldTimestamp,
    ) -> bool {
        self.has_valid_window()
            && self.from.is_none_or(|start| start <= lookahead_end)
            && self.until.is_none_or(|end| now < end)
    }
}

/// Spatial and temporal lookahead bundle computed from [`StorySpineState`] for background
/// pre-warming of multi-POV plates, character portraits, 3D rigs, voice bindings, and combat music.
#[allow(dead_code, reason = "used by pre-warmer and tests")]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PrewarmPlan {
    pub(crate) current_location_povs: Vec<LocationPov>,
    pub(crate) adjacent_locations: Vec<LocationPlan>,
    pub(crate) scheduled_actors: Vec<CastScheduleEntry>,
    pub(crate) upcoming_boss_actors: Vec<CastScheduleEntry>,
}

/// Enforces referential integrity on `location_plans`: strips dangling adjacency links,
/// ensures every adjacency link is bidirectional, and connects any isolated sub-location back
/// to the primary location so the town graph is always navigable.
fn enforce_bidirectional_location_graph(
    location_plans: &mut [LocationPlan],
    valid_location_ids: &BTreeSet<String>,
) {
    for plan in location_plans.iter_mut() {
        plan.adjacent_locations
            .retain(|adj| valid_location_ids.contains(&adj.to_ascii_lowercase()));
    }
    let mut reverse_edges: Vec<(String, String)> = Vec::new();
    for plan in location_plans.iter() {
        for adj in &plan.adjacent_locations {
            reverse_edges.push((adj.clone(), plan.location_id.clone()));
        }
    }
    for (target_id, source_id) in reverse_edges {
        if let Some(target_plan) = location_plans
            .iter_mut()
            .find(|p| p.location_id.eq_ignore_ascii_case(&target_id))
            && !target_plan
                .adjacent_locations
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&source_id))
        {
            target_plan.adjacent_locations.push(source_id);
        }
    }
    if let Some(root_id) = location_plans.first().map(|p| p.location_id.clone()) {
        let mut isolated: Vec<String> = Vec::new();
        for plan in location_plans.iter_mut().skip(1) {
            if plan.adjacent_locations.is_empty() {
                plan.adjacent_locations.push(root_id.clone());
                isolated.push(plan.location_id.clone());
            }
        }
        if let Some(root) = location_plans.first_mut() {
            for iso in isolated {
                if !root
                    .adjacent_locations
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&iso))
                {
                    root.adjacent_locations.push(iso);
                }
            }
        }
    }
}

impl StorySpineState {
    /// Looks up a planned location by `location_id` (case-insensitive).
    #[allow(dead_code, reason = "used by pre-warmer and tests")]
    #[must_use]
    pub(crate) fn location_plan(&self, location_id: &str) -> Option<&LocationPlan> {
        let target = location_id.trim();
        if target.is_empty() {
            return None;
        }
        self.location_plans
            .iter()
            .find(|plan| plan.location_id.eq_ignore_ascii_case(target))
    }

    /// Filters `cast_schedule` entries stationed at `location_id` matching `predicate`.
    #[must_use]
    fn cast_at_matching(
        &self,
        location_id: &str,
        predicate: impl Fn(&CastScheduleEntry) -> bool,
    ) -> Vec<&CastScheduleEntry> {
        let target = location_id.trim();
        if target.is_empty() {
            return Vec::new();
        }
        self.cast_schedule
            .iter()
            .filter(|entry| entry.location_id.eq_ignore_ascii_case(target) && predicate(entry))
            .collect()
    }

    /// Returns all cast schedule entries active at `location_id` at `now` (`[from, until)`,
    /// treating `None` bounds as open-ended).
    #[allow(dead_code, reason = "used by turn loop and tests")]
    #[must_use]
    pub(crate) fn active_cast_at(
        &self,
        location_id: &str,
        now: WorldTimestamp,
    ) -> Vec<&CastScheduleEntry> {
        self.cast_at_matching(location_id, |entry| entry.is_active_at(now))
    }

    /// Returns all cast schedule entries for `location_id` whose scheduled window has already
    /// elapsed (`until <= now`), allowing the Narrative Engine to reflect departures to
    /// `next_location_id`.
    #[allow(dead_code, reason = "used by turn loop and tests")]
    #[must_use]
    pub(crate) fn departed_cast_at(
        &self,
        location_id: &str,
        now: WorldTimestamp,
    ) -> Vec<&CastScheduleEntry> {
        self.cast_at_matching(location_id, |entry| entry.is_departed_at(now))
    }

    /// Computes a deterministic spatial + temporal pre-warm plan from `current_location_id` at
    /// `now`:
    /// - `current_location_povs`: all POVs planned for `current_location_id`.
    /// - `adjacent_locations`: 1-hop adjacent [`LocationPlan`]s.
    /// - `scheduled_actors`: deduplicated [`CastScheduleEntry`]s active in `current_location_id`
    ///   or any 1-hop adjacent location at `now` or arriving within [`PREWARM_LOOKAHEAD_MINUTES`]
    ///   (2 hours).
    /// - `upcoming_boss_actors`: deduplicated `Boss` / `Antagonist` entries scheduled (and not yet
    ///   departed) within 2 hops.
    #[allow(dead_code, reason = "used by pre-warmer and tests")]
    #[must_use]
    pub(crate) fn prewarm_plan(
        &self,
        current_location_id: &str,
        now: WorldTimestamp,
    ) -> PrewarmPlan {
        let current_key = current_location_id.trim().to_ascii_lowercase();
        if current_key.is_empty() {
            return PrewarmPlan::default();
        }

        let current_plan = self.location_plan(&current_key);
        let current_location_povs = current_plan
            .map(|plan| plan.povs.clone())
            .unwrap_or_default();

        let mut one_hop_ids = BTreeSet::new();
        one_hop_ids.insert(current_key.clone());

        let mut adjacent_locations = Vec::new();
        let mut seen_adjacent = BTreeSet::new();
        seen_adjacent.insert(current_key.clone());
        if let Some(plan) = current_plan {
            for adj_id in &plan.adjacent_locations {
                let adj_key = adj_id.trim().to_ascii_lowercase();
                if adj_key.is_empty() || !seen_adjacent.insert(adj_key.clone()) {
                    continue;
                }
                one_hop_ids.insert(adj_key.clone());
                if let Some(adj_plan) = self.location_plan(&adj_key) {
                    adjacent_locations.push(adj_plan.clone());
                }
            }
        }

        let mut two_hop_ids = one_hop_ids.clone();
        for adj_plan in &adjacent_locations {
            for hop2_id in &adj_plan.adjacent_locations {
                let hop2_key = hop2_id.trim().to_ascii_lowercase();
                if !hop2_key.is_empty() {
                    two_hop_ids.insert(hop2_key);
                }
            }
        }

        let lookahead_end = now.plus_minutes(PREWARM_LOOKAHEAD_MINUTES);
        let mut scheduled_actors = Vec::new();
        let mut seen_actors = BTreeSet::new();
        let push_unique_actor = |entry: &CastScheduleEntry,
                                 seen: &mut BTreeSet<String>,
                                 out: &mut Vec<CastScheduleEntry>| {
            let actor_key = entry.actor_id.trim().to_ascii_lowercase();
            if !actor_key.is_empty() && seen.insert(actor_key) {
                out.push(entry.clone());
            }
        };

        // Priority 1: active right now in current_location_id.
        for entry in &self.cast_schedule {
            let loc_key = entry.location_id.trim().to_ascii_lowercase();
            if loc_key == current_key && entry.is_active_at(now) {
                push_unique_actor(entry, &mut seen_actors, &mut scheduled_actors);
            }
        }
        // Priority 2: active right now in 1-hop adjacent locations.
        for entry in &self.cast_schedule {
            let loc_key = entry.location_id.trim().to_ascii_lowercase();
            if loc_key != current_key && one_hop_ids.contains(&loc_key) && entry.is_active_at(now) {
                push_unique_actor(entry, &mut seen_actors, &mut scheduled_actors);
            }
        }
        // Priority 3: arriving within the next 2 hours in current or 1-hop adjacent locations.
        for entry in &self.cast_schedule {
            let loc_key = entry.location_id.trim().to_ascii_lowercase();
            if one_hop_ids.contains(&loc_key) && entry.is_active_within(now, lookahead_end) {
                push_unique_actor(entry, &mut seen_actors, &mut scheduled_actors);
            }
        }

        let mut upcoming_boss_actors = Vec::new();
        let mut seen_bosses = BTreeSet::new();
        for entry in &self.cast_schedule {
            if !entry.role.is_boss_or_antagonist() {
                continue;
            }
            let loc_key = entry.location_id.trim().to_ascii_lowercase();
            if !two_hop_ids.contains(&loc_key)
                || entry.is_departed_at(now)
                || !entry.has_valid_window()
            {
                continue;
            }
            push_unique_actor(entry, &mut seen_bosses, &mut upcoming_boss_actors);
        }

        PrewarmPlan {
            current_location_povs,
            adjacent_locations,
            scheduled_actors,
            upcoming_boss_actors,
        }
    }

    /// Reconciles overdue `cast_schedule` entries (`until <= world_clock`) after an explicit
    /// `/admin` time jump so elapsed schedule windows are no longer left active at later hours.
    /// Returns human-readable world cues summarizing the elapsed deadlines.
    pub(crate) fn reconcile_overdue_schedules(&mut self, turn_number: u64) -> Vec<String> {
        let now = self.world_clock.timestamp();
        let mut cues = Vec::new();
        let mut actors_with_active_or_future: Vec<String> = self
            .cast_schedule
            .iter()
            .filter(|entry| !entry.is_departed_at(now))
            .map(|entry| entry.actor_id.to_ascii_lowercase())
            .collect();
        actors_with_active_or_future.sort();
        actors_with_active_or_future.dedup();

        let location_names: BTreeMap<String, String> = self
            .location_plans
            .iter()
            .map(|loc| (loc.location_id.to_ascii_lowercase(), loc.name.clone()))
            .collect();

        let mut reconciled = Vec::with_capacity(self.cast_schedule.len());
        for mut entry in std::mem::take(&mut self.cast_schedule) {
            if !entry.is_departed_at(now) {
                reconciled.push(entry);
                continue;
            }
            let deadline_label = entry
                .until
                .map(WorldTimestamp::format_compact)
                .unwrap_or_else(|| "earlier".to_owned());
            let actor_key = entry.actor_id.to_ascii_lowercase();
            let has_later_slot = actors_with_active_or_future
                .binary_search(&actor_key)
                .is_ok();

            if let Some(next_loc) = entry
                .next_location_id
                .as_deref()
                .map(str::trim)
                .filter(|loc| !loc.is_empty())
                .map(str::to_owned)
            {
                let next_name = location_names
                    .get(&next_loc.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| next_loc.clone());
                for npc in &mut self.characters.npcs {
                    if npc.matches_name(&entry.display_name) || npc.matches_name(&entry.actor_id) {
                        npc.last_seen_place_id = next_loc.clone();
                        npc.last_seen_place_name = next_name.clone();
                        npc.last_seen_time = now;
                        npc.last_updated_turn = npc.last_updated_turn.max(turn_number);
                    }
                }
                cues.push(format!(
                    "{}'s scheduled window at {} ended at {}; they moved on to {}.",
                    entry.display_name, entry.location_id, deadline_label, next_name
                ));
                if !has_later_slot {
                    entry.location_id = next_loc;
                    entry.from = entry.until;
                    entry.until = None;
                    entry.next_location_id = None;
                    entry.activity = Some(format!(
                        "Arrived after {deadline_label} schedule deadline elapsed."
                    ));
                    reconciled.push(entry);
                }
            } else {
                cues.push(format!(
                    "{}'s scheduled window at {} ended at {}.",
                    entry.display_name, entry.location_id, deadline_label
                ));
            }
        }
        self.cast_schedule = reconciled;
        cues
    }

    /// Merges newly generated town `location_plans` and temporal `cast_schedule` entries into the
    /// live spine without duplicating existing locations or schedule slots. Returns
    /// `(added_locations, added_schedule_entries)`.
    pub(crate) fn merge_town_dossier(
        &mut self,
        locations: Vec<LocationPlan>,
        schedule: Vec<CastScheduleEntry>,
    ) -> (usize, usize) {
        let mut added_locations = 0usize;
        for plan in locations {
            if self.location_plans.len() >= MAXIMUM_PLANNED_LOCATIONS {
                break;
            }
            if !self
                .location_plans
                .iter()
                .any(|existing| existing.location_id.eq_ignore_ascii_case(&plan.location_id))
            {
                self.location_plans.push(plan);
                added_locations += 1;
            }
        }
        let valid_location_ids: BTreeSet<String> = self
            .location_plans
            .iter()
            .map(|p| p.location_id.to_ascii_lowercase())
            .collect();
        enforce_bidirectional_location_graph(&mut self.location_plans, &valid_location_ids);
        let now = self.world_clock.timestamp();
        let mut added_schedule = 0usize;
        for entry in schedule {
            if self.cast_schedule.len() >= MAXIMUM_CAST_SCHEDULE_ENTRIES {
                break;
            }
            // Drop entries targeting non-existent locations.
            if !valid_location_ids.is_empty()
                && !valid_location_ids.contains(&entry.location_id.to_ascii_lowercase())
            {
                continue;
            }
            let dup = self.cast_schedule.iter().any(|existing| {
                existing.actor_id.eq_ignore_ascii_case(&entry.actor_id)
                    && ((existing
                        .location_id
                        .eq_ignore_ascii_case(&entry.location_id)
                        && existing.from == entry.from)
                        || (existing.is_active_at(now) && entry.is_active_at(now)))
            });
            if !dup {
                self.cast_schedule.push(entry);
                added_schedule += 1;
            }
        }
        (added_locations, added_schedule)
    }

    /// Returns whether `location_id` already has at least one scheduled NPC entry.
    #[must_use]
    pub(crate) fn has_schedule_for_location(&self, location_id: &str) -> bool {
        let Some(key) = normalize_obstacle_key(location_id) else {
            return false;
        };
        self.cast_schedule
            .iter()
            .any(|entry| entry.location_id.eq_ignore_ascii_case(&key))
    }

    /// Server-only DM roster of all planned town locations and every NPC's current location,
    /// activity, dwell window (`from`..`until`, `dwell_minutes`, `minutes_remaining`), and next
    /// destination relative to `self.world_clock`.
    #[must_use]
    pub(crate) fn build_town_roster_dm_only_json(&self) -> Value {
        let now = self.world_clock.timestamp();
        let now_abs = now.abs_minutes();
        let locations: Vec<Value> = self
            .location_plans
            .iter()
            .map(|loc| {
                json!({
                    "location_id": loc.location_id,
                    "name": loc.name,
                    "lighting_mode": loc.lighting_mode.key(),
                    "adjacent_locations": loc.adjacent_locations,
                    "style_anchor": loc.style_anchor,
                    "povs": loc.povs.iter().map(|p| p.pov_id.as_str()).collect::<Vec<_>>(),
                })
            })
            .collect();
        let npc_schedules: Vec<Value> = self
            .cast_schedule
            .iter()
            .map(|entry| {
                let status = if entry.is_active_at(now) {
                    "present_now"
                } else if entry.is_departed_at(now) {
                    "departed"
                } else {
                    "upcoming"
                };
                let dwell_minutes = match (entry.from, entry.until) {
                    (Some(from), Some(until)) => {
                        let delta = until.abs_minutes() - from.abs_minutes();
                        (delta > 0).then_some(delta)
                    }
                    _ => None,
                };
                let minutes_remaining = entry
                    .until
                    .map(|until| (until.abs_minutes() - now_abs).max(0));
                json!({
                    "actor_id": entry.actor_id,
                    "display_name": entry.display_name,
                    "role": entry.role.key(),
                    "location_id": entry.location_id,
                    "activity": entry.activity,
                    "current_feeling": self.world_clock.npc_feeling_for_role(entry.role.key()),
                    "status": status,
                    "from": entry.from.map(WorldTimestamp::format_compact),
                    "until": entry.until.map(WorldTimestamp::format_compact),
                    "dwell_minutes": dwell_minutes,
                    "minutes_remaining": minutes_remaining,
                    "departure_condition": entry.departure_condition,
                    "next_location_id": entry.next_location_id,
                    "visual_brief": entry.visual_brief,
                })
            })
            .collect();
        json!({
            "campaign_title": self.spine.campaign_title,
            "world_time": self.world_clock.to_public_json(),
            "location_count": locations.len(),
            "schedule_count": npc_schedules.len(),
            "locations": locations,
            "npc_schedules": npc_schedules,
        })
    }
}
