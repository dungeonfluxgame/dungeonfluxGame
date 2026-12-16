//! Combat stance and per-frame active/stowed weapon slot placement solver.

use df_rig::{WeaponClass, WeaponSocket};

use crate::models::{AnimProfile, AnimState, AnimStyle};
use crate::wire::{CueKind, CueView, WeaponLoadout};

use super::catalog::{canonical_weapon_id, srd_weapon_spec};

/// Active combat weapon posture driving which loadout slots are drawn vs. stowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadoutStance {
    Melee,
    Ranged,
    Caster,
}

impl LoadoutStance {
    /// Initial stance at frame 0 derived from a combatant's closed [`AnimProfile`] and loadout.
    #[must_use]
    pub fn initial_for(profile: &AnimProfile, loadout: &WeaponLoadout) -> Self {
        let style = profile.anim_style.as_deref().and_then(AnimStyle::from_key);
        match style {
            Some(AnimStyle::Archer) if loadout.ranged.is_some() => Self::Ranged,
            Some(AnimStyle::ArcaneCaster | AnimStyle::DivineCaster) if loadout.focus.is_some() => {
                Self::Caster
            }
            _ if loadout.main_hand.is_some() || loadout.off_hand.is_some() => Self::Melee,
            _ if loadout.ranged.is_some() => Self::Ranged,
            _ if loadout.focus.is_some() => Self::Caster,
            _ => Self::Melee,
        }
    }

    /// Updates stance from a structured [`CueView`] (zero keyword matching).
    #[must_use]
    pub fn from_cue(cue: &CueView, current: Self) -> Self {
        if cue.spell.is_some()
            || matches!(
                cue.kind,
                CueKind::Caster | CueKind::Area | CueKind::Target | CueKind::Zone
            )
        {
            return Self::Caster;
        }
        match cue.kind {
            CueKind::Ranged => Self::Ranged,
            CueKind::Melee => Self::Melee,
            CueKind::Condition | CueKind::Teleport | CueKind::Summon => current,
            CueKind::Area | CueKind::Target | CueKind::Caster | CueKind::Zone => Self::Caster,
        }
    }
}

/// Which slot of [`WeaponLoadout`] produced a placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WeaponSlotKind {
    /// An extra attack prop not represented by any of the four inventory slots.
    Action,
    MainHand,
    OffHand,
    Ranged,
    Focus,
}

/// How an attached weapon is coupled to its parent socket this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponUseMode {
    OneHanded,
    TwoHanded,
    Bow,
    Shield,
    Stowed,
    /// Second stowed item on `BackDiagonal`: leaned the other way ([`super::back_stow_frame`]) and
    /// [`super::CROSSED_STOW_CLEARANCE_M`] further out so weapons cross in an X and never Z-fight.
    StowedCrossedBack,
}

/// One weapon instance to draw on a combatant this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeaponPlacement {
    pub slot: WeaponSlotKind,
    pub weapon_id: String,
    pub socket: WeaponSocket,
    pub mode: WeaponUseMode,
    pub is_primary_active: bool,
}

/// Per-frame state needed to resolve active and stowed sockets for a combatant's [`WeaponLoadout`].
#[derive(Debug, Clone, Copy)]
pub struct LoadoutContext<'a> {
    pub stance: LoadoutStance,
    pub anim_state: AnimState,
    pub active_attack_id: Option<&'a str>,
    /// True once a `Thrown` clip has passed `release_s`, hiding the thrown weapon from `RightHand`.
    pub thrown_released: bool,
    pub profile: &'a AnimProfile,
}

fn weapon_class_of(weapon_id: &str) -> WeaponClass {
    srd_weapon_spec(weapon_id).map_or(WeaponClass::OneHandedBlade, |spec| spec.class)
}

fn is_two_handed_weapon(weapon_id: &str, versatile_two_handed: bool) -> bool {
    if let Some(spec) = srd_weapon_spec(weapon_id) {
        return spec.is_two_handed || (spec.is_versatile && versatile_two_handed);
    }
    matches!(
        weapon_class_of(weapon_id),
        WeaponClass::TwoHandedBlade | WeaponClass::TwoHandedHafted | WeaponClass::Polearm
    )
}

