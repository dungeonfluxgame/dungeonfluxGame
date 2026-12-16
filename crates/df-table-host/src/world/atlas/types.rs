//! Core Living Atlas data model, closed key enums, wire DTOs, and shared validation helpers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::error::AtlasError;
use super::room::{RoomBlueprint, RoomState};

/// Maximum ASCII byte length of a canonical atlas node, region, or edge identifier.
pub const MAXIMUM_ATLAS_ID_LEN: usize = 64;
/// Minimum clamped map coordinate on the 0..100 SVG canvas so markers stay clear of borders.
pub const MINIMUM_MAP_COORD: u8 = 12;
/// Maximum clamped map coordinate on the 0..100 SVG canvas so markers stay clear of borders.
pub const MAXIMUM_MAP_COORD: u8 = 88;
/// Maximum places retained inside one region atlas to bound memory and serialization size.
pub const MAXIMUM_PLACES_PER_REGION: usize = 256;
/// Maximum edges retained inside one region atlas to bound memory and serialization size.
pub const MAXIMUM_EDGES_PER_REGION: usize = 512;
/// Maximum persistent NPCs recorded at a single place node.
pub const MAXIMUM_NPCS_PER_PLACE: usize = 16;
/// Maximum open hooks recorded at a single place node.
pub const MAXIMUM_HOOKS_PER_PLACE: usize = 16;
/// Maximum fixed spatial zones recorded inside one room blueprint (`ALPHA-063`).
pub const MAXIMUM_ZONES_PER_ROOM: usize = 8;
/// Maximum additive discovered architectural features retained on one [`RoomBlueprint`].
pub const MAXIMUM_BLUEPRINT_FEATURES: usize = 16;
/// Maximum tracked occupants inside one room's persistent state (`ALPHA-063`).
pub const MAXIMUM_OCCUPANTS_PER_ROOM: usize = 12;
/// Maximum persistent visual state changes retained inside one room (`ALPHA-063`).
pub const MAXIMUM_ROOM_STATE_CHANGES: usize = 12;
/// Maximum NPC visual condition entries retained across a session atlas (`ALPHA-141`).
pub const MAXIMUM_TRACKED_NPC_CONDITIONS: usize = 64;
/// Canonical region id for the Free Roam starting seed.
pub const FREE_ROAM_REGION_ID: &str = "lantern_crossroads_region";
/// Canonical starting place id for the Free Roam starting seed.
pub const FREE_ROAM_START_ID: &str = "lantern_crossroads";

macro_rules! impl_closed_keys {
    ($ty:ty, $count:expr, [$(($variant:ident, $key:literal)),+ $(,)?]) => {
        impl $ty {
            pub const ALL: [Self; $count] = [$(Self::$variant),+];

            #[must_use]
            pub fn key(self) -> &'static str {
                match self {
                    $(Self::$variant => $key),+
                }
            }

            #[must_use]
            pub fn from_key(key: &str) -> Option<Self> {
                Self::ALL.into_iter().find(|variant| variant.key() == key)
            }
        }
    };
}
pub(super) use impl_closed_keys;

/// Spatial hierarchy level of a place node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceScale {
    Region,
    Settlement,
    Site,
    Room,
}

impl_closed_keys!(
    PlaceScale,
    4,
    [
        (Region, "region"),
        (Settlement, "settlement"),
        (Site, "site"),
        (Room, "room"),
    ]
);

/// Archetype of a place node for iconography and scene framing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    Tavern,
    Market,
    Street,
    Landmark,
    Wilds,
    Dungeon,
    Room,
    Portal,
}

impl_closed_keys!(
    PlaceKind,
    8,
    [
        (Tavern, "tavern"),
        (Market, "market"),
        (Street, "street"),
        (Landmark, "landmark"),
        (Wilds, "wilds"),
        (Dungeon, "dungeon"),
        (Room, "room"),
        (Portal, "portal"),
    ]
);

/// Server-enforced fog-of-war visibility of a place node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryState {
    Hidden,
    Rumored,
    Seen,
    Visited,
    Cleared,
}

impl_closed_keys!(
    DiscoveryState,
    5,
    [
        (Hidden, "hidden"),
        (Rumored, "rumored"),
        (Seen, "seen"),
        (Visited, "visited"),
        (Cleared, "cleared"),
    ]
);

impl DiscoveryState {
    #[must_use]
    pub fn is_hidden(self) -> bool {
        matches!(self, Self::Hidden)
    }

    #[must_use]
    pub fn is_visited(self) -> bool {
        matches!(self, Self::Visited | Self::Cleared)
    }

