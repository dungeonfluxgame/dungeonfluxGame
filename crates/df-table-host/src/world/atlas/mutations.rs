//! Atomic spatial transitions, place discovery, and graph mutations on [`super::WorldAtlas`].

use super::error::AtlasError;
use super::layout::{make_unique_edge_id, solve_position_from};
use super::queries::reachable_in_region;
use super::types::{
    CompassDir, DiscoveryState, EdgeKind, EdgeState, MAXIMUM_EDGES_PER_REGION,
    MAXIMUM_HOOKS_PER_PLACE, MAXIMUM_PLACES_PER_REGION, PlaceDiscovery, PlaceEdge, PlaceKind,
    PlaceMutation, PlaceNode, PlaceScale, RegionAtlas, SpatialApplyOutcome, SpatialUpdate,
    WorldAtlas, normalize_optional_text, validate_id,
};

impl WorldAtlas {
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
}

fn require_edge<'a>(region: &'a RegionAtlas, edge_id: &str) -> Result<&'a PlaceEdge, AtlasError> {
    region
        .edges
        .iter()
        .find(|edge| edge.id == edge_id)
        .ok_or_else(|| AtlasError::UnknownEdge {
            edge_id: edge_id.to_owned(),
        })
}

fn require_edge_mut<'a>(
    region: &'a mut RegionAtlas,
    edge_id: &str,
) -> Result<&'a mut PlaceEdge, AtlasError> {
    region
        .edges
        .iter_mut()
        .find(|edge| edge.id == edge_id)
        .ok_or_else(|| AtlasError::UnknownEdge {
            edge_id: edge_id.to_owned(),
        })
}

/// Normalizes a `parent_id` that accidentally names `region.id` to `None`, then validates that
/// any remaining `parent_id` is a valid existing place inside `region`.
fn resolve_parent_id(
    region: &RegionAtlas,
    parent_id: Option<String>,
) -> Result<Option<String>, AtlasError> {
    let parent_id = if parent_id.as_deref() == Some(region.id.as_str()) {
        None
    } else {
        parent_id
    };
    if let Some(pid) = &parent_id {
        validate_id(pid)?;
        if !region.nodes.contains_key(pid) {
            return Err(AtlasError::UnknownPlace {
                place_id: pid.clone(),
            });
        }
    }
    Ok(parent_id)
}

fn push_open_edge(
    region: &mut RegionAtlas,
    from: String,
    to: String,
    label: &str,
    kind: EdgeKind,
    compass: Option<CompassDir>,
) {
    let edge_id = make_unique_edge_id(&region.edges, &from, &to);
    region.edges.push(PlaceEdge::open_bidirectional(
        edge_id,
        from,
        to,
        label.trim().to_owned(),
        kind,
        compass,
        kind.default_travel_minutes(),
    ));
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
            let edge = require_edge_mut(region, unlock_id)?;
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
    request: DiscoverRequest,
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
    let parent_id = resolve_parent_id(region, request.parent_id)?;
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

    let pos = solve_position_from(
        region,
        party_location.as_str(),
        request.compass,
        &request.id,
    );
    let mut node = PlaceNode::empty(
        request.id.clone(),
        request.name.trim().to_owned(),
        request.scale,
        request.kind,
        DiscoveryState::Visited,
        pos,
        request.summary.trim().to_owned(),
    );
    node.parent_id = parent_id;
    region.nodes.insert(request.id.clone(), node);

    push_open_edge(
        region,
        party_location.clone(),
        request.id.clone(),
        &request.edge_label,
        request.edge_kind,
        request.compass,
    );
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
        let edge = require_edge(region, eid)?;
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
    let parent_id = resolve_parent_id(region, discovery.parent_id.clone())?;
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
        let pos = solve_position_from(region, from_place_id, discovery.compass, &discovery.id);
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
        push_open_edge(
            region,
            from_place_id.to_owned(),
            discovery.id.clone(),
            &discovery.edge_label,
            discovery.edge_kind,
            discovery.compass,
        );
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
        let edge = require_edge_mut(region, lock_id)?;
        edge.state = EdgeState::Locked;
        edge.lock_reason = normalize_optional_text(mutation.lock_reason.as_deref());
    }
    Ok(())
}
