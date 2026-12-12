//! Server-authoritative Living Atlas graph (`planning/living-atlas-map.md`, Phase 1A).
//!
//! Owns the canonical region/place/edge graph (`WorldAtlas`), deterministic compass layout
//! assignment inside `12..=88`, typed structured spatial delta application (`SpatialUpdate`,
//! `PlaceDiscovery`, `PlaceMutation`), compact Storyteller fact rendering, and strict
//! server-side fog-of-war projection (`AtlasPlayerView`) that strips every `Hidden` node and edge
//! and redacts unvisited interior details.
//!
//! This module does no I/O, makes no model calls, and never performs keyword or prose matching to
//! infer travel or discovery. All spatial changes enter as validated canonical IDs and closed
//! enums, and every `apply_spatial_update` call executes atomically on a staged region copy.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::{self, Display, Formatter, Write as _};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

/// Minimum squared Euclidean distance between any two placed nodes on the 0..100 canvas (12^2).
const MINIMUM_NODE_SEPARATION_SQ: i32 = 144;
/// Maximum visible exits included in one Storyteller atlas context summary.
const MAXIMUM_CONTEXT_EXITS: usize = 12;
/// Maximum known places included in one Storyteller atlas context summary.
const MAXIMUM_CONTEXT_PLACES: usize = 16;
/// Maximum characters of a known place's summary included in Storyteller atlas context.
const MAXIMUM_CONTEXT_PLACE_SUMMARY_CHARS: usize = 120;
/// Maximum open hooks per known nearby place included in Storyteller atlas context.
const MAXIMUM_CONTEXT_PLACE_HOOKS: usize = 2;
/// Grid stride for the deterministic fallback scan when local compass rings are saturated.
const FALLBACK_GRID_STEP: u8 = 4;
/// Default canvas center used when seeding a new region's starting location.
const DEFAULT_START_POS: [u8; 2] = [50, 56];

/// Sixteen evenly spaced vectors (magnitude ~20) on screen coordinates (+x east, +y south) used
/// for deterministic collision-avoidance fan-out around a preferred compass direction.
const COMPASS_WHEEL_16: [(i32, i32); 16] = [
    (0, -20),
    (8, -18),
    (15, -15),
    (18, -8),
    (20, 0),
    (18, 8),
    (15, 15),
    (8, 18),
    (0, 20),
    (-8, 18),
    (-15, 15),
    (-18, 8),
    (-20, 0),
    (-18, -8),
    (-15, -15),
    (-8, -18),
];

/// Radial multipliers (as numerator / 4) tested during collision avoidance.
const COLLISION_RADII_QUARTERS: [i32; 5] = [4, 5, 3, 7, 9];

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

    fn rank(self) -> u8 {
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
    const CARDINALS_8: [Self; 8] = [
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

    /// Closest index into [`COMPASS_WHEEL_16`] for collision-avoidance fan-out.
    fn wheel_index(self) -> usize {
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
        let trimmed = feature.trim();
        if trimmed.is_empty()
            || self.discovered_features.len() >= MAXIMUM_BLUEPRINT_FEATURES
            || self
                .discovered_features
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            return false;
        }
        self.discovered_features.push(trimmed.to_owned());
        true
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
    fn empty(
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
    fn open_bidirectional(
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

/// Typed refusal returned by [`WorldAtlas`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtlasError {
    /// Active region id does not resolve to a region in the atlas.
    NoActiveRegion { region_id: String },
    /// Identifier violates `[a-z0-9_-]{1,64}`.
    InvalidId { id: String },
    /// Required display name or region title is blank.
    EmptyName,
    /// Required edge label is blank.
    EmptyEdgeLabel,
    /// Cached plate media filename is blank.
    EmptyMedia,
    /// Referenced place id does not exist in the active region.
    UnknownPlace { place_id: String },
    /// Caller attempted to traverse into or mutate a `Hidden` place.
    HiddenPlace { place_id: String },
    /// Referenced edge id does not exist in the active region.
    UnknownEdge { edge_id: String },
    /// Caller attempted to traverse a `Hidden` edge directly.
    HiddenEdge { edge_id: String },
    /// Specified edge does not connect the current party location to the requested target.
    EdgeNotConnected {
        edge_id: String,
        from: String,
        to: String,
    },
    /// Traversal is blocked by a `Locked` or `Blocked` edge.
    EdgeBlocked {
        edge_id: String,
        state: EdgeState,
        reason: Option<String>,
    },
    /// Target place has no open path from the party's current location.
    UnreachablePlace { from: String, to: String },
    /// `PlaceDiscovery` attempted to set a visibility other than `Rumored` or `Seen`.
    InvalidDiscoveryVisibility {
        place_id: String,
        visibility: DiscoveryState,
    },
    /// Edge cannot connect a place to itself.
    SelfLoopEdge { place_id: String },
    /// Mutation attempted to lock and unlock the same edge in one step.
    ConflictingEdgeMutation { edge_id: String },
    /// Region reached [`MAXIMUM_PLACES_PER_REGION`].
    RegionFull { maximum_places: usize },
    /// Region reached [`MAXIMUM_EDGES_PER_REGION`].
    EdgesFull { maximum_edges: usize },
    /// Room blueprint lacked required architecture, entry threshold, or fixed zones.
    EmptyRoomBlueprint,
    /// Room state or occupant update referenced a zone id not declared in the room blueprint.
    UnknownZone { place_id: String, zone_id: String },
}

impl AtlasError {
    /// Closed snake_case key for audit lines and diagnostics.
    #[must_use]
    pub fn key(&self) -> &'static str {
        match self {
            Self::NoActiveRegion { .. } => "no_active_region",
            Self::InvalidId { .. } => "invalid_id",
            Self::EmptyName => "empty_name",
            Self::EmptyEdgeLabel => "empty_edge_label",
            Self::EmptyMedia => "empty_media",
            Self::UnknownPlace { .. } => "unknown_place",
            Self::HiddenPlace { .. } => "hidden_place",
            Self::UnknownEdge { .. } => "unknown_edge",
            Self::HiddenEdge { .. } => "hidden_edge",
            Self::EdgeNotConnected { .. } => "edge_not_connected",
            Self::EdgeBlocked { .. } => "edge_blocked",
            Self::UnreachablePlace { .. } => "unreachable_place",
            Self::InvalidDiscoveryVisibility { .. } => "invalid_discovery_visibility",
            Self::SelfLoopEdge { .. } => "self_loop_edge",
            Self::ConflictingEdgeMutation { .. } => "conflicting_edge_mutation",
            Self::RegionFull { .. } => "region_full",
            Self::EdgesFull { .. } => "edges_full",
            Self::EmptyRoomBlueprint => "empty_room_blueprint",
            Self::UnknownZone { .. } => "unknown_zone",
        }
    }
}

impl Display for AtlasError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoActiveRegion { region_id } => {
                write!(
                    formatter,
                    "active atlas region '{region_id}' does not exist"
                )
            }
            Self::InvalidId { id } => write!(
                formatter,
                "atlas id '{id}' must match [a-z0-9_-]{{1,{MAXIMUM_ATLAS_ID_LEN}}}"
            ),
            Self::EmptyName => formatter.write_str("atlas place or region name must not be empty"),
            Self::EmptyEdgeLabel => formatter.write_str("atlas edge label must not be empty"),
            Self::EmptyMedia => formatter.write_str("cached plate media name must not be empty"),
            Self::UnknownPlace { place_id } => {
                write!(formatter, "atlas place '{place_id}' does not exist")
            }
            Self::HiddenPlace { place_id } => {
                write!(formatter, "atlas place '{place_id}' is still hidden")
            }
            Self::UnknownEdge { edge_id } => {
                write!(formatter, "atlas edge '{edge_id}' does not exist")
            }
            Self::HiddenEdge { edge_id } => {
                write!(formatter, "atlas edge '{edge_id}' is still hidden")
            }
            Self::EdgeNotConnected { edge_id, from, to } => write!(
                formatter,
                "atlas edge '{edge_id}' does not connect '{from}' to '{to}'"
            ),
            Self::EdgeBlocked {
                edge_id,
                state,
                reason,
            } => match reason {
                Some(detail) => write!(
                    formatter,
                    "atlas edge '{edge_id}' is {}: {detail}",
                    state.key()
                ),
                None => write!(formatter, "atlas edge '{edge_id}' is {}", state.key()),
            },
            Self::UnreachablePlace { from, to } => {
                write!(formatter, "no open path connects '{from}' to '{to}'")
            }
            Self::InvalidDiscoveryVisibility {
                place_id,
                visibility,
            } => write!(
                formatter,
                "discovery for '{place_id}' has visibility '{}', expected rumored or seen",
                visibility.key()
            ),
            Self::SelfLoopEdge { place_id } => {
                write!(
                    formatter,
                    "atlas edge cannot connect '{place_id}' to itself"
                )
            }
            Self::ConflictingEdgeMutation { edge_id } => write!(
                formatter,
                "mutation cannot both lock and unlock atlas edge '{edge_id}'"
            ),
            Self::RegionFull { maximum_places } => {
                write!(formatter, "atlas region reached {maximum_places} places")
            }
            Self::EdgesFull { maximum_edges } => {
                write!(formatter, "atlas region reached {maximum_edges} edges")
            }
            Self::EmptyRoomBlueprint => formatter.write_str(
                "room blueprint requires non-empty architecture, entry_threshold, and zones",
            ),
            Self::UnknownZone { place_id, zone_id } => write!(
                formatter,
                "room zone '{zone_id}' does not exist in blueprint for '{place_id}'"
            ),
        }
    }
}

impl std::error::Error for AtlasError {}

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

impl WorldAtlas {
    /// Seeds the default Free Roam starting hub (`Lantern Crossroads`) with three visible adjacent
    /// landmarks connected by open bidirectional streets and a canonical starting room blueprint.
    #[must_use]
    pub fn seed_free_roam() -> Self {
        let mut start = PlaceNode::empty(
            FREE_ROAM_START_ID.to_owned(),
            "Lantern Crossroads".to_owned(),
            PlaceScale::Site,
            PlaceKind::Landmark,
            DiscoveryState::Visited,
            DEFAULT_START_POS,
            "A cobbled town square lit by iron pole lanterns where three lively lanes meet."
                .to_owned(),
        );
        let entrance =
            "South cobblestone approach entering Lantern Crossroads facing the open square."
                .to_owned();
        start.room_blueprint = Some(RoomBlueprint {
            architecture: "Open cobbled town square framed by weathered timber-and-stone eaves, \
                a stone tavern facade to the northwest, an arched market entrance to the north, \
                and iron street-lantern posts along the perimeter."
                .to_owned(),
            lighting: "Cool misty dawn daylight warmed by glowing amber iron street lanterns and \
                golden light spilling from the tavern windows."
                .to_owned(),
            palette: "Wet slate-grey cobblestones, warm honey timber, tarnished iron, soft dawn \
                mist, and amber lantern glow."
                .to_owned(),
            entry_threshold: entrance.clone(),
            zones: vec![
                RoomZone {
                    id: "tavern_front".to_owned(),
                    name: "Wayfarer's Rest Doorway".to_owned(),
                    screen_position: ScreenPosition::Left,
                    description: "Heavy oak tavern door beneath a hanging iron lantern and \
                        glowing leaded amber windows."
                        .to_owned(),
                },
                RoomZone {
                    id: "central_cobbles".to_owned(),
                    name: "Central Crossroads".to_owned(),
                    screen_position: ScreenPosition::Center,
                    description: "Wet cobbled square around a tall wrought-iron lantern post \
                        where three lively lanes converge."
                        .to_owned(),
                },
                RoomZone {
                    id: "charter_post".to_owned(),
                    name: "Charter Board Shelter".to_owned(),
                    screen_position: ScreenPosition::Right,
                    description: "Timber-roofed oak notice board pinned with wax-sealed bounties, \
                        road warnings, and courier postings."
                        .to_owned(),
                },
                RoomZone {
                    id: "market_arch".to_owned(),
                    name: "Market Lane Archway".to_owned(),
                    screen_position: ScreenPosition::Background,
                    description: "Weathered stone archway opening north into canvas-canopied \
                        merchant stalls strung with copper lamps."
                        .to_owned(),
                },
            ],
            discovered_features: Vec::new(),
        });
        start.room_state = Some(RoomState {
            party_staging: PartyStaging::Threshold { entrance },
            occupants: Vec::new(),
            state_changes: Vec::new(),
        });

        let mut nodes = BTreeMap::new();
        for node in [
            start,
            PlaceNode::empty(
                "wayfarers_rest".to_owned(),
                "The Wayfarer's Rest".to_owned(),
                PlaceScale::Site,
                PlaceKind::Tavern,
                DiscoveryState::Seen,
                [28, 38],
                "A warm timber-and-stone tavern with glowing leaded windows northwest of the \
                 square."
                    .to_owned(),
            ),
            PlaceNode::empty(
                "charter_board".to_owned(),
                "The Charter Board".to_owned(),
                PlaceScale::Site,
                PlaceKind::Landmark,
                DiscoveryState::Seen,
                [72, 40],
                "A sheltered oak notice board pinned with local bounties, road warnings, and \
                 courier postings."
                    .to_owned(),
            ),
            PlaceNode::empty(
                "market_lane".to_owned(),
                "Market Lane".to_owned(),
                PlaceScale::Site,
                PlaceKind::Market,
                DiscoveryState::Seen,
                [50, 24],
                "A canvas-canopied merchant lane stretching north beneath strings of copper lamps."
                    .to_owned(),
            ),
        ] {
            nodes.insert(node.id.clone(), node);
        }

        let edges = vec![
            PlaceEdge::open_bidirectional(
                "edge_lantern_crossroads_wayfarers_rest".to_owned(),
                FREE_ROAM_START_ID.to_owned(),
                "wayfarers_rest".to_owned(),
                "Cobblestone walk to The Wayfarer's Rest".to_owned(),
                EdgeKind::Street,
                Some(CompassDir::Nw),
                2,
            ),
            PlaceEdge::open_bidirectional(
                "edge_lantern_crossroads_charter_board".to_owned(),
                FREE_ROAM_START_ID.to_owned(),
                "charter_board".to_owned(),
                "Lantern-lit path to The Charter Board".to_owned(),
                EdgeKind::Street,
                Some(CompassDir::Ne),
                1,
            ),
            PlaceEdge::open_bidirectional(
                "edge_lantern_crossroads_market_lane".to_owned(),
                FREE_ROAM_START_ID.to_owned(),
                "market_lane".to_owned(),
                "North archway into Market Lane".to_owned(),
                EdgeKind::Street,
                Some(CompassDir::N),
                3,
            ),
        ];

        let mut regions = BTreeMap::new();
        regions.insert(
            FREE_ROAM_REGION_ID.to_owned(),
            RegionAtlas {
                id: FREE_ROAM_REGION_ID.to_owned(),
                title: "Lantern Crossroads".to_owned(),
                look: "Warm cobblestone lanes, weathered stone arches, timber eaves, and hanging \
                       iron lanterns at dusk."
                    .to_owned(),
                backdrop_media: None,
                nodes,
                edges,
            },
        );

        Self {
            active_region_id: FREE_ROAM_REGION_ID.to_owned(),
            regions,
            party_location: FREE_ROAM_START_ID.to_owned(),
            npc_portraits: BTreeMap::new(),
            npc_visual_conditions: BTreeMap::new(),
        }
    }