    #[must_use]
    pub fn is_visible_to_player(self) -> bool {
        !self.is_hidden()
    }

    pub(super) fn rank(self) -> u8 {
        match self {
            Self::Hidden => 0,
            Self::Rumored => 1,
            Self::Seen => 2,
            Self::Visited => 3,
            Self::Cleared => 4,
        }
    }
}

/// Kind of physical or magical connection between two places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Door,
    Street,
    Alley,
    Road,
    Trail,
    Stairs,
    Secret,
    Portal,
}

impl_closed_keys!(
    EdgeKind,
    8,
    [
        (Door, "door"),
        (Street, "street"),
        (Alley, "alley"),
        (Road, "road"),
        (Trail, "trail"),
        (Stairs, "stairs"),
        (Secret, "secret"),
        (Portal, "portal"),
    ]
);

impl EdgeKind {
    /// Default in-fiction travel time in minutes for newly discovered routes.
    #[must_use]
    pub fn default_travel_minutes(self) -> u32 {
        match self {
            Self::Door | Self::Stairs | Self::Secret | Self::Portal => 1,
            Self::Street | Self::Alley => 2,
            Self::Road | Self::Trail => 15,
        }
    }

    pub(super) fn effective_travel_minutes(self, configured: u32) -> u32 {
        if configured == 0 {
            self.default_travel_minutes()
        } else {
            configured
        }
    }
}

/// Traversal and visibility state of an edge between places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeState {
    Open,
    Locked,
    Blocked,
    Hidden,
}

impl_closed_keys!(
    EdgeState,
    4,
    [
        (Open, "open"),
        (Locked, "locked"),
        (Blocked, "blocked"),
        (Hidden, "hidden"),
    ]
);

impl EdgeState {
    #[must_use]
    pub fn is_traversable(self) -> bool {
        matches!(self, Self::Open)
    }
}

/// Relative compass or vertical direction used to place newly discovered nodes cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompassDir {
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Nw,
    Inside,
    Outside,
    Up,
    Down,
}

impl_closed_keys!(
    CompassDir,
    12,
    [
        (N, "n"),
        (Ne, "ne"),
        (E, "e"),
        (Se, "se"),
        (S, "s"),
        (Sw, "sw"),
        (W, "w"),
        (Nw, "nw"),
        (Inside, "inside"),
        (Outside, "outside"),
        (Up, "up"),
        (Down, "down"),
    ]
);

impl CompassDir {
    pub(super) const CARDINALS_8: [Self; 8] = [
        Self::N,
        Self::Ne,
        Self::E,
        Self::Se,
        Self::S,
        Self::Sw,
        Self::W,
        Self::Nw,
    ];

    /// Primary `(dx, dy)` step on the 0..100 SVG canvas (+x east, +y south).
    #[must_use]
    pub fn offset(self) -> (i32, i32) {
        match self {
            Self::N => (0, -20),
            Self::Ne => (15, -15),
            Self::E => (20, 0),
            Self::Se => (15, 15),
            Self::S => (0, 20),
            Self::Sw => (-15, 15),
            Self::W => (-20, 0),
            Self::Nw => (-15, -15),
            Self::Inside => (12, 10),
            Self::Outside => (-12, -10),
            Self::Up => (9, -17),
            Self::Down => (-9, 17),
        }
    }

    /// Closest index into [`super::layout::COMPASS_WHEEL_16`] for collision-avoidance fan-out.
    pub(super) fn wheel_index(self) -> usize {
        match self {
            Self::N => 0,
            Self::Up => 1,
            Self::Ne => 2,
            Self::E => 4,
            Self::Inside => 5,
            Self::Se => 6,
            Self::S => 8,
            Self::Down => 9,
            Self::Sw => 10,
            Self::W => 12,
            Self::Outside => 13,
            Self::Nw => 14,
        }
    }
}

/// Persistent summary of an NPC last observed at a place node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlasNpc {
    pub name: String,
    pub look: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_gender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_age: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_media: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_condition: Option<String>,
}

/// Cached scene plate metadata attached to a visited place node for instant backtracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedPlate {
    pub media: String,
    /// First clean non-edited render of this place, kept as the continuity base for same-location
    /// refreshes so multi-generation edits never compound into painterly smoothing (`ALPHA-068`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_media: Option<String>,
    pub has_layout: bool,
    pub captured_turn: u64,
    pub dirty: bool,
}