/// Whether `weapon_id` is a long haft held in both hands whenever the off hand is free: a staff
/// or polearm is never carried one-handed at the hip.
fn is_long_haft(weapon_id: &str) -> bool {
    matches!(
        weapon_class_of(weapon_id),
        WeaponClass::Staff | WeaponClass::Polearm
    )
}

fn stow_socket_for(weapon_id: &str, is_off_hand_slot: bool) -> WeaponSocket {
    let class = weapon_class_of(weapon_id);
    // Long thrown props share the polearm sling. The generic hip
    // socket would run the lower half across the hem of a cloak.
    if class == WeaponClass::Thrown
        && srd_weapon_spec(weapon_id).is_some_and(|spec| spec.length_m >= 0.90)
    {
        return WeaponSocket::BackDiagonal;
    }
    if is_off_hand_slot && class != WeaponClass::Shield {
        return WeaponSocket::RightHip;
    }
    class.default_stow_socket()
}

/// Resolves every visible active and stowed [`WeaponPlacement`] for `loadout` under `context`
/// (`planning/battle-weapon-rigging-architecture.md`, Section 5.3).
#[must_use]
pub fn resolve_loadout_placements(
    loadout: &WeaponLoadout,
    context: &LoadoutContext<'_>,
) -> Vec<WeaponPlacement> {
    let effective_stance = match context.anim_state {
        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical => LoadoutStance::Melee,
        AnimState::Ranged | AnimState::Thrown => LoadoutStance::Ranged,
        AnimState::Cast => LoadoutStance::Caster,
        _ => context.stance,
    };

    let mut placements = Vec::with_capacity(4);
    let unarmed = context.active_attack_id.is_some_and(|id| {
        ["unarmed", "unarmed_strike", "unarmed strike"]
            .iter()
            .any(|key| id.eq_ignore_ascii_case(key))
    }) && matches!(effective_stance, LoadoutStance::Melee);
    let active_attack = context.active_attack_id.and_then(canonical_weapon_id);
    let main_id = loadout.main_hand.as_deref().and_then(canonical_weapon_id);
    let off_id = loadout.off_hand.as_deref().and_then(canonical_weapon_id);
    let ranged_id = loadout.ranged.as_deref().and_then(canonical_weapon_id);
    let focus_id = loadout.focus.as_deref().and_then(canonical_weapon_id);
    let duplicate_ranged = ranged_id.is_some() && ranged_id == main_id;

    // The inventory may list the active melee prop in its ranged slot (e.g. a
    // javelin beside a greatsword). Follow the attack cue for both rendering and
    // animation. Only a true throw loses the prop at the release frame.
    let backup = active_attack
        .and_then(srd_weapon_spec)
        .is_some_and(|spec| spec.is_thrown)
        && match effective_stance {
            LoadoutStance::Melee => active_attack != main_id,
            LoadoutStance::Ranged => active_attack != ranged_id,
            LoadoutStance::Caster => false,
        };
    let requested_bow = active_attack.filter(|id| {
        srd_weapon_spec(id)
            .is_some_and(|spec| matches!(spec.class, WeaponClass::Bow | WeaponClass::Crossbow))
    });
    match (context.anim_state, effective_stance) {
        (state, _) if state == AnimState::Thrown || backup => {
            let thrown_id = active_attack.or(ranged_id).or(main_id);
            if let Some(id) = thrown_id
                && (state != AnimState::Thrown || !context.thrown_released)
            {
                // A fighter can carry a sword and bow and still attack with a
                // third prop. Drawn instances are keyed by slot, so a stowed
                // sword must never overwrite that prop's mesh and transform.
                let slot = if Some(id) == ranged_id {
                    WeaponSlotKind::Ranged
                } else if Some(id) == main_id {
                    WeaponSlotKind::MainHand
                } else {
                    WeaponSlotKind::Action
                };
                placements.push(WeaponPlacement {
                    slot,
                    weapon_id: id.to_owned(),
                    socket: WeaponSocket::RightHand,
                    mode: WeaponUseMode::OneHanded,
                    is_primary_active: true,
                });
            }
            if let Some(id) = main_id
                && Some(id) != thrown_id
            {
                placements.push(stowed(WeaponSlotKind::MainHand, id, false));
            }
            if let Some(id) = off_id
                && Some(id) != thrown_id
            {
                placements.push(stowed(WeaponSlotKind::OffHand, id, true));
            }
            if let Some(id) = ranged_id
                && !duplicate_ranged
                && Some(id) != thrown_id
            {
                placements.push(stowed(WeaponSlotKind::Ranged, id, false));
            }
            if let Some(id) = focus_id {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            }
        }
        (_, LoadoutStance::Ranged) if requested_bow.or(ranged_id).is_some() => {
            if let Some(id) = requested_bow.or(ranged_id) {
                let class = weapon_class_of(id);
                let (socket, mode) = match class {
                    WeaponClass::Bow => (WeaponSocket::LeftHand, WeaponUseMode::Bow),
                    WeaponClass::Crossbow if is_two_handed_weapon(id, false) => {
                        (WeaponSocket::RightHand, WeaponUseMode::TwoHanded)
                    }
                    _ => (WeaponSocket::RightHand, WeaponUseMode::OneHanded),
                };
                placements.push(WeaponPlacement {
                    slot: WeaponSlotKind::Ranged,
                    weapon_id: id.to_owned(),
                    socket,
                    mode,
                    is_primary_active: true,
                });
            }
            if let Some(id) = main_id
                && !duplicate_ranged
            {
                placements.push(stowed(WeaponSlotKind::MainHand, id, false));
            }
            if let Some(id) = off_id {
                placements.push(stowed(WeaponSlotKind::OffHand, id, true));
            }
            if let Some(id) = focus_id {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            }
        }
        (_, LoadoutStance::Caster) => {
            let is_divine = context.profile.anim_style.as_deref() == Some("divine_caster");
            let mut right_occupied = false;
            let mut left_occupied = false;
            // SRD 5.2.1: a staff is an arcane focus itself. Drawn, a staff or polearm is held in
            // both hands, casting included, and a separate focus rides on the hip.
            let haft_in_both = main_id.is_some_and(is_long_haft) && off_id.is_none();
            if let Some(id) = focus_id
                && haft_in_both
            {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            } else if let Some(id) = focus_id {
                let offhand = srd_weapon_spec(id).is_some_and(|spec| spec.offhand_focus);
                let socket = if offhand {
                    left_occupied = true;
                    WeaponSocket::LeftHand
                } else {
                    right_occupied = true;
                    WeaponSocket::RightHand
                };
                placements.push(WeaponPlacement {
                    slot: WeaponSlotKind::Focus,
                    weapon_id: id.to_owned(),
                    socket,
                    mode: WeaponUseMode::OneHanded,
                    is_primary_active: true,
                });
            }
            if let Some(id) = main_id {
                let main_is_2h = is_two_handed_weapon(id, loadout.versatile_two_handed);
                let has_shield = off_id == Some("shield");
                if !right_occupied && (main_is_2h || !has_shield || is_divine) {
                    // SRD 5.2.1: a caster may hold any other 2H weapon in one hand while
                    // casting somatic components with the other.
                    placements.push(WeaponPlacement {
                        slot: WeaponSlotKind::MainHand,
                        weapon_id: id.to_owned(),
                        socket: WeaponSocket::RightHand,
                        mode: if haft_in_both {
                            WeaponUseMode::TwoHanded
                        } else {
                            WeaponUseMode::OneHanded
                        },
                        is_primary_active: focus_id.is_none() || haft_in_both,
                    });
                } else {
                    placements.push(stowed(WeaponSlotKind::MainHand, id, false));
                }
            }
            if let Some(id) = off_id {
                if id == "shield" && !left_occupied {
                    placements.push(WeaponPlacement {
                        slot: WeaponSlotKind::OffHand,
                        weapon_id: id.to_owned(),
                        socket: WeaponSocket::LeftForearm,
                        mode: WeaponUseMode::Shield,
                        is_primary_active: false,
                    });
                } else {
                    placements.push(stowed(WeaponSlotKind::OffHand, id, true));
                }
            }
            if let Some(id) = ranged_id
                && !duplicate_ranged
            {
                placements.push(stowed(WeaponSlotKind::Ranged, id, false));
            }
        }
        _ => {
            // The feed can name a third melee item outside the display loadout.
            // Keep that cue through anticipation and recovery, with the inventory
            // item in its own stowed slot. The next cue selects afresh.
            let alternate = active_attack.filter(|id| {
                Some(*id) != main_id
                    && Some(*id) != off_id
                    && srd_weapon_spec(id)
                        .is_some_and(|s| !s.is_ranged && !s.is_focus && !s.is_shield)
            });
            let drawn = alternate.or(main_id);
            let main_is_2h = drawn.is_some_and(|id| {
                (is_two_handed_weapon(id, loadout.versatile_two_handed) || is_long_haft(id))
                    && (off_id.is_none() || srd_weapon_spec(id).is_some_and(|s| s.is_two_handed))
            });
            if alternate.is_some()
                && let Some(id) = main_id
            {
                placements.push(stowed(WeaponSlotKind::MainHand, id, false));
            }
            if let Some(id) = drawn {
                let mode = if main_is_2h {
                    WeaponUseMode::TwoHanded
                } else {
                    WeaponUseMode::OneHanded
                };
                placements.push(WeaponPlacement {
                    slot: if alternate.is_some() {
                        WeaponSlotKind::Action
                    } else {
                        WeaponSlotKind::MainHand
                    },
                    weapon_id: id.to_owned(),
                    socket: WeaponSocket::RightHand,
                    mode,
                    is_primary_active: true,
                });
            }
            if let Some(id) = off_id {
                if !main_is_2h {
                    let (socket, mode) = if weapon_class_of(id) == WeaponClass::Shield {
                        (WeaponSocket::LeftForearm, WeaponUseMode::Shield)
                    } else {
                        (WeaponSocket::LeftHand, WeaponUseMode::OneHanded)
                    };
                    placements.push(WeaponPlacement {
                        slot: WeaponSlotKind::OffHand,
                        weapon_id: id.to_owned(),
                        socket,
                        mode,
                        is_primary_active: drawn.is_none(),
                    });
                } else {
                    placements.push(stowed(WeaponSlotKind::OffHand, id, true));
                }
            }
            if let Some(id) = ranged_id
                && Some(id) != drawn
                && !duplicate_ranged
            {
                placements.push(stowed(WeaponSlotKind::Ranged, id, false));
            }
            if let Some(id) = focus_id {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            }
        }
    }

    // A fallen figure draws no weapon: nothing in its hands, on its back or at its hips lies
    // under, across or through the body on the floor.
    if matches!(
        context.anim_state,
        AnimState::Death | AnimState::Down | AnimState::Prone
    ) {
        placements.clear();
    }
    if unarmed {
        // A free hand is a stow, not an inventory removal.
        at_rest(&mut placements);
    } else {
        resolve_back_stow_conflicts(&mut placements);
    }
    placements
}

