use std::collections::BTreeMap;

use super::{LogClock, VfxStage};
use crate::figures::Pose;
use crate::footsteps::Walker;
use crate::sprites::{Facing, Sprite, add_sprite, picture_tint, side_rim};
use crate::status::{Bearer, BodyLook, PictureLook, Status, add_shadow, add_status, body_slots};
use crate::vfx_shapes::VfxVertex;
use crate::wire::{CreatureSize, GridView, Side};

/// A figure's base radius for each square of the creature's space, in metres.
const BASE_RADIUS_M: f32 = 0.62;
/// The family (by id in the effect library) of a dying figure's heartbeat; a family the library
/// lacks falls back to its first.
const DYING_FAMILY: &str = "blood";
/// The look of a condition the library's `conditions` table gives no family.
const STATUS_FAMILY: &str = "arcane";

/// One combatant's figure this frame, for its sprite.
pub struct FigureState<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub base: [f32; 3],
    pub heading: f32,
    pub size: CreatureSize,
    pub side: Side,
    pub pose: Pose,
    pub conditions: &'a [String],
    pub close: bool,
    /// Whether its rigged model stands for it (`model_stage`): it is dressed, but its sprite is
    /// not drawn.
    pub modelled: bool,
    pub travel: Option<crate::motion::Travel>,
    /// Optional custom cutout standee URL (`CombatantVisual::standee_url`).
    pub standee_url: Option<&'a str>,
    /// Whether this combatant carries custom tabletop visual metadata (suppressing hardcoded demo
    /// `hero-3`/`hero-4` overrides).
    pub has_custom_visual: bool,
}

/// How a modelled figure looks this frame: what its sprite would be tinted, flashed and faded by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelLook {
    pub tint: [f32; 3],
    /// How strongly it flashes now, 0 to 1, and its blow's colour (linear RGB).
    pub flash: f32,
    pub flash_colour: [f32; 3],
    pub fade: f32,
    pub grey: f32,
    /// Its rim light, its side's colour (`sprites::side_rim`).
    pub rim: [f32; 3],
    /// How strongly its edges waver (an invisible or blurred figure).
    pub shimmer: f32,
    /// The looks it wears on its body (`status::body_slots`), in `BodyLook::ALL`'s order.
    pub body: [[f32; 4]; BodyLook::COUNT],
}

/// Where a figure's sprite stood on the last frame.
#[derive(Clone, Copy)]
pub(super) struct Stood {
    base: [f32; 3],
    heading: f32,
    eye: [f32; 3],
    bob_ms: f64,
}

/// A figure kept for its sprite and its looks.
pub(super) struct SpriteFigure {
    id: String,
    quadruped: bool,
    sprite: Sprite,
    /// Its looks, each with its family's index.
    statuses: Vec<(Status, u32)>,
    /// The looks it wears on its body when it is drawn as its model.
    body: [[f32; 4]; BodyLook::COUNT],
    modelled: bool,
}

impl VfxStage {
    /// How figure `id`'s model looks this frame (as its sprite would), once `set_figures` has it.
    pub fn model_look(&self, id: &str) -> Option<ModelLook> {
        let figure = self.figures.iter().find(|figure| figure.id == id)?;
        let sprite = &figure.sprite;
        Some(ModelLook {
            tint: picture_tint(sprite.pose, false, sprite.side, &sprite.look),
            flash: sprite.flash,
            flash_colour: self.family_colour(sprite.flash_family).unwrap_or([1.0; 3]),
            fade: sprite.look.fade,
            grey: sprite.look.grey,
            rim: side_rim(sprite.side),
            shimmer: sprite.look.shimmer,
            body: figure.body,
        })
    }

    /// The battle `grid`'s floor, where the walkers' footfalls kick up dust.
    pub fn set_floor(&mut self, grid: &GridView) {
        self.footsteps.set_grid(grid);
    }

