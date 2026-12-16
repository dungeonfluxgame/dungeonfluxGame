//! Typed refusal errors returned by [`super::WorldAtlas`] operations.

use std::fmt::{self, Display, Formatter};

use super::types::{DiscoveryState, EdgeState, MAXIMUM_ATLAS_ID_LEN};

/// Typed refusal returned by [`super::WorldAtlas`] operations.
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
    /// Region reached [`super::MAXIMUM_PLACES_PER_REGION`].
    RegionFull { maximum_places: usize },
    /// Region reached [`super::MAXIMUM_EDGES_PER_REGION`].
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
