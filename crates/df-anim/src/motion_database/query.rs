use std::sync::Arc;

use df_rig::{StandardClip, WeaponClass};

use super::fit::{place, rest_motion, stance_forms, travel};
use super::index::MotionRecord;
use super::moves::{GaitMove, MotionKind, MotionMove, SpellQuery, WeaponMove};
use super::store::MotionDatabase;
use super::types::{MotionAnswer, MotionDefence, MotionEntry, MotionFit};
use crate::body::BodyProportions;
use crate::combat::{BodyRest, CombatCatalog, CombatMove};
use crate::error::AnimError;
use crate::mask::BoneMask;
use crate::state_machine::{ActionBody, MotionMachine, MotionMachineConfig};
use crate::synth::{Handedness, PaceLevel};

/// The most a gait cycle's source may gap over the stretch its loop is closed across
/// ([`MotionCycleCut::pose_gap`](super::MotionCycleCut::pose_gap)) for a machine to travel by it:
/// a cycle cut from a source that repeats itself worse is left out, and the figure goes faster on
/// the next slower gait instead. The build leaves out a cycle whose closed seam still shows, so
/// every cycle of a built index is far under this.
const CLEAN_CYCLE_GAP: f32 = 0.5;

impl MotionDatabase {
    /// The place in the index of the record that answers `motion` for `weapon` (see
    /// [`place`]) with take `variation`, and how many takes the move has there. A variation
    /// past the last take wraps: take `variation` modulo the number of takes, everywhere.
    pub(super) fn take_place(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        variation: u64,
    ) -> Option<(usize, usize)> {
        let best = &self.records[place(self.records.iter(), weapon, motion)?];
        let of_move = |record: &MotionRecord| {
            record.weapon_class == best.weapon_class && record.motion == best.motion
        };
        let takes = self.records.iter().filter(|record| of_move(record)).count();
        let variant = (variation % takes as u64) as usize;
        let taken = self
            .records
            .iter()
            .position(|record| of_move(record) && record.variant == variant)?;
        Some((taken, takes))
    }

    /// The entry that answers `motion` for `weapon` with take `variation`
    /// ([`MotionDatabase::take_place`]), and how many takes the move has there. Refused as
    /// [`AnimError::NoMotion`] when the index has no clip for the move and as
    /// [`AnimError::MotionNotLoaded`] when its clip is not in yet.
    fn take(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        variation: u64,
    ) -> Result<(&MotionEntry, usize), AnimError> {
        let (taken, takes) = self
            .take_place(weapon, motion, variation)
            .ok_or(AnimError::NoMotion { weapon, motion })?;
        match self.places.binary_search(&taken) {
            Ok(at) => Ok((&self.entries[at], takes)),
            Err(_) => Err(AnimError::MotionNotLoaded {
                id: self.records[taken].id.clone(),
                file: self.records[taken].file.clone(),
            }),
        }
    }

