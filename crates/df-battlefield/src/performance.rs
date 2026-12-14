//! Use the fitted motion library for body performances, keeping manifest event times as the
//! authority for dice, projectiles, contact and recovery. One fitted library per page.
use crate::models::AnimState;
use df_anim::{
    CombatMove, MotionAnswer, MotionDatabase, MotionFit, MotionMove, RetimeSpec, StrikeDirection,
    WeaponMove, WeightClass,
};
use df_rig::{StandardPose, WeaponClass};
use std::sync::OnceLock;

const INDEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/battle_motions.json"));

pub(crate) fn library() -> Result<Option<&'static MotionDatabase>, &'static str> {
    static DATABASE: OnceLock<Result<MotionDatabase, String>> = OnceLock::new();
    if INDEX.is_empty() {
        return Ok(None);
    }
    DATABASE
        .get_or_init(|| {
            let mut remaining: &[u8] =
                include_bytes!(concat!(env!("OUT_DIR"), "/battle_motions.deflate"));
            // MotionDatabase loads once in index order. Bound every decompression and reject a
            // truncated pack before exposing any performance.
            MotionDatabase::load(INDEX, |_| {
                let length = u32::from_le_bytes(remaining.get(..4)?.try_into().ok()?) as usize;
                let (compressed, tail) = remaining.get(4..)?.split_at_checked(length)?;
                remaining = tail;
                miniz_oxide::inflate::decompress_to_vec_with_limit(compressed, 2_000_000).ok()
            })
            .map_err(|error| error.to_string())
        })
        .as_ref()
        .map(Some)
        .map_err(String::as_str)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Performance {
    entry: MotionAnswer<'static>,
    timing: Option<RetimeSpec>,
}

impl Performance {
    pub(crate) fn for_action(
        class: Option<WeaponClass>,
        state: AnimState,
        variant: u64,
        duration_s: Option<f32>,
        release_s: Option<f32>,
    ) -> Option<Self> {
        use MotionMove::{Combat, Weapon};
        use WeaponMove as Move;
        let library = library().ok()??;
        let alternate = !variant.is_multiple_of(2);
        let heavy = matches!(state, AnimState::Critical | AnimState::MeleeHeavy);
        // Stay on the same guard between actions. The event variant is stable
        // across replays and shared by the preview and the actual release.
        let take = if state == AnimState::Idle { 0 } else { variant };
        let find = |motion| {
            library
                .answer(class, motion, MotionFit::WholeBody, take)
                .ok()
        };
        let entry = match state {
            AnimState::Idle => find(Weapon(if class.is_some() {
                Move::Guard
            } else {
                Move::UnarmedGuard
            })),
            AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical => {
                let swing = if alternate {
                    StrikeDirection::LeftToRight
                } else {
                    StrikeDirection::RightToLeft
                };
                if class == Some(WeaponClass::Thrown) {
                    // The same held prop can have a melee cue or an airborne one.
                    find(Combat(CombatMove::Thrust))
                } else if class.is_none() {
                    find(Weapon(if alternate { Move::Jab } else { Move::Hook }))
                } else {
                    heavy
                        .then(|| find(Weapon(Move::Heavy)))
                        .flatten()
                        .or_else(|| find(Weapon(Move::Strike(swing))))
                        .or_else(|| find(Combat(CombatMove::Slash)))
                }
            }
            AnimState::Parry => find(Combat(CombatMove::Parry)),
            AnimState::Cast => find(Weapon(if alternate {
                Move::CircleCast
            } else {
                Move::FlickForward
            }))
            .or_else(|| find(Combat(CombatMove::SpellBolt))),
            AnimState::Thrown => library
                .answer(
                    Some(WeaponClass::Thrown),
                    Weapon(Move::OverhandThrow),
                    MotionFit::WholeBody,
                    take,
                )
                .ok(),
            // The bow has its own side-on animation and string constraint.
            AnimState::Ranged if class == Some(WeaponClass::Crossbow) => {
                find(Weapon(Move::AimAndFire))
            }
            _ => None,
        }?;
        let duration = entry.clip.duration_s();
        let timing = match duration_s {
            None => None,
            Some(target) => Some(match (entry.record.release_s, release_s) {
                (Some(source), Some(at)) => {
                    let weight = if heavy {
                        WeightClass::Heavy
                    } else if state == AnimState::Melee && class != Some(WeaponClass::Dagger) {
                        WeightClass::Medium
                    } else {
                        WeightClass::Light
                    };
                    RetimeSpec::lock_impact(duration, source, target, at, weight).ok()?
                }
                _ => RetimeSpec::new(duration, target, df_anim::TimeWarp::identity()).ok()?,
            }),
        };
        Some(Self { entry, timing })
    }

    /// The event planner needs this exact pose before the live performance has started.
    /// Sampling the authored contact avoids emitting from the previous idle pose.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn release(&self) -> Option<StandardPose> {
        let at = self.entry.record.release_s?;
        Some(self.entry.clip.sample(at, false))
    }

    pub(crate) fn id(&self) -> &str {
        &self.entry.record.id
    }

    pub(crate) fn sample(&self, elapsed_s: f32) -> StandardPose {
        let source_s = self
            .timing
            .as_ref()
            .map_or(elapsed_s, |warp| warp.source_time_s(elapsed_s));
        self.entry.clip.sample(source_s, self.timing.is_none())
    }
}