    /// Seeds a region atlas from authored places and links without exposing unvisited areas.
    ///
    /// The starting place begins as [`DiscoveryState::Visited`] at `[50, 56]`. Places directly
    /// adjacent to the starting place through a non-`Hidden` edge start as [`DiscoveryState::Seen`]
    /// unless overridden on [`SeedPlace::visibility`]; all deeper places start as
    /// [`DiscoveryState::Hidden`].
    pub fn seed_from_named_places(
        region_id: impl Into<String>,
        region_title: impl Into<String>,
        starting_id: impl Into<String>,
        starting_name: impl Into<String>,
        places: &[SeedPlace],
    ) -> Result<Self, AtlasError> {
        let region_id = region_id.into();
        let region_title = region_title.into();
        let starting_id = starting_id.into();
        let starting_name = starting_name.into();

        validate_id(&region_id)?;
        validate_id(&starting_id)?;
        if region_title.trim().is_empty() || starting_name.trim().is_empty() {
            return Err(AtlasError::EmptyName);
        }

        let seed_by_id = index_seed_places(places)?;
        let total = seed_by_id.len() + usize::from(!seed_by_id.contains_key(starting_id.as_str()));
        if total > MAXIMUM_PLACES_PER_REGION {
            return Err(AtlasError::RegionFull {
                maximum_places: MAXIMUM_PLACES_PER_REGION,
            });
        }

        let edges = collect_seed_edges(places, &starting_id, &seed_by_id)?;
        let nodes = place_seeded_nodes(&starting_id, &starting_name, &seed_by_id, &edges);

        let mut regions = BTreeMap::new();
        regions.insert(
            region_id.clone(),
            RegionAtlas {
                id: region_id.clone(),
                title: region_title.trim().to_owned(),
                look: String::new(),
                backdrop_media: None,
                nodes,
                edges,
            },
        );

        Ok(Self {
            active_region_id: region_id,
            regions,
            party_location: starting_id,
            npc_portraits: BTreeMap::new(),
            npc_visual_conditions: BTreeMap::new(),
        })
    }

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

/// Detects legacy un-timestamped multi-session plate names (`plate-<8hex>-<kind>-<ordinal>.png`)
/// whose in-memory ordinal reset to `1` across container deploys and could overwrite earlier
/// rooms' anchor plates (`ALPHA-128`).
#[must_use]
pub(crate) fn is_legacy_colliding_plate_name(media: &str) -> bool {
    let stem = media
        .trim()
        .rsplit_once('.')
        .map_or(media.trim(), |(base, _)| base);
    let parts: Vec<&str> = stem.split('-').collect();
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
    let stem = media
        .trim()
        .rsplit_once('.')
        .map_or(media.trim(), |(base, _)| base);
    let parts: Vec<&str> = stem.split('-').collect();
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
        if let Some(cached) = self
            .npc_portraits
            .get(&slug)
            .map(String::as_str)
            .map(str::trim)
            .filter(|media| !media.is_empty())
        {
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
        self.npc_visual_conditions
            .get(&slug)
            .map(String::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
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

        let migrated_portrait = self.npc_portraits.get(&new_slug).cloned();
        let migrated_condition = self.npc_visual_conditions.get(&new_slug).cloned();
        let conditions = self.npc_visual_conditions.clone();

        for region in self.regions.values_mut() {
            for node in region.nodes.values_mut() {
                if let Some(room_state) = node.room_state.as_mut() {
                    let old_idx = room_state
                        .occupants
                        .iter()
                        .position(|occ| npc_name_matches(&occ.name, clean_old, &old_slug));
                    let new_idx = room_state
                        .occupants
                        .iter()
                        .position(|occ| npc_name_matches(&occ.name, clean_new, &new_slug));
                    match (old_idx, new_idx) {
                        (Some(oi), Some(ni)) if oi != ni => {
                            let old_occ = room_state.occupants.remove(oi);
                            let target_idx = if oi < ni { ni - 1 } else { ni };
                            if let Some(target) = room_state.occupants.get_mut(target_idx) {
                                if target.portrait_media.is_none() {
                                    target.portrait_media = old_occ
                                        .portrait_media
                                        .or_else(|| migrated_portrait.clone());
                                }
                                if target.look.trim().is_empty() {
                                    target.look = clean_look.clone().unwrap_or(old_occ.look);
                                }
                                if target.voice_gender.is_none() {
                                    target.voice_gender = old_occ.voice_gender;
                                }
                                if target.voice_age.is_none() {
                                    target.voice_age = old_occ.voice_age;
                                }
                            }
                            node.npcs =
                                mirror_occupants_to_npcs(&room_state.occupants, &conditions);
                            changed = true;
                        }
                        (Some(oi), _) => {
                            if let Some(occ) = room_state.occupants.get_mut(oi) {
                                occ.name = clean_new.to_owned();
                                if let Some(look) = &clean_look {
                                    occ.look = look.clone();
                                }
                                if occ.portrait_media.is_none() {
                                    occ.portrait_media = migrated_portrait.clone();
                                }
                            }
                            node.npcs =
                                mirror_occupants_to_npcs(&room_state.occupants, &conditions);
                            changed = true;
                        }
                        (None, Some(ni)) => {
                            if let Some(occ) = room_state.occupants.get_mut(ni)
                                && occ.portrait_media.is_none()
                                && migrated_portrait.is_some()
                            {
                                occ.portrait_media = migrated_portrait.clone();
                                changed = true;
                            }
                            if changed {
                                node.npcs =
                                    mirror_occupants_to_npcs(&room_state.occupants, &conditions);
                            }
                        }
                        (None, None) => {}
                    }
                } else {
                    let old_idx = node
                        .npcs
                        .iter()
                        .position(|npc| npc_name_matches(&npc.name, clean_old, &old_slug));
                    let new_idx = node
                        .npcs
                        .iter()
                        .position(|npc| npc_name_matches(&npc.name, clean_new, &new_slug));
                    match (old_idx, new_idx) {
                        (Some(oi), Some(ni)) if oi != ni => {
                            let old_npc = node.npcs.remove(oi);
                            let target_idx = if oi < ni { ni - 1 } else { ni };
                            if let Some(target) = node.npcs.get_mut(target_idx) {
                                if target.portrait_media.is_none() {
                                    target.portrait_media = old_npc
                                        .portrait_media
                                        .or_else(|| migrated_portrait.clone());
                                }
                                if target.visual_condition.is_none() {
                                    target.visual_condition = old_npc
                                        .visual_condition
                                        .or_else(|| migrated_condition.clone());
                                }
                                if target.look.trim().is_empty() {
                                    target.look = clean_look.clone().unwrap_or(old_npc.look);
                                }
                            }
                            changed = true;
                        }
                        (Some(oi), _) => {
                            if let Some(npc) = node.npcs.get_mut(oi) {
                                npc.name = clean_new.to_owned();
                                if let Some(look) = &clean_look {
                                    npc.look = look.clone();
                                }
                                if npc.portrait_media.is_none() {
                                    npc.portrait_media = migrated_portrait.clone();
                                }
                                if npc.visual_condition.is_none() {
                                    npc.visual_condition = migrated_condition.clone();
                                }
                            }
                            changed = true;
                        }
                        _ => {}
                    }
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
            let trimmed = change.trim();
            if trimmed.is_empty()
                || staged
                    .state_changes
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(trimmed))
            {
                continue;
            }
            staged.state_changes.push(trimmed.to_owned());
            added_state_change = true;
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

    /// Returns all non-`Hidden` place ids reachable from `party_location` by traversing only
    /// [`EdgeState::Open`] edges.
    #[must_use]
    pub fn reachable_place_ids(&self) -> BTreeSet<String> {
        let Some(region) = self.active_region() else {
            return BTreeSet::new();
        };
        reachable_in_region(region, &self.party_location)
    }

    /// Atomically applies one spatial transition, zero or more discoveries, and zero or more place
    /// or edge mutations to the active region. On any error, the atlas is left unchanged.
    pub fn apply_spatial_update(
        &mut self,
        update: SpatialUpdate,
        discoveries: &[PlaceDiscovery],
        mutations: &[PlaceMutation],
    ) -> Result<SpatialApplyOutcome, AtlasError> {
        let Some(existing_region) = self.regions.get(&self.active_region_id) else {
            return Err(AtlasError::NoActiveRegion {
                region_id: self.active_region_id.clone(),
            });
        };
        if !existing_region.nodes.contains_key(&self.party_location) {
            return Err(AtlasError::UnknownPlace {
                place_id: self.party_location.clone(),
            });
        }

        let mut staged_region = existing_region.clone();
        let mut staged_location = self.party_location.clone();
        let from_place_id = staged_location.clone();
        let mut discovered_ids = Vec::new();

        // Apply edge unlocks first so a turn that unlocks a gate and walks through it succeeds.
        validate_mutations_and_apply_unlocks(&mut staged_region, mutations)?;

        let (moved, blocked_reason) = apply_primary_update(
            &mut staged_region,
            &mut staged_location,
            update,
            &mut discovered_ids,
        )?;

        for discovery in discoveries {
            if let Some(discovered_id) =
                apply_discovery(&mut staged_region, &staged_location, discovery)?
            {
                discovered_ids.push(discovered_id);
            }
        }

        for mutation in mutations {
            apply_mutation_post(&mut staged_region, mutation)?;
        }

        self.regions
            .insert(self.active_region_id.clone(), staged_region);
        self.party_location = staged_location.clone();

        Ok(SpatialApplyOutcome {
            moved,
            from_place_id,
            to_place_id: staged_location,
            discovered_ids,
            blocked_reason,
        })
    }

    /// Renders a compact, bounded factual summary of the region look, party's current place,
    /// visible exits (with travel time), and known visited/seen/rumored places (with concise
    /// summaries and open hooks) for Storyteller turn-fact injection.
    #[must_use]
    pub fn render_storyteller_context(&self) -> String {
        let Some(region) = self.active_region() else {
            return String::new();
        };
        let mut out = String::new();
        let _ = writeln!(out, "Region: {} ({})", region.title, region.id);
        let region_look = region.look.trim();
        if !region_look.is_empty() {
            let _ = writeln!(out, "Region look: {region_look}");
        }

        if let Some(current) = region.nodes.get(&self.party_location) {
            let _ = writeln!(
                out,
                "Current place: {} [id={}; kind={}; scale={}; state={}]",
                current.name,
                current.id,
                current.kind.key(),
                current.scale.key(),
                current.visibility.key()
            );
            if !current.summary.is_empty() {
                let _ = writeln!(out, "Summary: {}", current.summary);
            }
            if !current.open_hooks.is_empty() {
                let _ = writeln!(out, "Open hooks: {}", current.open_hooks.join("; "));
            }
        }

        append_visible_exits(&mut out, region, &self.party_location);
        append_known_places(&mut out, region, &self.party_location);
        out
    }

    /// Builds a strict fog-of-war-safe projection for player clients.
    ///
    /// Every `Hidden` node and `Hidden` edge (plus any edge touching a `Hidden` node) is omitted.
    /// On `Rumored` and `Seen` nodes, interior data (`cached_plate`, `npcs`, `clue_ids`,
    /// `open_hooks`, `thing_notes`) is redacted; `Rumored` nodes also redact `summary`.
    #[must_use]
    pub fn project_for_player(&self) -> AtlasPlayerView {
        let Some(region) = self.active_region() else {
            return AtlasPlayerView::default();
        };
        let reachable = reachable_in_region(region, &self.party_location);
        let visible_ids: BTreeSet<&str> = region
            .nodes
            .values()
            .filter(|node| node.visibility.is_visible_to_player())
            .map(|node| node.id.as_str())
            .collect();

        let places = region
            .nodes
            .values()
            .filter(|node| node.visibility.is_visible_to_player())
            .map(|node| project_place(node, &self.party_location, &reachable, &visible_ids))
            .collect();

        let edges = region
            .edges
            .iter()
            .filter(|edge| {
                edge.state != EdgeState::Hidden
                    && visible_ids.contains(edge.from.as_str())
                    && visible_ids.contains(edge.to.as_str())
            })
            .map(|edge| AtlasPlayerEdge {
                id: edge.id.clone(),
                from: edge.from.clone(),
                to: edge.to.clone(),
                bidirectional: edge.bidirectional,
                label: edge.label.clone(),
                kind: edge.kind,
                compass: edge.compass,
                travel_minutes: edge.travel_minutes,
                state: edge.state,
                lock_reason: edge.lock_reason.clone(),
            })
            .collect();

        AtlasPlayerView {
            region_id: region.id.clone(),
            region_title: region.title.clone(),
            backdrop_media: region.backdrop_media.clone(),
            party_location: self.party_location.clone(),
            places,
            edges,
        }
    }

    fn require_node_mut(&mut self, place_id: &str) -> Result<&mut PlaceNode, AtlasError> {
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

fn validate_id(id: &str) -> Result<(), AtlasError> {
    if is_valid_atlas_id(id) {
        Ok(())
    } else {
        Err(AtlasError::InvalidId { id: id.to_owned() })
    }
}

fn normalize_optional_text(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|trimmed| !trimmed.is_empty())
        .map(str::to_owned)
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
        let trimmed = feature.trim();
        if trimmed.is_empty()
            || discovered_features
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        discovered_features.push(trimmed.to_owned());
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
        let trimmed = change.trim();
        if trimmed.is_empty()
            || state_changes
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        state_changes.push(trimmed.to_owned());
        if state_changes.len() >= MAXIMUM_ROOM_STATE_CHANGES {
            break;
        }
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
        && let Some(media) = room_state
            .occupants
            .iter()
            .find(|occ| npc_name_matches(&occ.name, wanted_name, wanted_slug))
            .and_then(|occ| occ.portrait_media.as_deref())
            .map(str::trim)
            .filter(|media| !media.is_empty())
    {
        return Some(media);
    }
    node.npcs
        .iter()
        .find(|npc| npc_name_matches(&npc.name, wanted_name, wanted_slug))
        .and_then(|npc| npc.portrait_media.as_deref())
        .map(str::trim)
        .filter(|media| !media.is_empty())
}

fn index_seed_places(places: &[SeedPlace]) -> Result<BTreeMap<&str, &SeedPlace>, AtlasError> {
    let mut seed_by_id = BTreeMap::new();
    for place in places {
        validate_id(&place.id)?;
        if place.name.trim().is_empty() {
            return Err(AtlasError::EmptyName);
        }
        if let Some(parent_id) = &place.parent_id {
            validate_id(parent_id)?;
        }
        seed_by_id.insert(place.id.as_str(), place);
    }
    Ok(seed_by_id)
}

fn collect_seed_edges(
    places: &[SeedPlace],
    starting_id: &str,
    seed_by_id: &BTreeMap<&str, &SeedPlace>,
) -> Result<Vec<PlaceEdge>, AtlasError> {
    let mut edges = Vec::new();
    for place in places {
        for link in &place.links {
            validate_id(&link.to)?;
            if link.to == place.id {
                return Err(AtlasError::SelfLoopEdge {
                    place_id: place.id.clone(),
                });
            }
            if link.to != starting_id && !seed_by_id.contains_key(link.to.as_str()) {
                return Err(AtlasError::UnknownPlace {
                    place_id: link.to.clone(),
                });
            }
            if link.label.trim().is_empty() {
                return Err(AtlasError::EmptyEdgeLabel);
            }
            let duplicate = edges.iter().any(|existing: &PlaceEdge| {
                existing.connects(&place.id, &link.to)
                    || (link.bidirectional && existing.connects(&link.to, &place.id))
            });
            if duplicate {
                continue;
            }
            if edges.len() >= MAXIMUM_EDGES_PER_REGION {
                return Err(AtlasError::EdgesFull {
                    maximum_edges: MAXIMUM_EDGES_PER_REGION,
                });
            }
            let edge_id = make_unique_edge_id(&edges, &place.id, &link.to);
            edges.push(PlaceEdge {
                id: edge_id,
                from: place.id.clone(),
                to: link.to.clone(),
                bidirectional: link.bidirectional,
                label: link.label.trim().to_owned(),
                kind: link.kind,
                compass: link.compass,
                travel_minutes: if link.travel_minutes == 0 {
                    link.kind.default_travel_minutes()
                } else {
                    link.travel_minutes
                },
                state: link.state,
                lock_reason: normalize_optional_text(link.lock_reason.as_deref()),
            });
        }
    }
    Ok(edges)
}

fn place_seeded_nodes(
    starting_id: &str,
    starting_name: &str,
    seed_by_id: &BTreeMap<&str, &SeedPlace>,
    edges: &[PlaceEdge],
) -> BTreeMap<String, PlaceNode> {
    let adjacent_to_start: BTreeSet<&str> = edges
        .iter()
        .filter(|edge| edge.state != EdgeState::Hidden)
        .filter_map(|edge| edge.target_from(starting_id))
        .collect();

    let mut nodes = BTreeMap::new();
    let start_node = match seed_by_id.get(starting_id).copied() {
        Some(seed) => build_seeded_node(seed, DiscoveryState::Visited, DEFAULT_START_POS),
        None => PlaceNode::empty(
            starting_id.to_owned(),
            starting_name.trim().to_owned(),
            PlaceScale::Site,
            PlaceKind::Landmark,
            DiscoveryState::Visited,
            DEFAULT_START_POS,
            String::new(),
        ),
    };
    nodes.insert(starting_id.to_owned(), start_node);

    let mut queue = VecDeque::from([starting_id.to_owned()]);
    while let Some(anchor_id) = queue.pop_front() {
        let Some(anchor_pos) = nodes.get(&anchor_id).map(|node| node.pos) else {
            continue;
        };
        for edge in edges {
            let Some(next_id) = edge.target_from(&anchor_id) else {
                continue;
            };
            if nodes.contains_key(next_id) {
                continue;
            }
            let Some(seed) = seed_by_id.get(next_id).copied() else {
                continue;
            };
            let visibility = seed.visibility.unwrap_or_else(|| {
                if adjacent_to_start.contains(next_id) {
                    DiscoveryState::Seen
                } else {
                    DiscoveryState::Hidden
                }
            });
            let occupied: Vec<[u8; 2]> = nodes.values().map(|node| node.pos).collect();
            let pos = solve_node_position(anchor_pos, edge.compass, next_id, &occupied);
            nodes.insert(next_id.to_owned(), build_seeded_node(seed, visibility, pos));
            queue.push_back(next_id.to_owned());
        }
    }

    for (&place_id, &seed) in seed_by_id {
        if nodes.contains_key(place_id) {
            continue;
        }
        let visibility = seed.visibility.unwrap_or(DiscoveryState::Hidden);
        let occupied: Vec<[u8; 2]> = nodes.values().map(|node| node.pos).collect();
        let pos = solve_node_position(DEFAULT_START_POS, None, place_id, &occupied);
        nodes.insert(
            place_id.to_owned(),
            build_seeded_node(seed, visibility, pos),
        );
    }

    nodes
}

fn build_seeded_node(seed: &SeedPlace, visibility: DiscoveryState, pos: [u8; 2]) -> PlaceNode {
    let mut node = PlaceNode::empty(
        seed.id.clone(),
        seed.name.trim().to_owned(),
        seed.scale,
        seed.kind,
        visibility,
        pos,
        seed.summary.trim().to_owned(),
    );
    node.parent_id.clone_from(&seed.parent_id);
    node.battle_level.clone_from(&seed.battle_level);
    node
}

fn append_visible_exits(out: &mut String, region: &RegionAtlas, party_location: &str) {
    let exits: Vec<(&PlaceEdge, &PlaceNode)> = region
        .edges
        .iter()
        .filter(|edge| edge.state != EdgeState::Hidden)
        .filter_map(|edge| {
            let target_id = edge.target_from(party_location)?;
            let target = region.nodes.get(target_id)?;
            target
                .visibility
                .is_visible_to_player()
                .then_some((edge, target))
        })
        .take(MAXIMUM_CONTEXT_EXITS)
        .collect();

    if exits.is_empty() {
        out.push_str("Visible exits: none\n");
        return;
    }
    out.push_str("Visible exits:\n");
    for (edge, target) in exits {
        let compass = edge.compass.map_or("none", CompassDir::key);
        let travel_minutes = if edge.travel_minutes == 0 {
            edge.kind.default_travel_minutes()
        } else {
            edge.travel_minutes
        };
        let _ = write!(
            out,
            "- {} (id={}, via={}, kind={}, dir={}, travel={}m, state={}",
            target.name,
            target.id,
            edge.id,
            edge.kind.key(),
            compass,
            travel_minutes,
            edge.state.key()
        );
        if let Some(reason) = &edge.lock_reason {
            let _ = write!(out, ", reason={reason}");
        }
        let _ = writeln!(out, "): {}", edge.label);
    }
}

fn truncate_context_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let keep = max_chars.saturating_sub(3);
    let mut clipped: String = trimmed.chars().take(keep).collect();
    if let Some(last_space) = clipped.rfind(' ')
        && last_space > keep / 2
    {
        clipped.truncate(last_space);
    }
    clipped.push_str("...");
    clipped
}

fn append_known_places(out: &mut String, region: &RegionAtlas, party_location: &str) {
    let mut known: Vec<&PlaceNode> = region
        .nodes
        .values()
        .filter(|node| node.visibility.is_visible_to_player() && node.id != party_location)
        .collect();
    known.sort_by(|left, right| {
        right
            .visibility
            .rank()
            .cmp(&left.visibility.rank())
            .then_with(|| left.id.cmp(&right.id))
    });
    known.truncate(MAXIMUM_CONTEXT_PLACES);

    if known.is_empty() {
        return;
    }
    out.push_str("Known places:\n");
    for place in known {
        let _ = write!(
            out,
            "- {} (id={}, {})",
            place.name,
            place.id,
            place.visibility.key()
        );
        if place.visibility == DiscoveryState::Rumored {
            if let Some(rumor) = &place.rumor_note {
                let _ = write!(
                    out,
                    ": {}",
                    truncate_context_text(rumor, MAXIMUM_CONTEXT_PLACE_SUMMARY_CHARS)
                );
            }
        } else if !place.summary.trim().is_empty() {
            let _ = write!(
                out,
                ": {}",
                truncate_context_text(&place.summary, MAXIMUM_CONTEXT_PLACE_SUMMARY_CHARS)
            );
        }
        if !place.open_hooks.is_empty() {
            let hooks: Vec<String> = place
                .open_hooks
                .iter()
                .take(MAXIMUM_CONTEXT_PLACE_HOOKS)
                .map(|hook| truncate_context_text(hook, 80))
                .collect();
            let _ = write!(out, " [hooks: {}]", hooks.join("; "));
        }
        out.push('\n');
    }
}

fn project_place(
    node: &PlaceNode,
    party_location: &str,
    reachable: &BTreeSet<String>,
    visible_ids: &BTreeSet<&str>,
) -> AtlasPlayerPlace {
    let visited = node.visibility.is_visited();
    let parent_id = node
        .parent_id
        .as_ref()
        .filter(|pid| visible_ids.contains(pid.as_str()))
        .cloned();
    AtlasPlayerPlace {
        id: node.id.clone(),
        name: node.name.clone(),
        parent_id,
        scale: node.scale,
        kind: node.kind,
        visibility: node.visibility,
        x: node.pos[0],
        y: node.pos[1],
        here: node.id == party_location,
        reachable: reachable.contains(&node.id),
        plate: visited
            .then(|| node.cached_plate.as_ref().map(|plate| plate.media.clone()))
            .flatten(),
        summary: if node.visibility == DiscoveryState::Rumored {
            String::new()
        } else {
            node.summary.clone()
        },
        rumor_note: node.rumor_note.clone(),
        npcs: if visited {
            node.npcs.iter().map(|npc| npc.name.clone()).collect()
        } else {
            Vec::new()
        },
        clue_ids: if visited {
            node.clue_ids.clone()
        } else {
            Vec::new()
        },
        open_hooks: if visited {
            node.open_hooks.clone()
        } else {
            Vec::new()
        },
        thing_notes: if visited {
            node.thing_notes.clone()
        } else {
            BTreeMap::new()
        },
    }
}

fn reachable_in_region(region: &RegionAtlas, start_id: &str) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let Some(start) = region.nodes.get(start_id) else {
        return visited;
    };
    if start.visibility.is_hidden() {
        return visited;
    }

    let mut queue = VecDeque::new();
    visited.insert(start_id.to_owned());
    queue.push_back(start_id.to_owned());

    while let Some(current) = queue.pop_front() {
        for edge in &region.edges {
            if !edge.state.is_traversable() {
                continue;
            }
            let Some(next_id) = edge.target_from(&current) else {
                continue;
            };
            let Some(next_node) = region.nodes.get(next_id) else {
                continue;
            };
            if next_node.visibility.is_hidden() {
                continue;
            }
            if visited.insert(next_id.to_owned()) {
                queue.push_back(next_id.to_owned());
            }
        }
    }

    visited
}

fn validate_mutations_and_apply_unlocks(
    region: &mut RegionAtlas,
    mutations: &[PlaceMutation],
) -> Result<(), AtlasError> {
    for mutation in mutations {
        validate_id(&mutation.place_id)?;
        if let Some(unlock_id) = &mutation.unlock_edge_id {
            validate_id(unlock_id)?;
        }
        if let Some(lock_id) = &mutation.lock_edge_id {
            validate_id(lock_id)?;
        }
        if let (Some(unlock_id), Some(lock_id)) = (&mutation.unlock_edge_id, &mutation.lock_edge_id)
            && unlock_id == lock_id
        {
            return Err(AtlasError::ConflictingEdgeMutation {
                edge_id: unlock_id.clone(),
            });
        }
        if let Some(unlock_id) = &mutation.unlock_edge_id {
            let Some(edge) = region.edges.iter_mut().find(|edge| edge.id == *unlock_id) else {
                return Err(AtlasError::UnknownEdge {
                    edge_id: unlock_id.clone(),
                });
            };
            edge.state = EdgeState::Open;
            edge.lock_reason = None;
        }
    }
    Ok(())
}

fn apply_primary_update(
    region: &mut RegionAtlas,
    party_location: &mut String,
    update: SpatialUpdate,
    discovered_ids: &mut Vec<String>,
) -> Result<(bool, Option<String>), AtlasError> {
    match update {
        SpatialUpdate::Stay => Ok((false, None)),
        SpatialUpdate::MoveToKnown { place_id, edge_id } => {
            let moved = apply_move_to_known(region, party_location, &place_id, edge_id.as_deref())?;
            Ok((moved, None))
        }
        SpatialUpdate::DiscoverAndMove {
            id,
            name,
            kind,
            scale,
            parent_id,
            edge_label,
            edge_kind,
            compass,
            summary,
        } => {
            let moved = apply_discover_and_move(
                region,
                party_location,
                discovered_ids,
                DiscoverRequest {
                    id,
                    name,
                    kind,
                    scale,
                    parent_id,
                    edge_label,
                    edge_kind,
                    compass,
                    summary,
                },
            )?;
            Ok((moved, None))
        }
        SpatialUpdate::TravelBlocked {
            target_place_id,
            edge_id,
            reason,
        } => {
            validate_id(&target_place_id)?;
            let mut fallback_reason = None;
            if let Some(eid) = &edge_id {
                validate_id(eid)?;
                fallback_reason = region
                    .edges
                    .iter()
                    .find(|edge| edge.id == *eid)
                    .and_then(|edge| edge.lock_reason.clone());
            }
            let effective_reason = normalize_optional_text(Some(reason.as_str()))
                .or(fallback_reason)
                .or_else(|| Some("the way forward is blocked".to_owned()));
            Ok((false, effective_reason))
        }
    }
}

struct DiscoverRequest {
    id: String,
    name: String,
    kind: PlaceKind,
    scale: PlaceScale,
    parent_id: Option<String>,
    edge_label: String,
    edge_kind: EdgeKind,
    compass: Option<CompassDir>,
    summary: String,
}

fn apply_discover_and_move(
    region: &mut RegionAtlas,
    party_location: &mut String,
    discovered_ids: &mut Vec<String>,
    mut request: DiscoverRequest,
) -> Result<bool, AtlasError> {
    validate_id(&request.id)?;
    if region.nodes.contains_key(&request.id) {
        return apply_move_to_known(region, party_location, &request.id, None);
    }
    if request.name.trim().is_empty() {
        return Err(AtlasError::EmptyName);
    }
    if request.edge_label.trim().is_empty() {
        return Err(AtlasError::EmptyEdgeLabel);
    }
    if request.parent_id.as_deref() == Some(region.id.as_str()) {
        request.parent_id = None;
    }
    if let Some(pid) = &request.parent_id {
        validate_id(pid)?;
        if !region.nodes.contains_key(pid) {
            return Err(AtlasError::UnknownPlace {
                place_id: pid.clone(),
            });
        }
    }
    if region.nodes.len() >= MAXIMUM_PLACES_PER_REGION {
        return Err(AtlasError::RegionFull {
            maximum_places: MAXIMUM_PLACES_PER_REGION,
        });
    }
    if region.edges.len() >= MAXIMUM_EDGES_PER_REGION {
        return Err(AtlasError::EdgesFull {
            maximum_edges: MAXIMUM_EDGES_PER_REGION,
        });
    }

    let anchor_pos = region
        .nodes
        .get(party_location.as_str())
        .map_or(DEFAULT_START_POS, |node| node.pos);
    let occupied: Vec<[u8; 2]> = region.nodes.values().map(|node| node.pos).collect();
    let pos = solve_node_position(anchor_pos, request.compass, &request.id, &occupied);

    let mut node = PlaceNode::empty(
        request.id.clone(),
        request.name.trim().to_owned(),
        request.scale,
        request.kind,
        DiscoveryState::Visited,
        pos,
        request.summary.trim().to_owned(),
    );
    node.parent_id = request.parent_id;
    region.nodes.insert(request.id.clone(), node);

    let edge_id = make_unique_edge_id(&region.edges, party_location, &request.id);
    region.edges.push(PlaceEdge::open_bidirectional(
        edge_id,
        party_location.clone(),
        request.id.clone(),
        request.edge_label.trim().to_owned(),
        request.edge_kind,
        request.compass,
        request.edge_kind.default_travel_minutes(),
    ));
    discovered_ids.push(request.id.clone());
    *party_location = request.id;
    Ok(true)
}

fn apply_move_to_known(
    region: &mut RegionAtlas,
    party_location: &mut String,
    target_id: &str,
    edge_id: Option<&str>,
) -> Result<bool, AtlasError> {
    validate_id(target_id)?;
    let Some(target) = region.nodes.get(target_id) else {
        return Err(AtlasError::UnknownPlace {
            place_id: target_id.to_owned(),
        });
    };
    if target.visibility.is_hidden() {
        return Err(AtlasError::HiddenPlace {
            place_id: target_id.to_owned(),
        });
    }
    if target_id == party_location {
        return Ok(false);
    }

    if let Some(eid) = edge_id {
        validate_id(eid)?;
        let Some(edge) = region.edges.iter().find(|edge| edge.id == eid) else {
            return Err(AtlasError::UnknownEdge {
                edge_id: eid.to_owned(),
            });
        };
        if !edge.connects(party_location, target_id) {
            return Err(AtlasError::EdgeNotConnected {
                edge_id: eid.to_owned(),
                from: party_location.clone(),
                to: target_id.to_owned(),
            });
        }
        match edge.state {
            EdgeState::Open => {}
            EdgeState::Hidden => {
                return Err(AtlasError::HiddenEdge {
                    edge_id: eid.to_owned(),
                });
            }
            state @ (EdgeState::Locked | EdgeState::Blocked) => {
                return Err(AtlasError::EdgeBlocked {
                    edge_id: eid.to_owned(),
                    state,
                    reason: edge.lock_reason.clone(),
                });
            }
        }
    } else if !reachable_in_region(region, party_location).contains(target_id) {
        if let Some(blocked) = region.edges.iter().find(|edge| {
            edge.connects(party_location, target_id)
                && matches!(edge.state, EdgeState::Locked | EdgeState::Blocked)
        }) {
            return Err(AtlasError::EdgeBlocked {
                edge_id: blocked.id.clone(),
                state: blocked.state,
                reason: blocked.lock_reason.clone(),
            });
        }
        return Err(AtlasError::UnreachablePlace {
            from: party_location.clone(),
            to: target_id.to_owned(),
        });
    }

    if let Some(node) = region.nodes.get_mut(target_id)
        && node.visibility.rank() < DiscoveryState::Visited.rank()
    {
        node.visibility = DiscoveryState::Visited;
    }
    *party_location = target_id.to_owned();
    Ok(true)
}

fn apply_discovery(
    region: &mut RegionAtlas,
    party_location: &str,
    discovery: &PlaceDiscovery,
) -> Result<Option<String>, AtlasError> {
    validate_id(&discovery.id)?;
    let from_place_id = if discovery.from_place_id == region.id {
        party_location
    } else {
        discovery.from_place_id.as_str()
    };
    validate_id(from_place_id)?;
    if !matches!(
        discovery.visibility,
        DiscoveryState::Rumored | DiscoveryState::Seen
    ) {
        return Err(AtlasError::InvalidDiscoveryVisibility {
            place_id: discovery.id.clone(),
            visibility: discovery.visibility,
        });
    }
    if discovery.id == from_place_id {
        return Err(AtlasError::SelfLoopEdge {
            place_id: discovery.id.clone(),
        });
    }
    if !region.nodes.contains_key(from_place_id) {
        return Err(AtlasError::UnknownPlace {
            place_id: from_place_id.to_owned(),
        });
    }
    let parent_id = if discovery.parent_id.as_deref() == Some(region.id.as_str()) {
        None
    } else {
        discovery.parent_id.clone()
    };
    if let Some(pid) = &parent_id {
        validate_id(pid)?;
        if !region.nodes.contains_key(pid) {
            return Err(AtlasError::UnknownPlace {
                place_id: pid.clone(),
            });
        }
    }
    if discovery.name.trim().is_empty() {
        return Err(AtlasError::EmptyName);
    }
    if discovery.edge_label.trim().is_empty() {
        return Err(AtlasError::EmptyEdgeLabel);
    }

    let rumor_note = normalize_optional_text(discovery.rumor_note.as_deref());
    let mut newly_revealed = false;

    if let Some(existing) = region.nodes.get_mut(&discovery.id) {
        if existing.visibility.is_hidden() {
            newly_revealed = true;
        }
        if existing.visibility.rank() < discovery.visibility.rank() {
            existing.visibility = discovery.visibility;
        }
        if let Some(note) = rumor_note {
            existing.rumor_note = Some(note);
        }
    } else {
        if region.nodes.len() >= MAXIMUM_PLACES_PER_REGION {
            return Err(AtlasError::RegionFull {
                maximum_places: MAXIMUM_PLACES_PER_REGION,
            });
        }
        let anchor_pos = region
            .nodes
            .get(from_place_id)
            .map_or(DEFAULT_START_POS, |node| node.pos);
        let occupied: Vec<[u8; 2]> = region.nodes.values().map(|node| node.pos).collect();
        let pos = solve_node_position(anchor_pos, discovery.compass, &discovery.id, &occupied);

        let mut node = PlaceNode::empty(
            discovery.id.clone(),
            discovery.name.trim().to_owned(),
            discovery.scale,
            discovery.kind,
            discovery.visibility,
            pos,
            String::new(),
        );
        node.parent_id = parent_id;
        node.rumor_note = rumor_note;
        region.nodes.insert(discovery.id.clone(), node);
        newly_revealed = true;
    }

    if let Some(existing_edge) = region
        .edges
        .iter_mut()
        .find(|edge| edge.connects(from_place_id, &discovery.id))
    {
        if existing_edge.state == EdgeState::Hidden {
            existing_edge.state = EdgeState::Open;
        }
    } else {
        if region.edges.len() >= MAXIMUM_EDGES_PER_REGION {
            return Err(AtlasError::EdgesFull {
                maximum_edges: MAXIMUM_EDGES_PER_REGION,
            });
        }
        let edge_id = make_unique_edge_id(&region.edges, from_place_id, &discovery.id);
        region.edges.push(PlaceEdge::open_bidirectional(
            edge_id,
            from_place_id.to_owned(),
            discovery.id.clone(),
            discovery.edge_label.trim().to_owned(),
            discovery.edge_kind,
            discovery.compass,
            discovery.edge_kind.default_travel_minutes(),
        ));
    }

    Ok(newly_revealed.then(|| discovery.id.clone()))
}

fn apply_mutation_post(
    region: &mut RegionAtlas,
    mutation: &PlaceMutation,
) -> Result<(), AtlasError> {
    let Some(node) = region.nodes.get_mut(&mutation.place_id) else {
        return Err(AtlasError::UnknownPlace {
            place_id: mutation.place_id.clone(),
        });
    };
    if mutation.mark_cleared {
        if node.visibility.is_hidden() {
            return Err(AtlasError::HiddenPlace {
                place_id: mutation.place_id.clone(),
            });
        }
        node.visibility = DiscoveryState::Cleared;
    }
    if mutation.plate_dirty
        && let Some(plate) = node.cached_plate.as_mut()
    {
        plate.dirty = true;
    }
    if let Some(hook) = normalize_optional_text(mutation.add_hook.as_deref())
        && !node.open_hooks.contains(&hook)
        && node.open_hooks.len() < MAXIMUM_HOOKS_PER_PLACE
    {
        node.open_hooks.push(hook);
    }
    if let Some(hook) = normalize_optional_text(mutation.remove_hook.as_deref()) {
        node.open_hooks.retain(|existing| existing != &hook);
    }
    if let Some(lock_id) = &mutation.lock_edge_id {
        let Some(edge) = region.edges.iter_mut().find(|edge| edge.id == *lock_id) else {
            return Err(AtlasError::UnknownEdge {
                edge_id: lock_id.clone(),
            });
        };
        edge.state = EdgeState::Locked;
        edge.lock_reason = normalize_optional_text(mutation.lock_reason.as_deref());
    }
    Ok(())
}

/// Computes a deterministic, collision-free coordinate inside `12..=88` relative to `anchor`.
fn solve_node_position(
    anchor: [u8; 2],
    compass: Option<CompassDir>,
    node_id: &str,
    occupied: &[[u8; 2]],
) -> [u8; 2] {
    let direction = compass.unwrap_or_else(|| fallback_compass_for_id(node_id));
    let (primary_dx, primary_dy) = direction.offset();
    let desired = clamp_coord(
        i32::from(anchor[0]) + primary_dx,
        i32::from(anchor[1]) + primary_dy,
    );
    if clears_all(desired, occupied) {
        return desired;
    }

    let base_index = direction.wheel_index();
    let len = COMPASS_WHEEL_16.len();
    for &radius_q in &COLLISION_RADII_QUARTERS {
        for step in 0..=8usize {
            let candidates: [usize; 2] = [
                (base_index + step) % len,
                (base_index + len - (step % len)) % len,
            ];
            let count = if step == 0 || step == 8 { 1 } else { 2 };
            for &index in &candidates[..count] {
                let (vx, vy) = COMPASS_WHEEL_16[index];
                let candidate = clamp_coord(
                    i32::from(anchor[0]) + (vx * radius_q) / 4,
                    i32::from(anchor[1]) + (vy * radius_q) / 4,
                );
                if clears_all(candidate, occupied) {
                    return candidate;
                }
            }
        }
    }

    // Canvas is densely packed: pick the deterministic grid point inside 12..=88 that maximizes
    // clearance from the nearest existing node, breaking ties by proximity to `desired`.
    let mut best = desired;
    let mut best_clearance = min_dist_sq(desired, occupied);
    let mut best_target_dist = 0;

    let mut y = MINIMUM_MAP_COORD;
    while y <= MAXIMUM_MAP_COORD {
        let mut x = MINIMUM_MAP_COORD;
        while x <= MAXIMUM_MAP_COORD {
            let candidate = [x, y];
            let clearance = min_dist_sq(candidate, occupied);
            let target_dist = dist_sq(candidate, desired);
            if clearance > best_clearance
                || (clearance == best_clearance && target_dist < best_target_dist)
            {
                best = candidate;
                best_clearance = clearance;
                best_target_dist = target_dist;
            }
            x = x.saturating_add(FALLBACK_GRID_STEP);
        }
        y = y.saturating_add(FALLBACK_GRID_STEP);
    }

    best
}

fn fallback_compass_for_id(id: &str) -> CompassDir {
    // 64-bit FNV-1a gives a stable, platform-independent index with zero dependencies.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let bucket = u64::try_from(CompassDir::CARDINALS_8.len()).unwrap_or(8);
    let index = usize::try_from(hash % bucket).unwrap_or(0);
    CompassDir::CARDINALS_8[index]
}

fn clamp_coord(x: i32, y: i32) -> [u8; 2] {
    let clamped_x = x.clamp(i32::from(MINIMUM_MAP_COORD), i32::from(MAXIMUM_MAP_COORD));
    let clamped_y = y.clamp(i32::from(MINIMUM_MAP_COORD), i32::from(MAXIMUM_MAP_COORD));
    [
        u8::try_from(clamped_x).unwrap_or(MINIMUM_MAP_COORD),
        u8::try_from(clamped_y).unwrap_or(MINIMUM_MAP_COORD),
    ]
}

fn dist_sq(a: [u8; 2], b: [u8; 2]) -> i32 {
    let dx = i32::from(a[0]) - i32::from(b[0]);
    let dy = i32::from(a[1]) - i32::from(b[1]);
    dx * dx + dy * dy
}

fn min_dist_sq(candidate: [u8; 2], occupied: &[[u8; 2]]) -> i32 {
    occupied
        .iter()
        .map(|point| dist_sq(candidate, *point))
        .min()
        .unwrap_or(i32::MAX)
}

fn clears_all(candidate: [u8; 2], occupied: &[[u8; 2]]) -> bool {
    occupied
        .iter()
        .all(|point| dist_sq(candidate, *point) >= MINIMUM_NODE_SEPARATION_SQ)
}

fn make_unique_edge_id(existing: &[PlaceEdge], from: &str, to: &str) -> String {
    let from_part = &from[..from.len().min(24)];
    let to_part = &to[..to.len().min(24)];
    let base = format!("edge_{from_part}_{to_part}");
    if !existing.iter().any(|edge| edge.id == base) {
        return base;
    }
    for suffix in 2u32.. {
        let tail = format!("_{suffix}");
        let max_prefix = MAXIMUM_ATLAS_ID_LEN.saturating_sub(tail.len());
        let prefix = &base[..base.len().min(max_prefix)];
        let candidate = format!("{prefix}{tail}");
        if !existing.iter().any(|edge| edge.id == candidate) {
            return candidate;
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_enum_keys_match_serde<T>(variants: &[T], key_of: fn(T) -> &'static str)
    where
        T: Copy + Eq + fmt::Debug + Serialize + for<'de> Deserialize<'de>,
    {
        for &variant in variants {
            let key = key_of(variant);
            let encoded = serde_json::to_string(&variant).unwrap();
            assert_eq!(encoded, format!("\"{key}\""));
            let decoded: T = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, variant);
        }
    }

    #[test]
    fn closed_enums_serialize_as_lowercase_snake_case_matching_keys() {
        assert_enum_keys_match_serde(&PlaceScale::ALL, PlaceScale::key);
        assert_enum_keys_match_serde(&PlaceKind::ALL, PlaceKind::key);
        assert_enum_keys_match_serde(&DiscoveryState::ALL, DiscoveryState::key);
        assert_enum_keys_match_serde(&EdgeKind::ALL, EdgeKind::key);
        assert_enum_keys_match_serde(&EdgeState::ALL, EdgeState::key);
        assert_enum_keys_match_serde(&CompassDir::ALL, CompassDir::key);

        for variant in CompassDir::ALL {
            assert_eq!(CompassDir::from_key(variant.key()), Some(variant));
        }
        assert_eq!(CompassDir::from_key("ne"), Some(CompassDir::Ne));
        assert_eq!(CompassDir::from_key("unknown"), None);
    }

    #[test]
    fn valid_atlas_id_accepts_canonical_slugs_and_rejects_invalid_strings() {
        assert!(is_valid_atlas_id("lantern_crossroads"));
        assert!(is_valid_atlas_id("room-01_a"));
        assert!(is_valid_atlas_id(&"a".repeat(MAXIMUM_ATLAS_ID_LEN)));

        assert!(!is_valid_atlas_id(""));
        assert!(!is_valid_atlas_id(&"a".repeat(MAXIMUM_ATLAS_ID_LEN + 1)));
        assert!(!is_valid_atlas_id("LanternCrossroads"));
        assert!(!is_valid_atlas_id("lantern crossroads"));
        assert!(!is_valid_atlas_id("lantern/crossroads"));
    }

    #[test]
    fn seed_free_roam_creates_expected_hub_coordinates_and_open_bidirectional_edges() {
        let atlas = WorldAtlas::seed_free_roam();
        assert_eq!(atlas.active_region_id, "lantern_crossroads_region");
        assert_eq!(atlas.party_location, "lantern_crossroads");

        let region = atlas.active_region().unwrap();
        assert_eq!(region.nodes.len(), 4);
        assert_eq!(region.edges.len(), 3);

        let start = atlas.current_node().unwrap();
        assert_eq!(start.visibility, DiscoveryState::Visited);
        assert_eq!(start.pos, [50, 56]);

        assert_eq!(
            region.nodes["wayfarers_rest"].visibility,
            DiscoveryState::Seen
        );
        assert_eq!(region.nodes["wayfarers_rest"].pos, [28, 38]);
        assert_eq!(
            region.nodes["charter_board"].visibility,
            DiscoveryState::Seen
        );
        assert_eq!(region.nodes["charter_board"].pos, [72, 40]);
        assert_eq!(region.nodes["market_lane"].visibility, DiscoveryState::Seen);
        assert_eq!(region.nodes["market_lane"].pos, [50, 24]);

        for edge in &region.edges {
            assert!(edge.bidirectional);
            assert_eq!(edge.state, EdgeState::Open);
            assert!(is_valid_atlas_id(&edge.id));
        }

        let reachable = atlas.reachable_place_ids();
        assert_eq!(
            reachable,
            BTreeSet::from([
                "lantern_crossroads".to_owned(),
                "wayfarers_rest".to_owned(),
                "charter_board".to_owned(),
                "market_lane".to_owned(),
            ])
        );
    }

    #[test]
    fn compass_layout_solver_places_all_twelve_directions_deterministically_without_overlap() {
        let mut atlas_a = WorldAtlas::seed_from_named_places(
            "test_region",
            "Test Region",
            "hub",
            "Central Hub",
            &[],
        )
        .unwrap();
        let mut atlas_b = atlas_a.clone();

        let discoveries: Vec<PlaceDiscovery> = CompassDir::ALL
            .iter()
            .enumerate()
            .map(|(index, &dir)| PlaceDiscovery {
                id: format!("spoke_{index}_{}", dir.key()),
                name: format!("Spoke {}", dir.key()),
                kind: PlaceKind::Landmark,
                scale: PlaceScale::Site,
                parent_id: None,
                from_place_id: "hub".to_owned(),
                edge_label: format!("Path {}", dir.key()),
                edge_kind: EdgeKind::Road,
                compass: Some(dir),
                visibility: DiscoveryState::Seen,
                rumor_note: None,
            })
            .collect();

        atlas_a
            .apply_spatial_update(SpatialUpdate::Stay, &discoveries, &[])
            .unwrap();
        atlas_b
            .apply_spatial_update(SpatialUpdate::Stay, &discoveries, &[])
            .unwrap();

        assert_eq!(atlas_a, atlas_b);

        let coords: Vec<(&String, [u8; 2])> = atlas_a
            .active_region()
            .unwrap()
            .nodes
            .iter()
            .map(|(id, node)| (id, node.pos))
            .collect();
        assert_eq!(coords.len(), 13);

        for (id, pos) in &coords {
            assert!(
                (MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&pos[0])
                    && (MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&pos[1]),
                "node {id} placed out of bounds at {pos:?}"
            );
        }
        for i in 0..coords.len() {
            for j in (i + 1)..coords.len() {
                assert!(
                    dist_sq(coords[i].1, coords[j].1) >= MINIMUM_NODE_SEPARATION_SQ,
                    "nodes {} {:?} and {} {:?} overlap",
                    coords[i].0,
                    coords[i].1,
                    coords[j].0,
                    coords[j].1
                );
            }
        }
    }

    #[test]
    fn repeated_discoveries_in_same_direction_collide_cleanly_without_jumping_existing_nodes() {
        let mut atlas =
            WorldAtlas::seed_from_named_places("crowd_region", "Crowd Region", "hub", "Hub", &[])
                .unwrap();

        let mut recorded_positions: BTreeMap<String, [u8; 2]> = BTreeMap::new();
        recorded_positions.insert("hub".to_owned(), [50, 56]);

        for index in 0..8 {
            let id = format!("north_spot_{index}");
            let discovery = PlaceDiscovery {
                id: id.clone(),
                name: format!("North Spot {index}"),
                kind: PlaceKind::Street,
                scale: PlaceScale::Site,
                parent_id: None,
                from_place_id: "hub".to_owned(),
                edge_label: "North lane".to_owned(),
                edge_kind: EdgeKind::Street,
                compass: Some(CompassDir::N),
                visibility: DiscoveryState::Seen,
                rumor_note: None,
            };
            atlas
                .apply_spatial_update(SpatialUpdate::Stay, &[discovery], &[])
                .unwrap();

            for (prev_id, prev_pos) in &recorded_positions {
                assert_eq!(atlas.node(prev_id).unwrap().pos, *prev_pos);
            }
            let new_pos = atlas.node(&id).unwrap().pos;
            assert!((MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&new_pos[0]));
            assert!((MINIMUM_MAP_COORD..=MAXIMUM_MAP_COORD).contains(&new_pos[1]));
            for prev_pos in recorded_positions.values() {
                assert!(dist_sq(new_pos, *prev_pos) >= MINIMUM_NODE_SEPARATION_SQ);
            }
            recorded_positions.insert(id, new_pos);
        }
    }

    #[test]
    fn discover_and_move_deduplicates_existing_place_and_treats_it_as_move_to_known() {
        let mut atlas = WorldAtlas::seed_free_roam();
        let original_pos = atlas.node("wayfarers_rest").unwrap().pos;
        let original_name = atlas.node("wayfarers_rest").unwrap().name.clone();

        let outcome = atlas
            .apply_spatial_update(
                SpatialUpdate::DiscoverAndMove {
                    id: "wayfarers_rest".to_owned(),
                    name: "Duplicate Tavern Name".to_owned(),
                    kind: PlaceKind::Tavern,
                    scale: PlaceScale::Site,
                    parent_id: None,
                    edge_label: "Side door".to_owned(),
                    edge_kind: EdgeKind::Door,
                    compass: Some(CompassDir::S),
                    summary: "Should not overwrite existing place".to_owned(),
                },
                &[],
                &[],
            )
            .unwrap();

        assert!(outcome.moved);
        assert_eq!(outcome.from_place_id, "lantern_crossroads");
        assert_eq!(outcome.to_place_id, "wayfarers_rest");
        assert!(outcome.discovered_ids.is_empty());
        assert_eq!(atlas.active_region().unwrap().nodes.len(), 4);
        assert_eq!(atlas.active_region().unwrap().edges.len(), 3);

        let tavern = atlas.node("wayfarers_rest").unwrap();
        assert_eq!(tavern.pos, original_pos);
        assert_eq!(tavern.name, original_name);
        assert_eq!(tavern.visibility, DiscoveryState::Visited);
    }

    #[test]
    fn move_rejects_locked_blocked_and_hidden_destinations_atomically() {
        let mut atlas = WorldAtlas::seed_from_named_places(
            "crypt_region",
            "Sunken Crypt",
            "entry_hall",
            "Entry Hall",
            &[
                SeedPlace {
                    id: "entry_hall".to_owned(),
                    name: "Entry Hall".to_owned(),
                    kind: PlaceKind::Dungeon,
                    scale: PlaceScale::Room,
                    summary: "Damp stone steps.".to_owned(),
                    parent_id: None,
                    visibility: None,
                    links: vec![
                        SeedLink {
                            to: "iron_vault".to_owned(),
                            label: "Iron Vault Door".to_owned(),
                            kind: EdgeKind::Door,
                            compass: Some(CompassDir::E),
                            bidirectional: true,
                            state: EdgeState::Locked,
                            lock_reason: Some("Requires the brass seal".to_owned()),
                            travel_minutes: 1,
                        },
                        SeedLink {
                            to: "collapsed_gallery".to_owned(),
                            label: "Rubble-choked arch".to_owned(),
                            kind: EdgeKind::Door,
                            compass: Some(CompassDir::W),
                            bidirectional: true,
                            state: EdgeState::Blocked,
                            lock_reason: Some("Fallen masonry blocks the arch".to_owned()),
                            travel_minutes: 1,
                        },
                        SeedLink {
                            to: "secret_sanctum".to_owned(),
                            label: "Sliding flagstones".to_owned(),
                            kind: EdgeKind::Secret,
                            compass: Some(CompassDir::N),
                            bidirectional: true,
                            state: EdgeState::Hidden,
                            lock_reason: None,
                            travel_minutes: 1,
                        },
                    ],
                    battle_level: None,
                },
                SeedPlace {
                    id: "iron_vault".to_owned(),
                    name: "Iron Vault".to_owned(),
                    kind: PlaceKind::Room,
                    scale: PlaceScale::Room,
                    summary: "Treasury behind iron bars.".to_owned(),
                    parent_id: None,
                    visibility: None,
                    links: vec![],
                    battle_level: None,
                },
                SeedPlace {
                    id: "collapsed_gallery".to_owned(),
                    name: "Collapsed Gallery".to_owned(),
                    kind: PlaceKind::Room,
                    scale: PlaceScale::Room,
                    summary: "Dusty statue gallery.".to_owned(),
                    parent_id: None,
                    visibility: None,
                    links: vec![],
                    battle_level: None,
                },
                SeedPlace {
                    id: "secret_sanctum".to_owned(),
                    name: "Secret Sanctum".to_owned(),
                    kind: PlaceKind::Room,
                    scale: PlaceScale::Room,
                    summary: "Hidden shrine beneath the crypt.".to_owned(),
                    parent_id: None,
                    visibility: None,
                    links: vec![],
                    battle_level: None,
                },
            ],
        )
        .unwrap();

        let locked_err = atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "iron_vault".to_owned(),
                    edge_id: None,
                },
                &[],
                &[],
            )
            .unwrap_err();
        assert!(matches!(
            locked_err,
            AtlasError::EdgeBlocked {
                state: EdgeState::Locked,
                ..
            }
        ));

        let blocked_err = atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "collapsed_gallery".to_owned(),
                    edge_id: None,
                },
                &[],
                &[],
            )
            .unwrap_err();
        assert!(matches!(
            blocked_err,
            AtlasError::EdgeBlocked {
                state: EdgeState::Blocked,
                ..
            }
        ));

        let hidden_err = atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "secret_sanctum".to_owned(),
                    edge_id: None,
                },
                &[],
                &[],
            )
            .unwrap_err();
        assert!(matches!(hidden_err, AtlasError::HiddenPlace { .. }));
        assert_eq!(atlas.party_location, "entry_hall");

        let vault_edge_id = atlas
            .active_region()
            .unwrap()
            .edges
            .iter()
            .find(|edge| edge.connects("entry_hall", "iron_vault"))
            .unwrap()
            .id
            .clone();
        let outcome = atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "iron_vault".to_owned(),
                    edge_id: Some(vault_edge_id.clone()),
                },
                &[],
                &[PlaceMutation {
                    place_id: "entry_hall".to_owned(),
                    unlock_edge_id: Some(vault_edge_id),
                    ..PlaceMutation::default()
                }],
            )
            .unwrap();
        assert!(outcome.moved);
        assert_eq!(atlas.party_location, "iron_vault");
    }

    #[test]
    fn player_projection_strips_hidden_nodes_and_edges_and_redacts_unvisited_secrets() {
        let mut atlas = WorldAtlas::seed_from_named_places(
            "harbor_region",
            "Saltwind Harbor",
            "pier_gate",
            "Pier Gate",
            &[
                SeedPlace {
                    id: "pier_gate".to_owned(),
                    name: "Pier Gate".to_owned(),
                    kind: PlaceKind::Landmark,
                    scale: PlaceScale::Site,
                    summary: "Weathered timber pier overlooking the bay.".to_owned(),
                    parent_id: None,
                    visibility: None,
                    links: vec![
                        SeedLink {
                            to: "customs_house".to_owned(),
                            label: "Boardwalk to Customs House".to_owned(),
                            kind: EdgeKind::Street,
                            compass: Some(CompassDir::E),
                            bidirectional: true,
                            state: EdgeState::Open,
                            lock_reason: None,
                            travel_minutes: 2,
                        },
                        SeedLink {
                            to: "smuggler_cove".to_owned(),
                            label: "Hidden sea tunnel".to_owned(),
                            kind: EdgeKind::Secret,
                            compass: Some(CompassDir::S),
                            bidirectional: true,
                            state: EdgeState::Hidden,
                            lock_reason: None,
                            travel_minutes: 5,
                        },
                    ],
                    battle_level: None,
                },
                SeedPlace {
                    id: "customs_house".to_owned(),
                    name: "Customs House".to_owned(),
                    kind: PlaceKind::Landmark,
                    scale: PlaceScale::Site,
                    summary: "Brick harbor office with brass scales.".to_owned(),
                    parent_id: None,
                    visibility: None,
                    links: vec![SeedLink {
                        to: "smuggler_cove".to_owned(),
                        label: "Cellar trapdoor".to_owned(),
                        kind: EdgeKind::Secret,
                        compass: Some(CompassDir::Down),
                        bidirectional: true,
                        state: EdgeState::Open,
                        lock_reason: None,
                        travel_minutes: 3,
                    }],
                    battle_level: None,
                },
                SeedPlace {
                    id: "smuggler_cove".to_owned(),
                    name: "Smuggler's Cove".to_owned(),
                    kind: PlaceKind::Dungeon,
                    scale: PlaceScale::Site,
                    summary: "Secret sea cave hiding contraband crates.".to_owned(),
                    parent_id: None,
                    visibility: None,
                    links: vec![],
                    battle_level: None,
                },
            ],
        )
        .unwrap();

        atlas
            .record_plate("pier_gate", "plate-pier.png", true, 1)
            .unwrap();
        atlas
            .set_place_npcs(
                "pier_gate",
                vec![AtlasNpc {
                    name: "Harbormaster Fenn".to_owned(),
                    look: "Oilskin coat".to_owned(),
                    voice_gender: Some("male".to_owned()),
                    voice_age: None,
                    portrait_media: None,
                    visual_condition: None,
                }],
            )
            .unwrap();

        atlas
            .record_plate("customs_house", "secret-customs-plate.png", true, 2)
            .unwrap();
        atlas
            .set_place_npcs(
                "customs_house",
                vec![AtlasNpc {
                    name: "Hidden Informant".to_owned(),
                    look: "Hooded cloak".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: None,
                    portrait_media: None,
                    visual_condition: None,
                }],
            )
            .unwrap();
        atlas
            .node_mut("customs_house")
            .unwrap()
            .thing_notes
            .insert("ledger".to_owned(), "Lists the smuggler bribes".to_owned());

        atlas
            .apply_spatial_update(
                SpatialUpdate::Stay,
                &[PlaceDiscovery {
                    id: "old_lighthouse".to_owned(),
                    name: "Old Lighthouse".to_owned(),
                    kind: PlaceKind::Landmark,
                    scale: PlaceScale::Site,
                    parent_id: None,
                    from_place_id: "pier_gate".to_owned(),
                    edge_label: "Cliffside trail".to_owned(),
                    edge_kind: EdgeKind::Trail,
                    compass: Some(CompassDir::N),
                    visibility: DiscoveryState::Rumored,
                    rumor_note: Some("Sailors say a green flame burns atop it.".to_owned()),
                }],
                &[],
            )
            .unwrap();
        {
            let lighthouse = atlas.node_mut("old_lighthouse").unwrap();
            lighthouse.summary = "Interior secret summary that must not leak".to_owned();
            lighthouse.cached_plate = Some(CachedPlate {
                media: "secret-lighthouse.png".to_owned(),
                anchor_media: Some("secret-lighthouse.png".to_owned()),
                has_layout: false,
                captured_turn: 3,
                dirty: false,
            });
            lighthouse.npcs.push(AtlasNpc {
                name: "Keeper Vane".to_owned(),
                look: "Salt-crusted coat".to_owned(),
                voice_gender: None,
                voice_age: None,
                portrait_media: None,
                visual_condition: None,
            });
            lighthouse
                .thing_notes
                .insert("lens".to_owned(), "Cracked emerald lens".to_owned());
        }

        let view = atlas.project_for_player();
        let json = serde_json::to_string(&view).unwrap();

        assert!(!json.contains("smuggler_cove"));
        assert!(!json.contains("Smuggler's Cove"));
        assert!(!json.contains("Hidden sea tunnel"));
        assert!(!json.contains("Cellar trapdoor"));
        assert!(!json.contains("secret-customs-plate.png"));
        assert!(!json.contains("Hidden Informant"));
        assert!(!json.contains("smuggler bribes"));
        assert!(!json.contains("secret-lighthouse.png"));
        assert!(!json.contains("Keeper Vane"));
        assert!(!json.contains("Cracked emerald lens"));
        assert!(!json.contains("Interior secret summary"));

        let pier = view.places.iter().find(|p| p.id == "pier_gate").unwrap();
        assert!(pier.here);
        assert_eq!(pier.plate.as_deref(), Some("plate-pier.png"));
        assert_eq!(pier.npcs, vec!["Harbormaster Fenn".to_owned()]);

        let lighthouse = view
            .places
            .iter()
            .find(|p| p.id == "old_lighthouse")
            .unwrap();
        assert_eq!(lighthouse.visibility, DiscoveryState::Rumored);
        assert_eq!(
            lighthouse.rumor_note.as_deref(),
            Some("Sailors say a green flame burns atop it.")
        );
        assert!(lighthouse.plate.is_none());
        assert!(lighthouse.npcs.is_empty());
        assert!(lighthouse.thing_notes.is_empty());
        assert!(lighthouse.summary.is_empty());
    }

    #[test]
    fn cached_plate_lifecycle_records_dirties_and_refreshes_cleanly() {
        let mut atlas = WorldAtlas::seed_free_roam();
        assert!(atlas.current_node().unwrap().cached_plate.is_none());

        atlas
            .record_plate("lantern_crossroads", "scene-turn-1.png", true, 1)
            .unwrap();
        let plate = atlas.current_node().unwrap().cached_plate.as_ref().unwrap();
        assert_eq!(plate.media, "scene-turn-1.png");
        assert_eq!(plate.anchor_media.as_deref(), Some("scene-turn-1.png"));
        assert!(plate.has_layout);
        assert_eq!(plate.captured_turn, 1);
        assert!(!plate.dirty);

        atlas.mark_plate_dirty("lantern_crossroads").unwrap();
        assert!(
            atlas
                .current_node()
                .unwrap()
                .cached_plate
                .as_ref()
                .unwrap()
                .dirty
        );

        atlas
            .record_plate("lantern_crossroads", "scene-turn-5.png", false, 5)
            .unwrap();
        let refreshed = atlas.current_node().unwrap().cached_plate.as_ref().unwrap();
        assert_eq!(refreshed.media, "scene-turn-5.png");
        assert_eq!(
            refreshed.anchor_media.as_deref(),
            Some("scene-turn-1.png"),
            "anchor_media must stay locked to the room's first clean plate across refreshes"
        );
        assert!(!refreshed.has_layout);
        assert_eq!(refreshed.captured_turn, 5);
        assert!(!refreshed.dirty);

        atlas
            .record_plate("lantern_crossroads", "scene-clock-6.png", true, 5)
            .unwrap();
        let after_clock = atlas.current_node().unwrap().cached_plate.as_ref().unwrap();
        assert_eq!(after_clock.media, "scene-clock-6.png");
        assert_eq!(
            after_clock.anchor_media.as_deref(),
            Some("scene-turn-1.png"),
            "clock refreshes must not overwrite the room's clean anchor_media"
        );
    }

    #[test]
    fn world_atlas_round_trips_through_json_without_loss() {
        let mut atlas = WorldAtlas::seed_free_roam();
        atlas
            .record_plate("lantern_crossroads", "crossroads-01.png", true, 4)
            .unwrap();
        atlas
            .set_place_npcs(
                "lantern_crossroads",
                vec![AtlasNpc {
                    name: "Lamplighter Mira".to_owned(),
                    look: "Brass pole and hooded wool cloak".to_owned(),
                    voice_gender: Some("female".to_owned()),
                    voice_age: None,
                    portrait_media: None,
                    visual_condition: None,
                }],
            )
            .unwrap();
        atlas
            .apply_spatial_update(
                SpatialUpdate::DiscoverAndMove {
                    id: "old_foundry".to_owned(),
                    name: "The Old Foundry".to_owned(),
                    kind: PlaceKind::Dungeon,
                    scale: PlaceScale::Site,
                    parent_id: None,
                    edge_label: "Sooty brick alley".to_owned(),
                    edge_kind: EdgeKind::Alley,
                    compass: Some(CompassDir::Se),
                    summary: "Silent brick furnace hall smelling of cold ash.".to_owned(),
                },
                &[],
                &[PlaceMutation {
                    place_id: "old_foundry".to_owned(),
                    mark_cleared: true,
                    plate_dirty: false,
                    add_hook: Some("Inspect the cracked bellows".to_owned()),
                    remove_hook: None,
                    unlock_edge_id: None,
                    lock_edge_id: None,
                    lock_reason: None,
                }],
            )
            .unwrap();

        let encoded = serde_json::to_string_pretty(&atlas).unwrap();
        let decoded: WorldAtlas = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, atlas);

        let context = decoded.render_storyteller_context();
        assert!(context.contains("The Old Foundry"));
        assert!(context.contains("id=old_foundry"));
        assert!(context.contains("Inspect the cracked bellows"));
        assert!(context.contains("lantern_crossroads"));
    }

    #[test]
    fn discovery_rejects_visited_or_hidden_visibility_without_mutating_atlas() {
        let mut atlas = WorldAtlas::seed_free_roam();
        let before = atlas.clone();

        let err = atlas
            .apply_spatial_update(
                SpatialUpdate::Stay,
                &[PlaceDiscovery {
                    id: "south_gate".to_owned(),
                    name: "South Gate".to_owned(),
                    kind: PlaceKind::Landmark,
                    scale: PlaceScale::Site,
                    parent_id: None,
                    from_place_id: "lantern_crossroads".to_owned(),
                    edge_label: "South road".to_owned(),
                    edge_kind: EdgeKind::Road,
                    compass: Some(CompassDir::S),
                    visibility: DiscoveryState::Visited,
                    rumor_note: None,
                }],
                &[],
            )
            .unwrap_err();
        assert!(matches!(
            err,
            AtlasError::InvalidDiscoveryVisibility {
                visibility: DiscoveryState::Visited,
                ..
            }
        ));
        assert_eq!(atlas, before);
    }

    #[test]
    fn travel_blocked_and_multi_hop_backtracking_and_mutations_work_as_contracted() {
        let mut atlas = WorldAtlas::seed_free_roam();
        atlas
            .record_plate("lantern_crossroads", "plate-start.png", true, 1)
            .unwrap();

        atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "market_lane".to_owned(),
                    edge_id: None,
                },
                &[],
                &[],
            )
            .unwrap();
        atlas
            .apply_spatial_update(
                SpatialUpdate::DiscoverAndMove {
                    id: "brass_apothecary".to_owned(),
                    name: "Brass Apothecary".to_owned(),
                    kind: PlaceKind::Room,
                    scale: PlaceScale::Room,
                    parent_id: Some("market_lane".to_owned()),
                    edge_label: "Green glass shop door".to_owned(),
                    edge_kind: EdgeKind::Door,
                    compass: Some(CompassDir::Inside),
                    summary: "Shelves of labelled tinctures and dried herbs.".to_owned(),
                },
                &[],
                &[PlaceMutation {
                    place_id: "lantern_crossroads".to_owned(),
                    plate_dirty: true,
                    add_hook: Some("Ask about the missing courier".to_owned()),
                    ..PlaceMutation::default()
                }],
            )
            .unwrap();
        assert_eq!(atlas.party_location, "brass_apothecary");
        assert!(
            atlas
                .node("lantern_crossroads")
                .unwrap()
                .cached_plate
                .as_ref()
                .unwrap()
                .dirty
        );

        let outcome = atlas
            .apply_spatial_update(
                SpatialUpdate::MoveToKnown {
                    place_id: "wayfarers_rest".to_owned(),
                    edge_id: None,
                },
                &[],
                &[PlaceMutation {
                    place_id: "lantern_crossroads".to_owned(),
                    remove_hook: Some("Ask about the missing courier".to_owned()),
                    ..PlaceMutation::default()
                }],
            )
            .unwrap();
        assert!(outcome.moved);
        assert_eq!(outcome.from_place_id, "brass_apothecary");
        assert_eq!(outcome.to_place_id, "wayfarers_rest");
        assert!(
            atlas
                .node("lantern_crossroads")
                .unwrap()
                .open_hooks
                .is_empty()
        );

        let blocked = atlas
            .apply_spatial_update(
                SpatialUpdate::TravelBlocked {
                    target_place_id: "market_lane".to_owned(),
                    edge_id: None,
                    reason: "A festival wagon blocks the archway".to_owned(),
                },
                &[],
                &[],
            )
            .unwrap();
        assert!(!blocked.moved);
        assert_eq!(blocked.from_place_id, "wayfarers_rest");
        assert_eq!(blocked.to_place_id, "wayfarers_rest");
        assert_eq!(
            blocked.blocked_reason.as_deref(),
            Some("A festival wagon blocks the archway")
        );
    }

    #[test]
    fn spatial_update_variants_round_trip_with_action_tag_and_reject_unknown_fields() {
        let updates = [
            SpatialUpdate::Stay,
            SpatialUpdate::MoveToKnown {
                place_id: "market_lane".to_owned(),
                edge_id: Some("edge_lantern_crossroads_market_lane".to_owned()),
            },
            SpatialUpdate::DiscoverAndMove {
                id: "tea_house".to_owned(),
                name: "Lantern Tea House".to_owned(),
                kind: PlaceKind::Tavern,
                scale: PlaceScale::Site,
                parent_id: None,
                edge_label: "Painted wooden door".to_owned(),
                edge_kind: EdgeKind::Door,
                compass: Some(CompassDir::E),
                summary: "Steaming copper kettles along a quiet counter.".to_owned(),
            },
            SpatialUpdate::TravelBlocked {
                target_place_id: "iron_vault".to_owned(),
                edge_id: None,
                reason: "Heavy iron bars seal the entrance".to_owned(),
            },
        ];

        for update in updates {
            let encoded = serde_json::to_string(&update).unwrap();
            let decoded: SpatialUpdate = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, update);
        }

        let unknown = r#"{"action":"move_to_known","place_id":"market_lane","bogus":true}"#;
        assert!(serde_json::from_str::<SpatialUpdate>(unknown).is_err());
    }

    fn sample_tavern_blueprint() -> RoomBlueprint {
        RoomBlueprint {
            architecture: "Low timber ceiling with stone hearth on the left and oak bar ahead."
                .to_owned(),
            lighting: "Warm hearth embers and tallow candles in iron sconces.".to_owned(),
            palette: "Smoked oak, brick red, brass, and amber firelight.".to_owned(),
            entry_threshold: "Heavy plank front door opening off Lantern Crossroads.".to_owned(),
            zones: vec![
                RoomZone {
                    id: "oak_bar".to_owned(),
                    name: "Oak Counter".to_owned(),
                    screen_position: ScreenPosition::Right,
                    description: "Polished oak bar stocked with pewter tankards and casks."
                        .to_owned(),
                },
                RoomZone {
                    id: "stone_hearth".to_owned(),
                    name: "Stone Hearth".to_owned(),
                    screen_position: ScreenPosition::Left,
                    description: "Crackling stone fireplace flanked by wooden benches.".to_owned(),
                },
            ],
            discovered_features: Vec::new(),
        }
    }

    #[test]
    fn screen_position_keys_and_seeded_lantern_crossroads_blueprint_work() {
        assert_enum_keys_match_serde(&ScreenPosition::ALL, ScreenPosition::key);

        let atlas = WorldAtlas::seed_free_roam();
        assert!(!atlas.needs_room_blueprint(FREE_ROAM_START_ID));
        assert!(atlas.needs_room_blueprint("wayfarers_rest"));

        let start = atlas.current_node().unwrap();
        let bp = start.room_blueprint.as_ref().expect("seeded blueprint");
        assert_eq!(bp.zones.len(), 4);
        let state = start.room_state.as_ref().expect("seeded room state");
        assert!(matches!(
            state.party_staging,
            PartyStaging::Threshold { .. }
        ));

        let room_ctx = atlas.render_room_context_json();
        assert_eq!(room_ctx["place_id"], "lantern_crossroads");
        assert_eq!(room_ctx["needs_blueprint"], false);
        assert!(room_ctx["room_blueprint"].is_object());
        assert_eq!(room_ctx["room_state"]["party_staging"]["kind"], "threshold");
    }

    #[test]
    fn room_blueprint_is_write_once_and_mirrors_initial_occupants() {
        let mut atlas = WorldAtlas::seed_free_roam();
        assert!(atlas.needs_room_blueprint("wayfarers_rest"));

        let initial_state = RoomState {
            party_staging: PartyStaging::Threshold {
                entrance: "Heavy plank front door.".to_owned(),
            },
            occupants: vec![RoomOccupant {
                name: "Bram".to_owned(),
                look: "weathered innkeeper in a wool apron".to_owned(),
                voice_gender: Some("male".to_owned()),
                voice_age: None,
                portrait_media: None,
                zone_id: "oak_bar".to_owned(),
                activity: "wiping tankards behind the counter".to_owned(),
            }],
            state_changes: Vec::new(),
        };
        let installed = atlas
            .install_room_blueprint("wayfarers_rest", sample_tavern_blueprint(), initial_state)
            .expect("installs blueprint once");
        assert!(installed);
        assert!(!atlas.needs_room_blueprint("wayfarers_rest"));

        let tavern = atlas.node("wayfarers_rest").unwrap();
        assert_eq!(tavern.npcs.len(), 1);
        assert_eq!(tavern.npcs[0].name, "Bram");

        // Second attempt must return Ok(false) and preserve the original locked blueprint.
        let replacement = RoomBlueprint {
            architecture: "Completely different marble palace.".to_owned(),
            lighting: "Bright noon sun.".to_owned(),
            palette: "White marble.".to_owned(),
            entry_threshold: "Golden gates.".to_owned(),
            zones: vec![RoomZone {
                id: "throne".to_owned(),
                name: "Throne".to_owned(),
                screen_position: ScreenPosition::Center,
                description: "A golden throne.".to_owned(),
            }],
            discovered_features: Vec::new(),
        };
        let second = atlas
            .install_room_blueprint(
                "wayfarers_rest",
                replacement,
                RoomState {
                    party_staging: PartyStaging::Threshold {
                        entrance: "Golden gates.".to_owned(),
                    },
                    occupants: Vec::new(),
                    state_changes: Vec::new(),
                },
            )
            .expect("write-once lock returns Ok(false)");
        assert!(!second);
        assert!(
            atlas
                .node("wayfarers_rest")
                .unwrap()
                .room_blueprint
                .as_ref()
                .unwrap()
                .architecture
                .contains("Low timber ceiling")
        );
    }

    #[test]
    fn room_state_delta_validates_zones_updates_occupants_and_marks_plate_dirty() {
        let mut atlas = WorldAtlas::seed_free_roam();
        atlas
            .install_room_blueprint(
                "wayfarers_rest",
                sample_tavern_blueprint(),
                RoomState {
                    party_staging: PartyStaging::Threshold {
                        entrance: "Front door.".to_owned(),
                    },
                    occupants: Vec::new(),
                    state_changes: Vec::new(),
                },
            )
            .unwrap();
        atlas
            .record_plate("wayfarers_rest", "plate-tavern-1.png", false, 2)
            .unwrap();
        atlas.set_plate_has_layout("wayfarers_rest", true).unwrap();
        assert!(
            atlas
                .node("wayfarers_rest")
                .unwrap()
                .cached_plate
                .as_ref()
                .unwrap()
                .has_layout
        );

        // Invalid zone_id must be refused without mutating room state or plate dirty flag.
        let bad = atlas
            .apply_room_state_delta(
                "wayfarers_rest",
                &RoomStateDelta {
                    party_staging: Some(PartyStaging::InZone {
                        zone_id: "nonexistent_balcony".to_owned(),
                        posture: "leaning over railing".to_owned(),
                    }),
                    occupant_updates: Vec::new(),
                    state_changes_added: vec!["Chandelier shattered".to_owned()],
                    plate_dirty: true,
                },
            )
            .unwrap_err();
        assert!(matches!(bad, AtlasError::UnknownZone { .. }));
        assert!(
            !atlas
                .node("wayfarers_rest")
                .unwrap()
                .cached_plate
                .as_ref()
                .unwrap()
                .dirty
        );

        // Valid delta updates staging, upserts occupant (mirroring into node.npcs), adds state
        // change, and marks cached_plate.dirty = true.
        atlas
            .apply_room_state_delta(
                "wayfarers_rest",
                &RoomStateDelta {
                    party_staging: Some(PartyStaging::InZone {
                        zone_id: "oak_bar".to_owned(),
                        posture: "standing beside the counter".to_owned(),
                    }),
                    occupant_updates: vec![OccupantDelta::Upsert {
                        name: "Nella".to_owned(),
                        look: "warm tavern keeper in a linen apron".to_owned(),
                        voice_gender: Some("female".to_owned()),
                        voice_age: Some("adult".to_owned()),
                        zone_id: "oak_bar".to_owned(),
                        activity: "pouring spiced cider".to_owned(),
                    }],
                    state_changes_added: vec!["Lantern hung above the oak bar".to_owned()],
                    plate_dirty: false,
                },
            )
            .unwrap();

        let tavern = atlas.node("wayfarers_rest").unwrap();
        assert!(tavern.cached_plate.as_ref().unwrap().dirty);
        assert_eq!(tavern.npcs.len(), 1);
        assert_eq!(tavern.npcs[0].name, "Nella");
        let room_state = tavern.room_state.as_ref().unwrap();
        assert_eq!(room_state.occupants.len(), 1);
        assert_eq!(room_state.state_changes.len(), 1);

        // Removing the occupant clears both room_state.occupants and node.npcs.
        atlas
            .apply_room_state_delta(
                "wayfarers_rest",
                &RoomStateDelta {
                    party_staging: None,
                    occupant_updates: vec![OccupantDelta::Remove {
                        name: "nella".to_owned(),
                    }],
                    state_changes_added: Vec::new(),
                    plate_dirty: false,
                },
            )
            .unwrap();
        let tavern = atlas.node("wayfarers_rest").unwrap();
        assert!(tavern.room_state.as_ref().unwrap().occupants.is_empty());
        assert!(tavern.npcs.is_empty());
    }

    #[test]
    fn region_id_passed_as_parent_id_normalizes_to_none_on_move_and_discovery() {
        let mut atlas = WorldAtlas::seed_free_roam();
        let region_id = atlas.active_region_id.clone();

        // LLM mistakenly passing `region_id` as `parent_id` on DiscoverAndMove must NOT refuse
        // the location move (`ALPHA-107`).
        let outcome = atlas
            .apply_spatial_update(
                SpatialUpdate::DiscoverAndMove {
                    id: "old_tollhouse".to_owned(),
                    name: "The Old Tollhouse".to_owned(),
                    kind: PlaceKind::Landmark,
                    scale: PlaceScale::Site,
                    parent_id: Some(region_id.clone()),
                    edge_label: "Northwest Road".to_owned(),
                    edge_kind: EdgeKind::Road,
                    compass: Some(CompassDir::Nw),
                    summary: "A leaning stone tollhouse beyond a mossy bridge.".to_owned(),
                },
                &[PlaceDiscovery {
                    id: "stone_bridge".to_owned(),
                    name: "Mossy Stone Bridge".to_owned(),
                    kind: PlaceKind::Landmark,
                    scale: PlaceScale::Site,
                    parent_id: Some(region_id.clone()),
                    from_place_id: region_id,
                    edge_label: "River Crossing".to_owned(),
                    edge_kind: EdgeKind::Road,
                    compass: Some(CompassDir::W),
                    visibility: DiscoveryState::Rumored,
                    rumor_note: Some("Crosses the stream toward the tollhouse.".to_owned()),
                }],
                &[],
            )
            .expect("region_id as parent_id/from_place_id must normalize cleanly");

        assert!(outcome.moved);
        assert_eq!(atlas.party_location, "old_tollhouse");
        let tollhouse = atlas.node("old_tollhouse").expect("tollhouse created");
        assert_eq!(tollhouse.parent_id, None);
        let bridge = atlas.node("stone_bridge").expect("bridge discovered");
        assert_eq!(bridge.parent_id, None);
        assert_eq!(bridge.visibility, DiscoveryState::Rumored);
    }

    #[test]
    fn atlas_caches_npc_portraits_and_deserializes_legacy_occupants() {
        let mut atlas = WorldAtlas::seed_free_roam();
        atlas
            .install_room_blueprint(
                "wayfarers_rest",
                sample_tavern_blueprint(),
                RoomState {
                    party_staging: PartyStaging::Threshold {
                        entrance: "Oak door.".to_owned(),
                    },
                    occupants: vec![RoomOccupant {
                        name: "Pip Tanner".to_owned(),
                        look: "freckled errand boy in a wool cap".to_owned(),
                        voice_gender: Some("male".to_owned()),
                        voice_age: Some("child".to_owned()),
                        portrait_media: None,
                        zone_id: "oak_bar".to_owned(),
                        activity: "carrying brass lanterns".to_owned(),
                    }],
                    state_changes: Vec::new(),
                },
            )
            .expect("install blueprint");

        assert_eq!(atlas.npc_portrait("Pip Tanner"), None);
        assert!(
            atlas.set_npc_portrait("Pip Tanner", "npc-portrait-demo-pip-tanner.png".to_owned(),)
        );
        assert_eq!(
            atlas.npc_portrait("Pip Tanner"),
            Some("npc-portrait-demo-pip-tanner.png")
        );
        assert_eq!(
            atlas.npc_portrait("pip_tanner"),
            Some("npc-portrait-demo-pip-tanner.png")
        );
        let occ = &atlas
            .node("wayfarers_rest")
            .unwrap()
            .room_state
            .as_ref()
            .unwrap()
            .occupants[0];
        assert_eq!(
            occ.portrait_media.as_deref(),
            Some("npc-portrait-demo-pip-tanner.png")
        );
        assert_eq!(occ.voice_age.as_deref(), Some("child"));

        // Legacy RoomOccupant JSON lacking `voice_age` and `portrait_media` must deserialize.
        let legacy: RoomOccupant = serde_json::from_str(
            r#"{
                "name": "Bram",
                "look": "innkeeper",
                "voice_gender": "male",
                "zone_id": "oak_bar",
                "activity": "wiping mugs"
            }"#,
        )
        .expect("legacy RoomOccupant deserializes");
        assert_eq!(legacy.voice_age, None);
        assert_eq!(legacy.portrait_media, None);
    }

    #[test]
    fn alpha_144_and_141_atlas_rename_npc_migrates_portrait_condition_and_deduplicates() {
        let mut atlas = WorldAtlas::seed_free_roam();
        atlas
            .install_room_blueprint(
                "wayfarers_rest",
                sample_tavern_blueprint(),
                RoomState {
                    party_staging: PartyStaging::Threshold {
                        entrance: "Oak door.".to_owned(),
                    },
                    occupants: vec![RoomOccupant {
                        name: "Woman Beneath the Stall".to_owned(),
                        look: "shaking woman in a torn wool shawl".to_owned(),
                        voice_gender: Some("female".to_owned()),
                        voice_age: Some("adult".to_owned()),
                        portrait_media: None,
                        zone_id: "oak_bar".to_owned(),
                        activity: "huddling behind crates".to_owned(),
                    }],
                    state_changes: Vec::new(),
                },
            )
            .expect("install blueprint");
        atlas.set_npc_portrait(
            "Woman Beneath the Stall",
            "npc-portrait-demo-woman-beneath-the-stall.png".to_owned(),
        );
        assert!(atlas.set_npc_visual_condition(
            "Woman Beneath the Stall",
            Some("drenched in sewer muck and grime")
        ));
        assert_eq!(
            atlas.npc_visual_condition("Woman Beneath the Stall"),
            Some("drenched in sewer muck and grime")
        );

        assert!(atlas.rename_npc(
            "Woman Beneath the Stall",
            "Nell Bracken",
            Some("wiry courier in a torn wool shawl")
        ));
        assert_eq!(
            atlas.npc_portrait("Nell Bracken"),
            Some("npc-portrait-demo-woman-beneath-the-stall.png")
        );
        assert_eq!(atlas.npc_portrait("Woman Beneath the Stall"), None);
        assert_eq!(
            atlas.npc_visual_condition("Nell Bracken"),
            Some("drenched in sewer muck and grime")
        );
        assert_eq!(atlas.npc_visual_condition("Woman Beneath the Stall"), None);

        let room = atlas
            .node("wayfarers_rest")
            .unwrap()
            .room_state
            .as_ref()
            .unwrap();
        assert_eq!(room.occupants.len(), 1);
        assert_eq!(room.occupants[0].name, "Nell Bracken");
        assert_eq!(
            room.occupants[0].portrait_media.as_deref(),
            Some("npc-portrait-demo-woman-beneath-the-stall.png")
        );
        let mirrored = &atlas.node("wayfarers_rest").unwrap().npcs;
        assert_eq!(mirrored.len(), 1);
        assert_eq!(mirrored[0].name, "Nell Bracken");
        assert_eq!(
            mirrored[0].visual_condition.as_deref(),
            Some("drenched in sewer muck and grime")
        );

        // Clearing condition removes it cleanly.
        assert!(atlas.set_npc_visual_condition("Nell Bracken", None));
        assert_eq!(atlas.npc_visual_condition("Nell Bracken"), None);
    }

    #[test]
    fn room_blueprint_append_feature_and_append_zone_enforce_dedup_and_caps() {
        let mut blueprint = sample_tavern_blueprint();
        let locked_arch = blueprint.architecture.clone();
        let locked_lighting = blueprint.lighting.clone();
        let locked_palette = blueprint.palette.clone();

        assert!(blueprint.append_feature("  Secret brass trapdoor behind the hearth  ".to_owned()));
        assert!(!blueprint.append_feature("secret brass trapdoor behind the hearth".to_owned()));
        assert!(!blueprint.append_feature("   ".to_owned()));
        assert_eq!(
            blueprint.discovered_features,
            vec!["Secret brass trapdoor behind the hearth".to_owned()]
        );

        for i in 1..MAXIMUM_BLUEPRINT_FEATURES {
            assert!(blueprint.append_feature(format!("Carved rune niche {i}")));
        }
        assert_eq!(
            blueprint.discovered_features.len(),
            MAXIMUM_BLUEPRINT_FEATURES
        );
        assert!(
            !blueprint.append_feature("Overflow feature past cap".to_owned()),
            "append_feature must enforce MAXIMUM_BLUEPRINT_FEATURES"
        );

        // Locked base architecture, lighting, and palette stay immutable.
        assert_eq!(blueprint.architecture, locked_arch);
        assert_eq!(blueprint.lighting, locked_lighting);
        assert_eq!(blueprint.palette, locked_palette);

        // append_zone validates id/name, deduplicates by id and case-insensitive name, and caps.
        assert!(blueprint.append_zone(RoomZone {
            id: "cellar_hatch".to_owned(),
            name: "Cellar Hatch".to_owned(),
            screen_position: ScreenPosition::Background,
            description: "Iron-ringed trapdoor set flush in the flagstones.".to_owned(),
        }));
        assert!(!blueprint.append_zone(RoomZone {
            id: "cellar_hatch".to_owned(),
            name: "Duplicate Id".to_owned(),
            screen_position: ScreenPosition::Left,
            description: "Rejected.".to_owned(),
        }));
        assert!(!blueprint.append_zone(RoomZone {
            id: "cellar_hatch_two".to_owned(),
            name: "cellar hatch".to_owned(),
            screen_position: ScreenPosition::Left,
            description: "Rejected case-insensitive name duplicate.".to_owned(),
        }));
        assert!(!blueprint.append_zone(RoomZone {
            id: "Invalid Zone!".to_owned(),
            name: "Bad Id".to_owned(),
            screen_position: ScreenPosition::Left,
            description: "Rejected invalid atlas id.".to_owned(),
        }));
        for idx in blueprint.zones.len()..MAXIMUM_ZONES_PER_ROOM {
            assert!(blueprint.append_zone(RoomZone {
                id: format!("zone_extra_{idx}"),
                name: format!("Extra Zone {idx}"),
                screen_position: ScreenPosition::Midground,
                description: "Extra zone.".to_owned(),
            }));
        }
        assert_eq!(blueprint.zones.len(), MAXIMUM_ZONES_PER_ROOM);
        assert!(!blueprint.append_zone(RoomZone {
            id: "zone_overflow".to_owned(),
            name: "Overflow Zone".to_owned(),
            screen_position: ScreenPosition::Foreground,
            description: "Rejected over cap.".to_owned(),
        }));

        // WorldAtlas::append_room_feature persists feature and dirties cached plate.
        let mut atlas = WorldAtlas::seed_free_roam();
        atlas
            .record_plate(FREE_ROAM_START_ID, "plate-crossroads-01.png", false, 1)
            .unwrap();
        assert!(
            !atlas
                .current_node()
                .unwrap()
                .cached_plate
                .as_ref()
                .unwrap()
                .dirty
        );
        assert!(atlas.append_room_feature(
            FREE_ROAM_START_ID,
            "Cracked sewer grate beneath the central lantern post".to_owned()
        ));
        assert!(!atlas.append_room_feature(
            FREE_ROAM_START_ID,
            "CRACKED SEWER GRATE BENEATH THE CENTRAL LANTERN POST".to_owned()
        ));
        assert!(!atlas.append_room_feature("unknown_place", "Feature".to_owned()));
        let current = atlas.current_node().unwrap();
        assert_eq!(
            current.room_blueprint.as_ref().unwrap().discovered_features,
            vec!["Cracked sewer grate beneath the central lantern post".to_owned()]
        );
        assert!(current.cached_plate.as_ref().unwrap().dirty);
    }

    #[test]
    fn render_storyteller_context_includes_region_look_travel_minutes_and_nearby_details() {
        let mut atlas = WorldAtlas::seed_free_roam();
        atlas.active_region_mut().unwrap().look =
            "Misty river-valley trading crossroads beneath slate roofs.".to_owned();
        atlas
            .apply_spatial_update(
                SpatialUpdate::Stay,
                &[],
                &[
                    PlaceMutation {
                        place_id: "wayfarers_rest".to_owned(),
                        add_hook: Some("Ask the innkeeper about the missing courier".to_owned()),
                        ..Default::default()
                    },
                    PlaceMutation {
                        place_id: "wayfarers_rest".to_owned(),
                        add_hook: Some("Inspect the scorched cellar stairs".to_owned()),
                        ..Default::default()
                    },
                    PlaceMutation {
                        place_id: "wayfarers_rest".to_owned(),
                        add_hook: Some("Third hook bounded out for token efficiency".to_owned()),
                        ..Default::default()
                    },
                ],
            )
            .unwrap();

        let context = atlas.render_storyteller_context();
        assert!(
            context.contains(
                "Region look: Misty river-valley trading crossroads beneath slate roofs."
            ),
            "expected region look in context:\n{context}"
        );
        assert!(
            context.contains("travel=1m") || context.contains("travel=2m"),
            "expected exit travel_minutes in context:\n{context}"
        );
        assert!(
            context.contains("A warm timber-and-stone tavern with glowing leaded windows"),
            "expected nearby place summary in context:\n{context}"
        );
        assert!(
            context.contains("Ask the innkeeper about the missing courier")
                && context.contains("Inspect the scorched cellar stairs"),
            "expected nearby open hooks in context:\n{context}"
        );
        assert!(
            !context.contains("Third hook bounded out for token efficiency"),
            "nearby open hooks must remain bounded for token cost:\n{context}"
        );
    }
}