    /// How strongly the walkers kick up dust (the scene's `footsteps.strength`), 0 to 1.
    pub fn set_footsteps(&mut self, strength: f32) {
        self.footsteps.set_strength(strength);
    }

    /// Runs the standing pictures' bob `breath_ms` ahead of the stage's clock: while the battle
    /// is paused its clock stands still and they keep breathing (`pause::PauseClock::breath_ms`).
    pub fn set_breath(&mut self, breath_ms: f64) {
        self.breath_ms = breath_ms;
    }

    pub fn plant(
        &mut self,
        figure: &FigureState<'_>,
        step: crate::battle_stride::Plant,
        now_ms: f64,
    ) {
        let walker = Walker {
            id: figure.id,
            base: step.at,
            measured_since: figure.travel.map(|t| t.started_ms),
            size: figure.size,
            pose: figure.pose,
        };
        self.footsteps
            .plant(&walker, figure.heading, step.running, now_ms);
    }

    /// The figures to stand pictures for this frame (those with art), with their conditions.
    pub fn set_figures(&mut self, figures: &[FigureState<'_>], now_ms: f64) {
        let walkers: Vec<Walker<'_>> = figures
            .iter()
            .map(|figure| Walker {
                measured_since: figure.travel.map(|t| t.started_ms),
                id: figure.id,
                base: figure.base,
                size: figure.size,
                pose: figure.pose,
            })
            .collect();
        let stepped = self.footsteps.follow(&walkers, now_ms);
        if !stepped.is_empty() {
            self.record(stepped, LogClock::Stage);
        }
        let mut kept = Vec::with_capacity(figures.len());
        for figure in figures {
            let Some((layer, faces, silhouette)) = self
                .art_layer_for(
                    figure.id,
                    figure.kind,
                    figure.size,
                    figure.standee_url,
                    figure.has_custom_visual,
                )
                .or_else(|| figure.modelled.then_some((0, Facing::Front, false)))
            else {
                continue;
            };
            let statuses = self.statuses(figure);
            let body = self.body(figure);
            let look = statuses
                .iter()
                .map(|(status, _)| status.picture())
                .fold(PictureLook::PLAIN, PictureLook::with);
            kept.push(SpriteFigure {
                id: figure.id.to_owned(),
                quadruped: figure.modelled
                    && crate::battle_cast::wolf(figure.kind)
                    && !figure.has_custom_visual,
                modelled: figure.modelled,
                statuses,
                body,
                sprite: Sprite {
                    base: figure.base,
                    heading: figure.heading,
                    size: figure.size,
                    side: figure.side,
                    pose: figure.pose,
                    layer,
                    faces,
                    silhouette,
                    flash: self.play.flash(figure.id, now_ms),
                    flash_family: self.play.flash_family(figure.id, now_ms).unwrap_or(0),
                    look,
                    bob_ms: now_ms + self.breath_ms + bob_phase_ms(figure.id),
                },
            });
        }
        self.figures = kept;
    }

    /// The looks on `figure`, each once, in a fixed order, with the family the library gives
    /// its condition (a dying figure's heartbeat in `DYING_FAMILY`); none on the dead.
    fn statuses(&self, figure: &FigureState<'_>) -> Vec<(Status, u32)> {
        if figure.conditions.is_empty() && figure.pose != Pose::Down {
            return Vec::new();
        }
        let Some(manifest) = self.library.as_ref().filter(|_| figure.pose != Pose::Dead) else {
            return Vec::new();
        };
        let mut looks: BTreeMap<Status, u32> = BTreeMap::new();
        for condition in figure.conditions {
            if let Some(status) = Status::of_condition(condition) {
                if figure.close
                    && !matches!(
                        status,
                        Status::Burning | Status::Raging | Status::Poisoned | Status::Frightened
                    )
                {
                    continue;
                }
                let family = manifest
                    .conditions
                    .get(condition)
                    .map_or(STATUS_FAMILY, String::as_str);
                looks.entry(status).or_insert_with(|| self.family(family));
            }
        }
        // A burning combatant already has a full flame volume and embers.
        if looks.contains_key(&Status::Burning) {
            looks.remove(&Status::Raging);
        }
        if figure.pose == Pose::Down && !figure.close {
            looks.remove(&Status::Asleep);
            looks.insert(Status::Dying, self.family(DYING_FAMILY));
        }
        looks.into_iter().collect()
    }

    /// The looks `figure` wears on its body (`status::body_slots`), in its conditions' family
    /// colours; none on the dead.
    fn body(&self, figure: &FigureState<'_>) -> [[f32; 4]; BodyLook::COUNT] {
        let Some(manifest) = self.library.as_ref().filter(|_| figure.pose != Pose::Dead) else {
            return [[0.0; 4]; BodyLook::COUNT];
        };
        body_slots(figure.conditions, &manifest.body_looks, |condition| {
            let family = manifest
                .conditions
                .get(condition)
                .map_or(STATUS_FAMILY, String::as_str);
            self.family_colour(self.family(family)).unwrap_or([1.0; 3])
        })
    }

    /// Each sprite seen from `eye`, and each of its vertices where it stood on the last frame,
    /// written into `self.sprite_now` and `self.sprite_before`.
    pub(super) fn fill_sprite_vertices(&mut self, eye: [f32; 3]) {
        let aspect = self
            .library
            .as_ref()
            .map_or(1.0, |manifest| manifest.sprites.aspect());
        self.sprite_now.clear();
        self.sprite_before.clear();
        let mut old_stood = std::mem::take(&mut self.stood);
        for figure in self.figures.iter().filter(|figure| !figure.modelled) {
            add_sprite(&mut self.sprite_now, &figure.sprite, eye, aspect);
            let here = Stood {
                base: figure.sprite.base,
                heading: figure.sprite.heading,
                eye,
                bob_ms: figure.sprite.bob_ms,
            };
            let (key, then) = match old_stood.remove_entry(&figure.id) {
                Some((key, then)) => (key, then),
                None => (figure.id.clone(), here),
            };
            self.sprite_prev.clear();
            let sprite_then = Sprite {
                base: then.base,
                heading: then.heading,
                bob_ms: then.bob_ms,
                ..figure.sprite
            };
            add_sprite(&mut self.sprite_prev, &sprite_then, then.eye, aspect);
            self.sprite_before.extend(
                self.sprite_prev
                    .iter()
                    .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
            );
            self.stood.insert(key, here);
        }
    }

    /// The table base is a square centre. During an attack the animation
    /// advances independently, taking the shadow and aura with it.
    pub fn follow_poses(&mut self, models: &crate::model_stage::ModelStage) {
        for figure in &mut self.figures {
            if figure.modelled
                && figure.sprite.pose == Pose::Standing
                && let Some(ground) = models.effect_ground(&figure.id)
            {
                figure.sprite.base = ground;
            }
        }
    }

    /// Each figure's contact shadow and every figure's looks.
    pub(super) fn dress_figures(&self, quads: &mut Vec<VfxVertex>, now_ms: f64) {
        for figure in &self.figures {
            let sprite = &figure.sprite;
            let bearer = Bearer {
                base: sprite.base,
                height_m: crate::figures::height_m(sprite.size)
                    * if figure.quadruped { 0.54 } else { 1. },
                radius_m: f32::from(sprite.size.squares()) * BASE_RADIUS_M,
                standing: sprite.pose == Pose::Standing,
            };
            add_shadow(quads, 0, &bearer);
            for (index, (status, family)) in figure.statuses.iter().enumerate() {
                add_status(quads, *status, *family, &bearer, index);
                if matches!(status, Status::Burning | Status::Raging) {
                    crate::status::add_embers(quads, *family, &bearer, &figure.id, now_ms);
                }
            }
        }
    }
}

/// Each figure bobs on its own phase, from its id.
fn bob_phase_ms(id: &str) -> f64 {
    let hash = id.bytes().fold(2_166_136_261_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
    });
    f64::from(hash % 2400)
}
