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

mod error;
mod layout;
mod mutations;
mod queries;
mod room;
mod seed;
#[cfg(test)]
mod tests;
mod types;

pub use self::error::AtlasError;
pub use self::room::{
    OccupantDelta, PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomStateDelta, RoomZone,
    ScreenPosition,
};
pub(crate) use self::room::{
    is_legacy_colliding_plate_name, plate_media_matches_place, plate_place_slug,
};
pub use self::types::{
    AtlasNpc, AtlasPlayerEdge, AtlasPlayerPlace, AtlasPlayerView, CachedPlate, CompassDir,
    DiscoveryState, EdgeKind, EdgeState, FREE_ROAM_REGION_ID, FREE_ROAM_START_ID,
    MAXIMUM_ATLAS_ID_LEN, MAXIMUM_BLUEPRINT_FEATURES, MAXIMUM_EDGES_PER_REGION,
    MAXIMUM_HOOKS_PER_PLACE, MAXIMUM_MAP_COORD, MAXIMUM_NPCS_PER_PLACE, MAXIMUM_OCCUPANTS_PER_ROOM,
    MAXIMUM_PLACES_PER_REGION, MAXIMUM_ROOM_STATE_CHANGES, MAXIMUM_TRACKED_NPC_CONDITIONS,
    MAXIMUM_ZONES_PER_ROOM, MINIMUM_MAP_COORD, PlaceDiscovery, PlaceEdge, PlaceKind, PlaceMutation,
    PlaceNode, PlaceScale, RegionAtlas, SeedLink, SeedPlace, SpatialApplyOutcome, SpatialUpdate,
    WorldAtlas, is_valid_atlas_id,
};