    /// `entry`'s clip in form `fit` (as [`MotionEntry::fit`] gives it) as a figure holding
    /// `weapon` plays it: the entry's own ([`MotionEntry::clip`]), but a move for any
    /// weapon ([`eases_by_class`](super::fit::eases_by_class)) played with a weapon class that has
    /// a guard of its own is eased onto that guard, fitted once, the first time the class asks.
    /// While that guard (or a lying hold the move rests in) is not in, it is the entry's own.
    fn held_clip<'a>(
        &'a self,
        entry: &'a MotionEntry,
        weapon: Option<WeaponClass>,
        fit: MotionFit,
    ) -> &'a Arc<StandardClip> {
        let own = entry.clip(fit);
        let (Some(class), Some(by_class)) = (weapon, &entry.by_class) else {
            return own;
        };
        let Some(rules) = entry.record.motion.plays_as() else {
            return own;
        };
        let rest_place =
            |rest: BodyRest| place(self.records.iter(), Some(class), rest_motion(rest));
        let own_guard = rest_place(BodyRest::Guard)
            .is_some_and(|guard| self.records[guard].weapon_class == Some(class));
        let rest_pose = |rest: BodyRest| self.rests[rest_place(rest)?].as_ref();
        let rests_in = [rules.starts(), rules.ends()]
            .into_iter()
            .all(|rest| rest_place(rest).is_none() || rest_pose(rest).is_some());
        let slot = WeaponClass::ALL.iter().position(|known| *known == class);
        let (true, true, Some(slot)) = (own_guard, rests_in, slot) else {
            return own;
        };
        let fitted = by_class.fitted[slot].get_or_init(|| {
            // The same fitting gave the entry its own forms, so it does not fail here.
            let (whole_body, overlay) =
                stance_forms(&entry.record, &by_class.source, rest_pose).ok()?;
            Some((Arc::new(whole_body), overlay.map(Arc::new)))
        });
        match (fit, fitted) {
            (MotionFit::WholeBody, Some((whole_body, _))) => whole_body,
            (MotionFit::Overlay, Some((_, Some(overlay)))) => overlay,
            _ => own,
        }
    }

    /// The best take that answers `motion` for `weapon`, where its clip is in.
    fn entry(&self, weapon: Option<WeaponClass>, motion: MotionMove) -> Option<&MotionEntry> {
        self.take(weapon, motion, 0).ok().map(|(entry, _)| entry)
    }

    /// Everything about `motion` played with `weapon` (`None`: no weapon class) in form
    /// `fit`: the weapon class's own clip, else the fallbacks the module lists, each in one
    /// [`MotionAnswer`]. A move for any weapon that starts or ends on guard is given eased
    /// onto `weapon`'s own guard (fitted the first time the class asks, and shared after),
    /// so it starts and ends in the stance the figure stands in; while that guard is not in
    /// yet it is the form for no weapon class. Refused as [`AnimError::NoMotion`], naming the
    /// class and the move, when no clip answers, and as [`AnimError::MotionNotLoaded`],
    /// naming the clip file to give [`MotionDatabase::insert`], when the clip that answers
    /// is not in yet.
    ///
    /// `variation` chooses among the move's takes, and is the caller's to own: 0 is the best
    /// take, and any number names take `variation` modulo the number of takes
    /// ([`MotionAnswer::takes`]), so a draw from the caller's own random numbers is a fair
    /// choice and the same number always gives the same take. Nothing here is random.
    pub fn answer(
        &self,
        weapon: Option<WeaponClass>,
        motion: MotionMove,
        fit: MotionFit,
        variation: u64,
    ) -> Result<MotionAnswer<'_>, AnimError> {
        let (entry, takes) = self.take(weapon, motion, variation)?;
        let rules = motion.plays_as();
        let fit = entry.fit(fit);
        let clip = self.held_clip(entry, weapon, fit);
        let (starts, ends) = rules.map_or((BodyRest::Guard, BodyRest::Guard), |rules| {
            (rules.starts(), rules.ends())
        });
        let on_guard = starts == BodyRest::Guard || ends == BodyRest::Guard;
        let guard = on_guard
            .then(|| self.entry(weapon, MotionMove::Weapon(WeaponMove::Guard)))
            .flatten()
            .map(|guard| &guard.whole_body);
        Ok(MotionAnswer {
            motion,
            record: &entry.record,
            variant: entry.record.variant,
            takes,
            fit,
            clip,
            body: rules.map_or(ActionBody::WholeBody, CombatMove::body),
            mask: match fit {
                MotionFit::WholeBody | MotionFit::Loop => BoneMask::FULL_BODY,
                MotionFit::Overlay => BoneMask::FEATHERED_UPPER,
            },
            loops: fit == MotionFit::Loop || rules.is_none_or(CombatMove::loops),
            holds: rules.is_some_and(CombatMove::holds),
            release_s: entry
                .record
                .release_s
                .filter(|_| entry.evasion_peak_s.is_none()),
            evasion_peak_s: entry.evasion_peak_s,
            length_s: clip.duration_s(),
            travel: match fit {
                MotionFit::WholeBody => entry.travel,
                MotionFit::Overlay | MotionFit::Loop => travel(clip),
            },
            starts,
            ends,
            shield_arm: entry.shield_arm,
            spell: entry.record.spell,
            guard,
        })
    }

    /// Every weapon class the index has a clip of its own for, in df-rig's order. A class
    /// not listed still plays the moves for any weapon.
    pub fn weapon_classes(&self) -> Vec<WeaponClass> {
        WeaponClass::ALL
            .into_iter()
            .filter(|class| {
                self.records
                    .iter()
                    .any(|record| record.weapon_class == Some(*class))
            })
            .collect()
    }

    /// Every move a figure holding `weapon` has a clip for, each once: the class's own, in
    /// the index's order, then the moves for any weapon it has none of its own for. With no
    /// weapon class, the moves for any weapon. [`MotionDatabase::answer`] answers each (and
    /// the catalog moves a listed weapon move stands for). It reads the index: a move is
    /// listed whether or not its clip is in yet.
    pub fn moves(&self, weapon: Option<WeaponClass>) -> Vec<MotionMove> {
        let of = |class: Option<WeaponClass>| {
            self.records
                .iter()
                .filter(move |record| record.weapon_class == class && record.variant == 0)
                .map(|record| record.motion)
        };
        let mut moves: Vec<MotionMove> = weapon
            .map(|class| of(Some(class)).collect())
            .unwrap_or_default();
        for motion in of(None) {
            if !moves.contains(&motion) {
                moves.push(motion);
            }
        }
        moves
    }

    /// Every move of `kind` a figure holding `weapon` has a clip for
    /// ([`MotionDatabase::moves`], of that kind only): every dance is
    /// `moves_of(weapon, MotionKind::Dance)`, every taunt `MotionKind::Taunt`.
    pub fn moves_of(&self, weapon: Option<WeaponClass>, kind: MotionKind) -> Vec<MotionMove> {
        let mut moves = self.moves(weapon);
        moves.retain(|motion| motion.kind() == kind);
        moves
    }

    /// Every spell a figure holding `weapon` has a clip for whose shape `query` asks for
    /// (the shape of its best take): the default query lists them all.
    pub fn spells(&self, weapon: Option<WeaponClass>, query: &SpellQuery) -> Vec<MotionMove> {
        let mut spells = self.moves_of(weapon, MotionKind::Spell);
        spells.retain(|motion| {
            self.take_place(weapon, *motion, 0)
                .and_then(|(taken, _)| self.records[taken].spell)
                .is_some_and(|shape| query.admits(&shape))
        });
        spells
    }

    /// Every defence that answers `attack` for a defender holding `defender` (`None`: no
    /// weapon class), dodges first: the defences [`MotionMove::defences`] names for the
    /// attack's line that the database has a clip with an evasion peak for (each clip once),
    /// each in its take `variation` ([`MotionDatabase::answer`]) and with the lead that puts
    /// that peak on the attack's release. Refused as [`AnimError::NotAnAttack`] when `attack`
    /// has no line or no release time. A defence whose clip is not in yet is left out.
    pub fn answers_to(
        &self,
        attack: &MotionAnswer<'_>,
        defender: Option<WeaponClass>,
        variation: u64,
    ) -> Result<Vec<MotionDefence<'_>>, AnimError> {
        let (Some(line), Some(release_s)) = (attack.motion.attack_line(), attack.release_s) else {
            return Err(AnimError::NotAnAttack {
                motion: attack.motion,
            });
        };
        let mut defences: Vec<MotionDefence<'_>> = Vec::new();
        for (defence, kind) in MotionMove::defences(line, defender) {
            let Ok(answer) = self.answer(defender, defence, MotionFit::WholeBody, variation) else {
                continue;
            };
            let Some(peak_s) = answer.evasion_peak_s else {
                continue;
            };
            // A clip that answers two defences' keys is one defence.
            if !defences
                .iter()
                .any(|listed| listed.answer.record == answer.record)
            {
                defences.push(MotionDefence {
                    kind,
                    answer,
                    lead_s: release_s - peak_s,
                });
            }
        }
        Ok(defences)
    }

    /// A ready machine for a figure of proportions `body` holding `weapon` (`None`: no weapon
    /// class) in its `handedness` hand: it stands in the class's guard, travels by the
    /// database's walks and runs (a cycle cut too far from a clean loop is left out) and
    /// plays the database's moves for that class ([`MotionMachine::play`]). The guard and
    /// the gait cycles are shared, not copied.
    ///
    /// With a walk and a run, its paces are its gaits' own speeds: [`PaceLevel::Walk2`] the
    /// walk's, `Walk3` the brisk walk's, `Run1` the jog's, `Run2` the run's and `Run3` the
    /// sprint's. If the two running increments are badly uneven, `Run2` requests
    /// the geometric midpoint for equal proportional steps. `Walk1`, and a pace whose
    /// gait the database lacks, is its share ([`PaceLevel::speed_share`]) of the walk's or
    /// the run's. Without a walk or a run the paces are shares of its slowest and fastest
    /// gaits.
    ///
    /// Refused as [`AnimError::NoMotion`] without a guard, as [`AnimError::NoGaits`]
    /// without a usable walk or run, and as [`AnimError::MotionNotLoaded`] while the guard or
    /// a walk or run of the class is not in yet ([`MotionDatabase::missing_for_machine`]
    /// lists them all).
    pub fn machine(
        &self,
        body: &BodyProportions,
        weapon: Option<WeaponClass>,
        handedness: Handedness,
        config: MotionMachineConfig,
    ) -> Result<MotionMachine, AnimError> {
        if let Some(needed) = self.missing_for_machine(weapon).first() {
            return Err(AnimError::MotionNotLoaded {
                id: needed.id.to_owned(),
                file: needed.file.to_owned(),
            });
        }
        let guard = self.answer(
            weapon,
            MotionMove::Weapon(WeaponMove::Guard),
            MotionFit::WholeBody,
            0,
        )?;
        let gait = |gait: GaitMove| {
            let entry = self.entry(weapon, MotionMove::Gait(gait))?;
            let clean = entry
                .record
                .fit
                .cycle
                .is_none_or(|cut| cut.pose_gap <= CLEAN_CYCLE_GAP);
            let cycle = entry.cycle.as_ref().filter(|_| clean)?;
            Some((entry.record.id.clone(), Arc::clone(cycle)))
        };
        let cycles = GaitMove::ALL.into_iter().filter_map(gait).collect();
        let speed_m_s = |walked: GaitMove| {
            gait(walked).map(|(_, cycle)| cycle.speed_hip_heights_per_s() * body.hip_height_m())
        };
        let machine =
            MotionMachine::of_cycles(Arc::clone(guard.clip), cycles, body.clone(), config)?
                .with_weapon(weapon)
                .with_handedness(handedness);
        // A pace is its own gait's speed where the database has that gait, and otherwise its
        // share of the walk's or the run's.
        let pace_speed_m_s = |pace: PaceLevel| {
            let (own, shared) = match pace {
                PaceLevel::Walk1 => (None, GaitMove::Walk),
                PaceLevel::Walk2 => (Some(GaitMove::Walk), GaitMove::Walk),
                PaceLevel::Walk3 => (Some(GaitMove::WalkBrisk), GaitMove::Walk),
                PaceLevel::Run1 => (Some(GaitMove::Jog), GaitMove::Run),
                PaceLevel::Run2 => (Some(GaitMove::Run), GaitMove::Run),
                PaceLevel::Run3 => (Some(GaitMove::Sprint), GaitMove::Run),
            };
            own.and_then(speed_m_s)
                .or_else(|| speed_m_s(shared).map(|speed_m_s| pace.speed_share() * speed_m_s))
        };
        let paces = PaceLevel::ALL.map(pace_speed_m_s);
        Ok(match paces {
            [
                Some(walk1),
                Some(walk2),
                Some(walk3),
                Some(run1),
                Some(run2),
                Some(run3),
            ] => {
                // Some captures put the jog only 7% below the run and the sprint
                // 58% above it. Retain all the natural cycle speeds for foot sync.
                // Only the requested travel speed changes, so the blend can use
                // both neighbouring cycles and keep phase through the transition.
                let lower = run2 / run1 - 1.0;
                let upper = run3 / run2 - 1.0;
                let run2 = if run3 > run1 && lower.max(upper) > 2.0 * lower.min(upper) {
                    (run1 * run3).sqrt()
                } else {
                    run2
                };
                machine.with_pace_speeds([walk1, walk2, walk3, run1, run2, run3])
            }
            _ => machine,
        })
    }

    /// Replaces in `catalog` every move the database answers for `weapon`, in form `fit`
    /// (as [`MotionDatabase::answer`] gives it), and its stance with the database's guard; a
    /// move the database lacks stays as it was (synthesized). Each move keeps its rules.
    /// Returns the moves replaced. The database's clips are right-handed.
    pub fn fill_catalog(
        &self,
        catalog: &mut CombatCatalog,
        weapon: WeaponClass,
        fit: MotionFit,
    ) -> Vec<CombatMove> {
        if let Some(guard) = self.entry(Some(weapon), MotionMove::Weapon(WeaponMove::Guard)) {
            catalog.set_imported_stand(Arc::clone(&guard.whole_body));
        }
        CombatMove::ALL
            .into_iter()
            .filter(|&combat_move| {
                let Some(entry) = self.entry(Some(weapon), MotionMove::Combat(combat_move)) else {
                    return false;
                };
                catalog.set_imported(
                    combat_move,
                    Arc::clone(self.held_clip(entry, Some(weapon), entry.fit(fit))),
                    entry.record.release_s,
                );
                true
            })
            .collect()
    }
}