/// Canonical place node inside a [`RegionAtlas`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceNode {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub scale: PlaceScale,
    pub kind: PlaceKind,
    pub visibility: DiscoveryState,
    pub pos: [u8; 2],
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rumor_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_plate: Option<CachedPlate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_blueprint: Option<RoomBlueprint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_state: Option<RoomState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub npcs: Vec<AtlasNpc>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clue_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_hooks: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub thing_notes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battle_level: Option<String>,
}

impl PlaceNode {
    pub(super) fn empty(
        id: String,
        name: String,
        scale: PlaceScale,
        kind: PlaceKind,
        visibility: DiscoveryState,
        pos: [u8; 2],
        summary: String,
    ) -> Self {
        Self {
            id,
            name,
            parent_id: None,
            scale,
            kind,
            visibility,
            pos,
            summary,
            rumor_note: None,
            cached_plate: None,
            room_blueprint: None,
            room_state: None,
            npcs: Vec::new(),
            clue_ids: Vec::new(),
            open_hooks: Vec::new(),
            thing_notes: BTreeMap::new(),
            battle_level: None,
        }
    }
}

/// Directed or bidirectional route connecting two places in a [`RegionAtlas`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub bidirectional: bool,
    pub label: String,
    pub kind: EdgeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compass: Option<CompassDir>,
    #[serde(default)]
    pub travel_minutes: u32,
    pub state: EdgeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
}

impl PlaceEdge {
    pub(super) fn open_bidirectional(
        id: String,
        from: String,
        to: String,
        label: String,
        kind: EdgeKind,
        compass: Option<CompassDir>,
        travel_minutes: u32,
    ) -> Self {
        Self {
            id,
            from,
            to,
            bidirectional: true,
            label,
            kind,
            compass,
            travel_minutes,
            state: EdgeState::Open,
            lock_reason: None,
        }
    }

    /// Destination place id when leaving `place_id` across this edge, respecting directionality.
    #[must_use]
    pub fn target_from(&self, place_id: &str) -> Option<&str> {
        if self.from == place_id {
            Some(&self.to)
        } else if self.bidirectional && self.to == place_id {
            Some(&self.from)
        } else {
            None
        }
    }

    /// Whether this edge traverses directly from `from` to `to`.
    #[must_use]
    pub fn connects(&self, from: &str, to: &str) -> bool {
        self.target_from(from) == Some(to)
    }
}

/// One regional map graph holding places, edges, and optional illustrated terrain backdrop media.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionAtlas {
    pub id: String,
    pub title: String,
    pub look: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_media: Option<String>,
    #[serde(default)]
    pub nodes: BTreeMap<String, PlaceNode>,
    #[serde(default)]
    pub edges: Vec<PlaceEdge>,
}

/// Root server-authoritative Living Atlas for a live campaign session.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorldAtlas {
    pub active_region_id: String,
    #[serde(default)]
    pub regions: BTreeMap<String, RegionAtlas>,
    pub party_location: String,
    /// Persistent cached NPC portrait media filenames keyed by canonical NPC slug (`ALPHA-113`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub npc_portraits: BTreeMap<String, String>,
    /// Persistent physical wear/condition notes for NPCs keyed by canonical NPC slug (`ALPHA-141`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub npc_visual_conditions: BTreeMap<String, String>,
}

impl WorldAtlas {
    #[must_use]
    pub fn active_region(&self) -> Option<&RegionAtlas> {
        self.regions.get(&self.active_region_id)
    }

    #[must_use]
    pub fn active_region_mut(&mut self) -> Option<&mut RegionAtlas> {
        self.regions.get_mut(&self.active_region_id)
    }

    #[must_use]
    pub fn node(&self, place_id: &str) -> Option<&PlaceNode> {
        self.active_region()?.nodes.get(place_id)
    }

    #[must_use]
    pub fn node_mut(&mut self, place_id: &str) -> Option<&mut PlaceNode> {
        self.active_region_mut()?.nodes.get_mut(place_id)
    }

    #[must_use]
    pub fn current_node(&self) -> Option<&PlaceNode> {
        self.node(&self.party_location)
    }

    #[must_use]
    pub fn current_node_mut(&mut self) -> Option<&mut PlaceNode> {
        let current = self.party_location.clone();
        self.node_mut(&current)
    }

    pub(super) fn require_node_mut(
        &mut self,
        place_id: &str,
    ) -> Result<&mut PlaceNode, AtlasError> {
        let region_id = self.active_region_id.clone();
        let Some(region) = self.regions.get_mut(&region_id) else {
            return Err(AtlasError::NoActiveRegion { region_id });
        };
        region
            .nodes
            .get_mut(place_id)
            .ok_or_else(|| AtlasError::UnknownPlace {
                place_id: place_id.to_owned(),
            })
    }
}