fn stowed(slot: WeaponSlotKind, weapon_id: &str, is_off_hand_slot: bool) -> WeaponPlacement {
    WeaponPlacement {
        slot,
        weapon_id: weapon_id.to_owned(),
        socket: stow_socket_for(weapon_id, is_off_hand_slot),
        mode: WeaponUseMode::Stowed,
        is_primary_active: false,
    }
}

/// Return carried props to their wardrobe sockets after the battle.
pub fn at_rest(items: &mut [WeaponPlacement]) {
    for item in items.iter_mut() {
        item.socket = stow_socket_for(&item.weapon_id, item.slot == WeaponSlotKind::OffHand);
        item.mode = WeaponUseMode::Stowed;
        item.is_primary_active = false;
    }
    resolve_back_stow_conflicts(items);
}

/// Ensures two stowed weapons sharing `BackDiagonal` cross in an X instead of overlapping.
fn resolve_back_stow_conflicts(placements: &mut [WeaponPlacement]) {
    let mut diagonal_used = false;
    for placement in placements {
        if placement.mode == WeaponUseMode::Stowed && placement.socket == WeaponSocket::BackDiagonal
        {
            if diagonal_used {
                placement.mode = WeaponUseMode::StowedCrossedBack;
            } else {
                diagonal_used = true;
            }
        }
    }
}
