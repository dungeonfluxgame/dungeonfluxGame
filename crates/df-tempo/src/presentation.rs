//! State-only presentation policy for live owners that must not alter durable gameplay pins.
//! Units are permille and milliseconds. Numeric coefficients are tuning, never rules mechanics.
use df_model::checkpoint::TempoState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempoPhase {
    Calm,
    Build,
    Anticipation,
    Peak,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentationPolicy {
    pub inertia_half_life_millis: u32,
    pub decay_half_life_millis: u32,
    pub fatigue_half_life_millis: u32,
    pub fatigue_charge_permille: u16,
    pub fatigue_attenuation_permille: u16,
    pub thresholds: [u16; 3],
    pub hysteresis_permille: u16,
}

/// Producer supplies only a public target and named, bounded presentation impulse.
/// No canonical fact, entity statistics, rules expiry, or secret can cross this boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentationInput {
    pub target_permille: u16,
    pub impulse_permille: i16,
    pub release: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempoFrame {
    pub state: TempoState,
    pub phase: TempoPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentationError {
    InvalidPolicy,
    InvalidState,
    InvalidInput,
    BackwardsTime,
}

impl PresentationPolicy {
    pub fn validate(self) -> Result<(), PresentationError> {
        let [build, anticipation, peak] = self.thresholds;
        if self.inertia_half_life_millis == 0
            || self.decay_half_life_millis == 0
            || self.fatigue_half_life_millis == 0
            || self.fatigue_charge_permille > 1000
            || self.fatigue_attenuation_permille > 1000
            || !(0 < build && build < anticipation && anticipation < peak && peak <= 1000)
            || self.hysteresis_permille >= build
            || self.hysteresis_permille >= anticipation - build
            || self.hysteresis_permille >= peak - anticipation
        {
            return Err(PresentationError::InvalidPolicy);
        }
        Ok(())
    }
}

struct PresentationStep {
    intensity: i64,
    inertia: i64,
    fatigue_permille: u64,
    phase: TempoPhase,
}

fn compute_presentation_step(
    current: &TempoState,
    previous_phase: TempoPhase,
    previous_target: u16,
    now_millis: u64,
    input: PresentationInput,
    policy: PresentationPolicy,
) -> Result<PresentationStep, PresentationError> {
    policy.validate()?;
    if input.target_permille > 1000
        || previous_target > 1000
        || !(-1000..=1000).contains(&input.impulse_permille)
    {
        return Err(PresentationError::InvalidInput);
    }
    if !(0..=1000).contains(&current.intensity)
        || !(-1000..=1000).contains(&current.inertia)
        || current.fatigue.len() != 1
        || current.fatigue[0].1 > 1000
    {
        return Err(PresentationError::InvalidState);
    }
    let elapsed_ms = now_millis
        .checked_sub(current.presentation_ticks)
        .ok_or(PresentationError::BackwardsTime)?;
    let (mut intensity, mut inertia, fatigue_permille) = if elapsed_ms == 0 {
        (current.intensity, current.inertia, current.fatigue[0].1)
    } else {
        let elapsed_f64 = elapsed_ms as f64;
        let retained_share = |half_life_ms: u32| 2_f64.powf(-elapsed_f64 / f64::from(half_life_ms));
        let inertia_retained_share = retained_share(policy.inertia_half_life_millis);
        // Integrate the decaying impulse with the exponential approach to the base. This avoids
        // changing the curve when extra same-phase views sample between committed events.
        let decay_rate_per_ms = std::f64::consts::LN_2 / f64::from(policy.decay_half_life_millis);
        let (decay_retained_share, impulse_curve) =
            if policy.decay_half_life_millis == policy.inertia_half_life_millis {
                (
                    inertia_retained_share,
                    decay_rate_per_ms * elapsed_f64 * inertia_retained_share,
                )
            } else {
                let decay_retained_share = retained_share(policy.decay_half_life_millis);
                let inertia_rate_per_ms =
                    std::f64::consts::LN_2 / f64::from(policy.inertia_half_life_millis);
                (
                    decay_retained_share,
                    decay_rate_per_ms * (inertia_retained_share - decay_retained_share)
                        / (decay_rate_per_ms - inertia_rate_per_ms),
                )
            };
        let intensity = (f64::from(previous_target)
            + (current.intensity as f64 - f64::from(previous_target)) * decay_retained_share
            + current.inertia as f64 * impulse_curve)
            .round()
            .clamp(0.0, 1000.0) as i64;
        let inertia = (current.inertia as f64 * inertia_retained_share).round() as i64;
        let fatigue_permille = (current.fatigue[0].1 as f64
            * retained_share(policy.fatigue_half_life_millis))
        .round() as u64;
        (intensity, inertia, fatigue_permille)
    };
    let target_permille = i64::from(input.target_permille);
    let impulse_attenuation_permille =
        1000 - fatigue_permille * u64::from(policy.fatigue_attenuation_permille) / 1000;
    let raw_impulse = i64::from(input.impulse_permille);
    let mut charged_positive = false;
    // Mood-band impulses (push <= target) aim directly for `target_permille`. Momentary spike
    // impulses (push > target, such as free-roam arrivals above a low rest base) may rise up to
    // `target + push`, but still cool toward `target_permille` if the tempo is already above that
    // ceiling.
    let positive_ceiling = if raw_impulse <= target_permille {
        target_permille
    } else {
        (target_permille + raw_impulse).min(1000)
    };
    if raw_impulse > 0 && intensity > positive_ceiling {
        // A lower-target mood impulse must cool the tempo toward its target with falling momentum
        // rather than adding positive energy on top of an already-hot intensity.
        let gap = intensity - target_permille;
        let pull = gap.min(raw_impulse.max((gap + 1) / 2));
        inertia = inertia.min(0);
        intensity = (intensity - pull).clamp(target_permille, 1000);
        inertia = (inertia - pull).clamp(-1000, 1000);
    } else if raw_impulse < 0 && input.release && intensity > target_permille {
        // Release pulls at least half the remaining gap toward the calm target without undershoot.
        let gap = intensity - target_permille;
        let pull = gap.min(raw_impulse.abs().max((gap + 1) / 2));
        inertia = inertia.min(0);
        intensity = (intensity - pull).clamp(target_permille, 1000);
        inertia = (inertia - pull).clamp(-1000, 1000);
    } else if raw_impulse > 0 {
        let attenuated = raw_impulse * impulse_attenuation_permille as i64 / 1000;
        let push = attenuated.min(positive_ceiling - intensity);
        if input.release {
            inertia = inertia.min(0);
        }
        charged_positive = push > 0;
        let minimum_intensity_permille = if input.release { target_permille } else { 0 };
        intensity = (intensity + push).clamp(minimum_intensity_permille, 1000);
        inertia = (inertia + push).clamp(-1000, 1000);
    } else {
        if input.release {
            inertia = inertia.min(0);
        }
        // Release cannot undershoot the newly selected calm/rest base and build back upward.
        let minimum_intensity_permille = if input.release { target_permille } else { 0 };
        intensity = (intensity + raw_impulse).clamp(minimum_intensity_permille, 1000);
        inertia = (inertia + raw_impulse).clamp(-1000, 1000);
    }
    let next_fatigue_permille = if charged_positive {
        fatigue_permille
            .saturating_add(u64::from(policy.fatigue_charge_permille))
            .min(1000)
    } else {
        fatigue_permille
    };
    let phase = classify_phase(intensity as u16, previous_phase, input.release, policy);
    Ok(PresentationStep {
        intensity,
        inertia,
        fatigue_permille: next_fatigue_permille,
        phase,
    })
}

/// Half-life advancement in constant space; the clock is supplied, and the borrowed state is
/// unchanged on refusal. A single fatigue counter attenuates repeated musical impulses, while
/// negative release impulses always retain their strength. It selects no assets or mechanics.
/// `previous_target` applies to the elapsed interval; a new target starts at `now_millis`.
pub fn advance_presentation(
    current: &TempoState,
    previous_phase: TempoPhase,
    previous_target: u16,
    now_millis: u64,
    input: PresentationInput,
    policy: PresentationPolicy,
) -> Result<TempoFrame, PresentationError> {
    let step = compute_presentation_step(
        current,
        previous_phase,
        previous_target,
        now_millis,
        input,
        policy,
    )?;
    let mut state = current.clone();
    state.intensity = step.intensity;
    state.inertia = step.inertia;
    state.fatigue[0].1 = step.fatigue_permille;
    state.presentation_ticks = now_millis;
    Ok(TempoFrame {
        state,
        phase: step.phase,
    })
}

/// Advances a mutable [`TempoState`] in place without cloning its policy or fatigue references.
/// On error, `state` is left unchanged.
pub(crate) fn advance_presentation_in_place(
    state: &mut TempoState,
    previous_phase: TempoPhase,
    previous_target: u16,
    now_millis: u64,
    input: PresentationInput,
    policy: PresentationPolicy,
) -> Result<TempoPhase, PresentationError> {
    let step = compute_presentation_step(
        state,
        previous_phase,
        previous_target,
        now_millis,
        input,
        policy,
    )?;
    state.intensity = step.intensity;
    state.inertia = step.inertia;
    state.fatigue[0].1 = step.fatigue_permille;
    state.presentation_ticks = now_millis;
    Ok(step.phase)
}

fn classify_phase(
    intensity: u16,
    previous_phase: TempoPhase,
    release: bool,
    policy: PresentationPolicy,
) -> TempoPhase {
    if release && intensity >= policy.thresholds[0] {
        return TempoPhase::Release;
    }
    let phases = [
        TempoPhase::Calm,
        TempoPhase::Build,
        TempoPhase::Anticipation,
        TempoPhase::Peak,
    ];
    let mut intensity_level = policy
        .thresholds
        .iter()
        .filter(|threshold| intensity >= **threshold)
        .count();
    if let Some(prior) = phases.iter().position(|phase| *phase == previous_phase)
        && prior > intensity_level
        && intensity.saturating_add(policy.hysteresis_permille) >= policy.thresholds[prior - 1]
    {
        intensity_level = prior;
    }
    phases[intensity_level]
}

#[cfg(test)]
mod tests {
    use df_model::checkpoint::ContentReference;

    use super::*;
    fn state() -> TempoState {
        let policy = ContentReference {
            package: df_types::RevisionLabel::new(Some("tempo")).unwrap(),
            entry: df_types::RevisionLabel::new(Some("music")).unwrap(),
        };
        TempoState {
            policy: policy.clone(),
            presentation_ticks: 0,
            intensity: 800,
            inertia: 0,
            fatigue: vec![(policy, 0)],
        }
    }
    fn policy() -> PresentationPolicy {
        PresentationPolicy {
            inertia_half_life_millis: 2000,
            decay_half_life_millis: 2000,
            fatigue_half_life_millis: 10000,
            fatigue_charge_permille: 200,
            fatigue_attenuation_permille: 600,
            thresholds: [200, 450, 650],
            hysteresis_permille: 20,
        }
    }
    #[test]
    fn half_life_and_release_are_deterministic_and_clock_is_validated() {
        let input = PresentationInput {
            target_permille: 0,
            impulse_permille: 0,
            release: true,
        };
        let frame =
            advance_presentation(&state(), TempoPhase::Peak, 0, 2000, input, policy()).unwrap();
        assert_eq!(frame.state.intensity, 400);
        assert_eq!(frame.phase, TempoPhase::Release);
        assert_eq!(
            frame,
            advance_presentation(&state(), TempoPhase::Peak, 0, 2000, input, policy()).unwrap()
        );
        assert_eq!(
            advance_presentation(&frame.state, frame.phase, 0, 1, input, policy()),
            Err(PresentationError::BackwardsTime)
        );
    }
    #[test]
    fn phase_hysteresis_and_repeated_shocks_remain_bounded() {
        assert_eq!(
            classify_phase(640, TempoPhase::Peak, false, policy()),
            TempoPhase::Peak
        );
        assert_eq!(
            classify_phase(620, TempoPhase::Peak, false, policy()),
            TempoPhase::Anticipation
        );
        let mut frame = TempoFrame {
            state: state(),
            phase: TempoPhase::Peak,
        };
        for at in 1..=20 {
            frame = advance_presentation(
                &frame.state,
                frame.phase,
                800,
                at,
                PresentationInput {
                    target_permille: 800,
                    impulse_permille: 1000,
                    release: false,
                },
                policy(),
            )
            .unwrap();
            assert!((0..=1000).contains(&frame.state.intensity));
            assert!((-1000..=1000).contains(&frame.state.inertia));
            assert!(frame.state.fatigue[0].1 <= 1000);
        }
        let mut invalid = policy();
        invalid.thresholds = [650, 450, 200];
        assert_eq!(invalid.validate(), Err(PresentationError::InvalidPolicy));
    }

    #[test]
    fn repeated_positive_impulses_fatigue_but_release_remains_effective() {
        let input = PresentationInput {
            target_permille: 400,
            impulse_permille: 100,
            release: false,
        };
        let mut initial = state();
        initial.intensity = 100;
        let first =
            advance_presentation(&initial, TempoPhase::Calm, 100, 0, input, policy()).unwrap();
        let second =
            advance_presentation(&first.state, first.phase, 400, 0, input, policy()).unwrap();
        assert!(second.state.intensity > first.state.intensity);
        assert!(second.state.intensity - first.state.intensity < 100);
        let release = advance_presentation(
            &second.state,
            second.phase,
            400,
            0,
            PresentationInput {
                target_permille: 100,
                impulse_permille: -100,
                release: true,
            },
            policy(),
        )
        .unwrap();
        assert_eq!(release.state.intensity, second.state.intensity - 100);
    }

    #[test]
    fn lower_target_mood_impulses_cool_intensity_and_never_peg_at_maximum() {
        let adventure_policy = PresentationPolicy {
            inertia_half_life_millis: 16_000,
            decay_half_life_millis: 60_000,
            fatigue_half_life_millis: 120_000,
            fatigue_charge_permille: 120,
            fatigue_attenuation_permille: 300,
            thresholds: [180, 440, 720],
            hysteresis_permille: 40,
        };
        let mut hot = state();
        hot.intensity = 950;
        hot.inertia = 500;

        let mystery = advance_presentation(
            &hot,
            TempoPhase::Peak,
            840,
            0,
            PresentationInput {
                target_permille: 360,
                impulse_permille: 300,
                release: false,
            },
            adventure_policy,
        )
        .unwrap();
        assert!(
            mystery.state.intensity < hot.intensity,
            "mystery must cool intensity from {}, got {}",
            hot.intensity,
            mystery.state.intensity
        );
        assert!(mystery.state.intensity >= 360);
        assert!(
            mystery.state.inertia < 0,
            "cooling must set negative inertia, got {}",
            mystery.state.inertia
        );

        let scene_change = advance_presentation(
            &hot,
            TempoPhase::Peak,
            840,
            0,
            PresentationInput {
                target_permille: 180,
                impulse_permille: 140,
                release: false,
            },
            adventure_policy,
        )
        .unwrap();
        assert!(
            scene_change.state.intensity < hot.intensity,
            "scene_change must cool intensity from {}, got {}",
            hot.intensity,
            scene_change.state.intensity
        );
        assert!(scene_change.state.intensity >= 180);
        assert!(scene_change.state.inertia < 0);

        // Even starting pegged at 1000, a lower-target impulse strictly drops intensity.
        let mut pegged = hot;
        pegged.intensity = 1000;
        let cooled = advance_presentation(
            &pegged,
            TempoPhase::Peak,
            840,
            0,
            PresentationInput {
                target_permille: 360,
                impulse_permille: 300,
                release: false,
            },
            adventure_policy,
        )
        .unwrap();
        assert!(cooled.state.intensity < 1000);
        assert!(cooled.state.inertia < 0);
    }

    #[test]
    fn repeated_mystery_and_scene_change_transition_out_of_tension_without_whipsaw() {
        use crate::cue::{
            CueChoice, CueCondition, CueRules, Momentum, Playing, RecentCondition, decide,
        };
        use crate::run::TempoRun;

        let adventure_policy = PresentationPolicy {
            inertia_half_life_millis: 16_000,
            decay_half_life_millis: 60_000,
            fatigue_half_life_millis: 120_000,
            fatigue_charge_permille: 120,
            fatigue_attenuation_permille: 300,
            thresholds: [180, 440, 720],
            hysteresis_permille: 40,
        };
        let policy_ref = ContentReference {
            package: df_types::RevisionLabel::new(Some("tempo")).unwrap(),
            entry: df_types::RevisionLabel::new(Some("adventure")).unwrap(),
        };
        let conditions = [
            // 0: action
            CueCondition {
                intensity_min: Some(660),
                recent: Some(RecentCondition {
                    kinds: vec!["combat_start".to_owned(), "danger".to_owned()],
                    within_ms: 300_000,
                }),
                ..CueCondition::default()
            },
            // 1: tension
            CueCondition {
                intensity_min: Some(420),
                recent: Some(RecentCondition {
                    kinds: vec![
                        "tension".to_owned(),
                        "danger".to_owned(),
                        "combat_start".to_owned(),
                    ],
                    within_ms: 300_000,
                }),
                ..CueCondition::default()
            },
            // 2: mystery
            CueCondition {
                intensity_min: Some(220),
                recent: Some(RecentCondition {
                    kinds: vec!["mystery".to_owned()],
                    within_ms: 300_000,
                }),
                ..CueCondition::default()
            },
            // 3: exploration
            CueCondition {
                intensity_min: Some(140),
                recent: Some(RecentCondition {
                    kinds: vec!["exploration".to_owned(), "scene_change".to_owned()],
                    within_ms: 300_000,
                }),
                ..CueCondition::default()
            },
            // 4: tavern_calm (base)
            CueCondition::default(),
        ];
        let rules = CueRules {
            min_dwell_ms: 15_000,
            hold_margin_permille: 45,
        };
        let ready = [true; 5];
        let interrupts = [false; 5];

        let mut run = TempoRun::new(adventure_policy, 35, 100, policy_ref, 0).unwrap();
        run.impulse("combat_start", 850, false, 840, 1_000).unwrap();
        assert!(run.intensity() >= 900);
        let mut playing = Some(Playing {
            index: 0,
            since_ms: 1_000,
        });

        // Turn 1 after combat: mystery cools intensity down with falling momentum.
        let before = run.intensity();
        run.impulse("mystery", 300, false, 360, 20_000).unwrap();
        assert!(run.intensity() < before);
        let m1 = run.moment(20_000);
        assert_eq!(m1.momentum, Momentum::Falling);
        let d1 = decide(&conditions, 4, rules, &m1, playing, &ready, &interrupts);
        if let CueChoice::Switch(_) = d1.choice {
            playing = Some(Playing {
                index: d1.wanted,
                since_ms: 20_000,
            });
        }

        // Turn 2 (15s later): another mystery reaches target=360 and leaves tension for mystery.
        run.impulse("mystery", 300, false, 360, 35_000).unwrap();
        assert_eq!(run.intensity(), 360);
        let m2 = run.moment(35_000);
        let d2 = decide(&conditions, 4, rules, &m2, playing, &ready, &interrupts);
        assert_eq!(d2.wanted, 2, "wanted mystery");
        assert!(matches!(d2.choice, CueChoice::Switch(_)));
        playing = Some(Playing {
            index: d2.wanted,
            since_ms: 35_000,
        });

        // Turn 3 (15s later): a third mystery stays cleanly in mystery and never whipsaws back.
        run.impulse("mystery", 300, false, 360, 50_000).unwrap();
        assert!(run.intensity() <= 360);
        let m3 = run.moment(50_000);
        let d3 = decide(&conditions, 4, rules, &m3, playing, &ready, &interrupts);
        assert_eq!(d3.wanted, 2, "must not whipsaw back into tension");
        assert!(matches!(d3.choice, CueChoice::Keep(_)));
    }

    #[test]
    fn fifty_second_dwell_prevents_mystery_tension_ping_pong_while_interrupts_switch_immediately() {
        use crate::cue::{CueChoice, CueCondition, CueRules, Playing, RecentCondition, decide};
        use crate::run::TempoRun;

        let adventure_policy = PresentationPolicy {
            inertia_half_life_millis: 16_000,
            decay_half_life_millis: 60_000,
            fatigue_half_life_millis: 120_000,
            fatigue_charge_permille: 120,
            fatigue_attenuation_permille: 300,
            thresholds: [180, 440, 720],
            hysteresis_permille: 40,
        };
        let policy_ref = ContentReference {
            package: df_types::RevisionLabel::new(Some("tempo")).unwrap(),
            entry: df_types::RevisionLabel::new(Some("adventure")).unwrap(),
        };
        let conditions = [
            // 0: action (combat_start interrupt)
            CueCondition {
                intensity_min: Some(660),
                recent: Some(RecentCondition {
                    kinds: vec!["combat_start".to_owned(), "danger".to_owned()],
                    within_ms: 300_000,
                }),
                ..CueCondition::default()
            },
            // 1: victory (victory interrupt)
            CueCondition {
                recent: Some(RecentCondition {
                    kinds: vec!["victory".to_owned()],
                    within_ms: 60_000,
                }),
                ..CueCondition::default()
            },
            // 2: tension
            CueCondition {
                intensity_min: Some(420),
                recent: Some(RecentCondition {
                    kinds: vec![
                        "tension".to_owned(),
                        "danger".to_owned(),
                        "combat_start".to_owned(),
                    ],
                    within_ms: 300_000,
                }),
                ..CueCondition::default()
            },
            // 3: mystery
            CueCondition {
                intensity_min: Some(220),
                recent: Some(RecentCondition {
                    kinds: vec!["mystery".to_owned()],
                    within_ms: 300_000,
                }),
                ..CueCondition::default()
            },
            // 4: tavern_calm (base)
            CueCondition::default(),
        ];
        let rules = CueRules {
            min_dwell_ms: 50_000,
            hold_margin_permille: 45,
        };
        let ready = [true; 5];
        let interrupts = [true, true, false, false, false];

        let mut run = TempoRun::new(adventure_policy, 35, 100, policy_ref, 0).unwrap();
        // Start in mystery at t = 1_000.
        run.impulse("mystery", 300, false, 360, 1_000).unwrap();
        let playing = Some(Playing {
            index: 3,
            since_ms: 1_000,
        });

        // 15s later: tension impulse wants tension, but 50s dwell holds mystery (no thrash).
        run.impulse("tension", 460, false, 520, 16_000).unwrap();
        let held_at_16s = decide(
            &conditions,
            4,
            rules,
            &run.moment(16_000),
            playing,
            &ready,
            &interrupts,
        );
        assert_eq!(held_at_16s.wanted, 2);
        assert_eq!(held_at_16s.choice, CueChoice::Hold { until_ms: 51_000 });

        // 35s later: another tension impulse is still held before the 50s dwell expires.
        run.impulse("tension", 460, false, 520, 36_000).unwrap();
        let held_at_36s = decide(
            &conditions,
            4,
            rules,
            &run.moment(36_000),
            playing,
            &ready,
            &interrupts,
        );
        assert_eq!(held_at_36s.wanted, 2);
        assert_eq!(held_at_36s.choice, CueChoice::Hold { until_ms: 51_000 });

        // At t = 51_000 (full 50s dwell elapsed), non-interrupting tension switches cleanly.
        run.advance(51_000, 520).unwrap();
        let switched_at_51s = decide(
            &conditions,
            4,
            rules,
            &run.moment(51_000),
            playing,
            &ready,
            &interrupts,
        );
        assert_eq!(switched_at_51s.wanted, 2);
        assert!(matches!(switched_at_51s.choice, CueChoice::Switch(_)));
        let playing = Some(Playing {
            index: 2,
            since_ms: 51_000,
        });

        // 5s into tension, combat_start interrupts immediately with zero dwell delay.
        run.impulse("combat_start", 850, false, 840, 56_000)
            .unwrap();
        let combat_now = decide(
            &conditions,
            4,
            rules,
            &run.moment(56_000),
            playing,
            &ready,
            &interrupts,
        );
        assert_eq!(combat_now.wanted, 0);
        assert!(matches!(combat_now.choice, CueChoice::Switch(_)));
        let playing = Some(Playing {
            index: 0,
            since_ms: 56_000,
        });

        // 5s into combat, victory also interrupts immediately with zero dwell delay.
        run.impulse("victory", -360, true, 140, 61_000).unwrap();
        let victory_now = decide(
            &conditions,
            4,
            rules,
            &run.moment(61_000),
            playing,
            &ready,
            &interrupts,
        );
        assert_eq!(victory_now.wanted, 1);
        assert!(matches!(victory_now.choice, CueChoice::Switch(_)));
    }
}