/// Closed-schema spatial transition emitted by a Storyteller turn or player travel action.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SpatialUpdate {
    #[default]
    Stay,
    MoveToKnown {
        place_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edge_id: Option<String>,
    },
    DiscoverAndMove {
        id: String,
        name: String,
        kind: PlaceKind,
        scale: PlaceScale,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        edge_label: String,
        edge_kind: EdgeKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compass: Option<CompassDir>,
        #[serde(default)]
        summary: String,
    },
    TravelBlocked {
        target_place_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edge_id: Option<String>,
        reason: String,
    },
}

/// Rumor or visible exit discovered without immediately moving the party there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceDiscovery {
    pub id: String,
    pub name: String,
    pub kind: PlaceKind,
    pub scale: PlaceScale,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub from_place_id: String,
    pub edge_label: String,
    pub edge_kind: EdgeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compass: Option<CompassDir>,
    pub visibility: DiscoveryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rumor_note: Option<String>,
}

/// Persistent state mutation applied to a place node or edge during a turn.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceMutation {
    pub place_id: String,
    #[serde(default)]
    pub mark_cleared: bool,
    #[serde(default)]
    pub plate_dirty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_hook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_hook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock_edge_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_edge_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
}

/// Outcome returned by [`WorldAtlas::apply_spatial_update`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpatialApplyOutcome {
    pub moved: bool,
    pub from_place_id: String,
    pub to_place_id: String,
    pub discovered_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

/// One authored place entry passed to [`WorldAtlas::seed_from_named_places`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedPlace {
    pub id: String,
    pub name: String,
    pub kind: PlaceKind,
    pub scale: PlaceScale,
    pub summary: String,
    pub parent_id: Option<String>,
    /// Explicit visibility override; when `None`, places directly connected to the starting place
    /// via a non-`Hidden` edge start as [`DiscoveryState::Seen`] and all others start as
    /// [`DiscoveryState::Hidden`].
    pub visibility: Option<DiscoveryState>,
    pub links: Vec<SeedLink>,
    pub battle_level: Option<String>,
}

/// One authored connection between two places passed to [`WorldAtlas::seed_from_named_places`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedLink {
    pub to: String,
    pub label: String,
    pub kind: EdgeKind,
    pub compass: Option<CompassDir>,
    pub bidirectional: bool,
    pub state: EdgeState,
    pub lock_reason: Option<String>,
    pub travel_minutes: u32,
}

/// Fog-of-war-safe view of the active region sent to player phones and shared displays.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AtlasPlayerView {
    pub region_id: String,
    pub region_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_media: Option<String>,
    pub party_location: String,
    pub places: Vec<AtlasPlayerPlace>,
    pub edges: Vec<AtlasPlayerEdge>,
}

/// Player-visible place node with unvisited interior details redacted on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlasPlayerPlace {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub scale: PlaceScale,
    pub kind: PlaceKind,
    pub visibility: DiscoveryState,
    pub x: u8,
    pub y: u8,
    pub here: bool,
    pub reachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plate: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rumor_note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub npcs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clue_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_hooks: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub thing_notes: BTreeMap<String, String>,
}

/// Player-visible route connecting two non-`Hidden` places.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlasPlayerEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub bidirectional: bool,
    pub label: String,
    pub kind: EdgeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compass: Option<CompassDir>,
    pub travel_minutes: u32,
    pub state: EdgeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
}

/// Validates that `id` matches `[a-z0-9_-]{1,64}` using pure ASCII checks.
#[must_use]
pub fn is_valid_atlas_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAXIMUM_ATLAS_ID_LEN
        && bytes
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

pub(super) fn validate_id(id: &str) -> Result<(), AtlasError> {
    if is_valid_atlas_id(id) {
        Ok(())
    } else {
        Err(AtlasError::InvalidId { id: id.to_owned() })
    }
}

pub(super) fn trimmed_nonempty(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|trimmed| !trimmed.is_empty())
}

pub(super) fn normalize_optional_text(text: Option<&str>) -> Option<String> {
    trimmed_nonempty(text).map(str::to_owned)
}

/// Appends a trimmed non-empty string to `items` if it is not already present
/// (ASCII case-insensitive) and `max_len` has not been reached.
pub(super) fn push_unique_ci(
    items: &mut Vec<String>,
    candidate: &str,
    max_len: Option<usize>,
) -> bool {
    let trimmed = candidate.trim();
    if trimmed.is_empty()
        || max_len.is_some_and(|limit| items.len() >= limit)
        || items
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
    {
        return false;
    }
    items.push(trimmed.to_owned());
    true
}
