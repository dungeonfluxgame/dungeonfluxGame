//! Deterministic Grounded-Wonder fallback world ("Marrowharbor of the Petrified Leviathan")
//! used for offline or fallback Free Roam starts.

use std::collections::BTreeSet;

use df_knowledge::memory::{
    Attitude, CharacterBackstoryProfile, EmotionalState, EmotionalTone, EntityCard, EntityId,
    EntityKind, EntityStatus, FactVisibility, VoiceProfile as MemoryVoiceProfile,
    WorldHistoryEntry,
};
use df_narrative::StoryGenre;
use df_narrative::engine::world_charter::Front;
use df_narrative::engine::{
    ArcHandoffBrief, ClockKind, DayPeriod as V2DayPeriod, Faction, FactionRelation,
    FactionRelationKind, ForgedSecret, ForgedWorldBlueprint, GrimPortent, NarrativeClock,
    NarrativeEngineConfig, NpcScheduleSlot,
};

use super::forge::{ForgedExitSpec, ForgedPlaceSpec, ForgedWorldOutput};
use super::state::HeroSnapshot;
use super::story_seed::entity_card_from_hero_snapshot;
use crate::narrative::StoryBrief;
use crate::world::atlas::{CompassDir, EdgeKind, PlaceKind, PlaceScale};

/// Generates a rich, non-generic Grounded-Wonder fantasy world deterministically for offline /
/// fallback Free Roam starts (retiring `"Lantern Crossroads"` with genuine wonder, 3 historical
/// eras, 3 factions, 2 Fronts, 6 NPCs with secrets/bonds/schedules, and 5 varied places).
#[must_use]
pub fn deterministic_grounded_wonder_world(
    brief: Option<StoryBrief<'_>>,
    heroes: &[HeroSnapshot],
    config: &NarrativeEngineConfig,
    sequel_handoff: Option<&ArcHandoffBrief>,
) -> ForgedWorldOutput {
    let cfg = config.clone().sanitized();
    let arc_suffix = sequel_handoff
        .map(|h| format!(" (Arc {})", h.next_arc_number))
        .unwrap_or_default();
    let region_name = brief
        .map(|b| b.setting.trim())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("medieval fantasy"))
        .map(|s| format!("Marrowharbor of {s}{arc_suffix}"))
        .unwrap_or_else(|| format!("Marrowharbor of the Petrified Leviathan{arc_suffix}"));
    let tone = brief
        .map(|b| b.tone.trim())
        .filter(|t| !t.is_empty())
        .unwrap_or("grounded wonder and maritime intrigue")
        .to_owned();

    let p_pier = "salt_rib_pier".to_owned();
    let p_taphouse = "blue_wick_taphouse".to_owned();
    let p_guildhall = "marrow_guildhall".to_owned();
    let p_belfry = "tide_bell_spire".to_owned();
    let p_cistern = "sunken_ribs_cistern".to_owned();

    let f_tappers = "faction:marrow_tappers".to_owned();
    let f_wardens = "faction:tide_bell_wardens".to_owned();
    let f_factors = "faction:salt_debt_factors".to_owned();

    let mut history = vec![
        WorldHistoryEntry {
            id: "history:leviathan_fall".to_owned(),
            era: "First Beaching".to_owned(),
            title: "The Fall of the Salt-Bone Leviathan".to_owned(),
            summary: "Three centuries ago a sea-titan died across the shoals; its calcified ribs formed a natural breakwater whose marrow still weeps pale-blue lantern oil.".to_owned(),
            years_ago: Some(310),
            affected_place_ids: vec![p_pier.clone(), p_cistern.clone()],
            affected_faction_ids: vec![f_tappers.clone()],
            lingering_effects: vec![
                "Lanterns fueled with marrow oil burn blue whenever salt-drowned spirits draw near.".to_owned(),
                "Marrow-tappers bear permanent indigo-stained knuckles from harvesting the ribs.".to_owned(),
            ],
            hooks_into_present: vec![
                "The deepest marrow vein beneath the cistern has started weeping black brine instead of blue oil.".to_owned(),
            ],
            visibility: FactVisibility::Public,
            salience: 5,
        },
        WorldHistoryEntry {
            id: "history:toll_mutiny".to_owned(),
            era: "Toll Mutiny".to_owned(),
            title: "The Night the Third Bell Cracked".to_owned(),
            summary: "Forty years ago harbor smugglers silenced the bronze Tide-Bell during a gale to run contraband past the wardens, drowning two pilot cutters.".to_owned(),
            years_ago: Some(42),
            affected_place_ids: vec![p_belfry.clone(), p_taphouse.clone()],
            affected_faction_ids: vec![f_wardens.clone(), f_factors.clone()],
            lingering_effects: vec![
                "The cracked bell rings half a beat flat at dusk, and sailors refuse to sail on its echo.".to_owned(),
            ],
            hooks_into_present: vec![
                "Someone has been forging Tide-Bell amnesty seals matching the mutiny era.".to_owned(),
            ],
            visibility: FactVisibility::Public,
            salience: 4,
        },
        WorldHistoryEntry {
            id: "history:winter_quarantine".to_owned(),
            era: "Recent Memory".to_owned(),
            title: "The Frost-Tide Quarantine".to_owned(),
            summary: "Two winters back the Salt-Debt Factors bought half the harbor's oil debts when ice sealed the bay, forcing small boatmen into indenture.".to_owned(),
            years_ago: Some(2),
            affected_place_ids: vec![p_guildhall.clone(), p_pier.clone()],
            affected_faction_ids: vec![f_factors.clone(), f_tappers.clone()],
            lingering_effects: vec![
                "Ferrymen and tappers owe steep copper tallies to Factor ledgers.".to_owned(),
            ],
            hooks_into_present: vec![
                "A missing Factor ledger could free twelve indebted pier families.".to_owned(),
            ],
            visibility: FactVisibility::Public,
            salience: 4,
        },
    ];
    history.truncate(usize::from(cfg.history_eras_count.max(2)));

    let mut factions = vec![
        Faction {
            id: f_tappers.clone(),
            name: "Marrow-Tappers Guild".to_owned(),
            desire: "Protect their monopoly over leviathan oil taps and keep the ribs unsealed."
                .to_owned(),
            method: "Night-shift crews, oil rationing, and quiet sabotage of rival drills."
                .to_owned(),
            leverage: "Every beacon in the harbor goes dark without guild oil.".to_owned(),
            aesthetic_tell: "Blue-stained knuckles and brass siphon flasks.".to_owned(),
            voice_pack: Some("harbor_guild".to_owned()),
            home_place_id: Some(p_guildhall.clone()),
            influence: 65,
            relations: vec![
                FactionRelation {
                    target_faction_id: f_wardens.clone(),
                    kind: FactionRelationKind::Dependent,
                    note: "Wardens need oil for fog beacons.".to_owned(),
                },
                FactionRelation {
                    target_faction_id: f_factors.clone(),
                    kind: FactionRelationKind::Rival,
                    note: "Factors are trying to buy out tap leases.".to_owned(),
                },
            ],
        },
        Faction {
            id: f_wardens.clone(),
            name: "Tide-Bell Wardens".to_owned(),
            desire:
                "Hold the outer breakwater and keep the drowned tide from flooding the lower piers."
                    .to_owned(),
            method: "Bell-tower watches, chain-booms, and strict harbor inspections.".to_owned(),
            leverage: "Command of the harbor chain and signal belfry.".to_owned(),
            aesthetic_tell: "Salt-crusted wool cloaks and bronze clapper pins.".to_owned(),
            voice_pack: Some("harbor_watch".to_owned()),
            home_place_id: Some(p_belfry.clone()),
            influence: 60,
            relations: vec![FactionRelation {
                target_faction_id: f_tappers.clone(),
                kind: FactionRelationKind::ColdWar,
                note: "Suspects the guild is hiding the cistern breach.".to_owned(),
            }],
        },
        Faction {
            id: f_factors.clone(),
            name: "Salt-Debt Factors".to_owned(),
            desire:
                "Seize the harbor charter by foreclosing on guild and warden debts before solstice."
                    .to_owned(),
            method: "Buying promissory tallies, hiring private bailiffs, and hoarding lamp oil."
                .to_owned(),
            leverage: "Coin vaults and binding harbor charters.".to_owned(),
            aesthetic_tell: "Wax-sealed tally rods and grey oiled-silk coats.".to_owned(),
            voice_pack: Some("merchant_factors".to_owned()),
            home_place_id: Some(p_taphouse.clone()),
            influence: 55,
            relations: vec![FactionRelation {
                target_faction_id: f_wardens.clone(),
                kind: FactionRelationKind::SecretlyInfiltrated,
                note: "A junior belfry clerk feeds shipping manifests to the Factors.".to_owned(),
            }],
        },
    ];
    factions.truncate(usize::from(cfg.factions_count));
    let kept_factions: BTreeSet<String> = factions.iter().map(|f| f.id.clone()).collect();
    for faction in &mut factions {
        faction
            .relations
            .retain(|rel| kept_factions.contains(&rel.target_faction_id));
    }

    let mut fronts = vec![
        Front {
            id: "front:black_brine_rising".to_owned(),
            name: "The Black Brine Rising".to_owned(),
            faction_id: f_tappers.clone(),
            urgency: 0,
            portents: vec![
                GrimPortent {
                    stage: 1,
                    sign: "Pier lanterns gutter blue-black as cold brine seeps through the lower rib arches.".to_owned(),
                    place_id: Some(p_pier.clone()),
                    fired: false,
                },
                GrimPortent {
                    stage: 2,
                    sign: "Two marrow-tappers return from the cistern trembling with frostbitten hands and empty flasks.".to_owned(),
                    place_id: Some(p_guildhall.clone()),
                    fired: false,
                },
                GrimPortent {
                    stage: 3,
                    sign: "The Tide-Bell tolls by itself at slack water while salt-fog swallows the outer chain.".to_owned(),
                    place_id: Some(p_belfry.clone()),
                    fired: false,
                },
                GrimPortent {
                    stage: 4,
                    sign: "The petrified ribcage fractures beneath the cistern, flooding the harbor with awakened tide-wraiths.".to_owned(),
                    place_id: Some(p_cistern.clone()),
                    fired: false,
                },
            ],
            impending_doom: "The sunken cistern ruptures and drowns Marrowharbor in cursed black brine.".to_owned(),
            active: true,
            resolved_note: None,
        },
        Front {
            id: "front:harbor_foreclosure".to_owned(),
            name: "The Solstice Foreclosure".to_owned(),
            faction_id: if kept_factions.contains(&f_factors) {
                f_factors.clone()
            } else {
                f_wardens.clone()
            },
            urgency: 0,
            portents: vec![
                GrimPortent {
                    stage: 1,
                    sign: "Bailiffs nail red wax foreclosure notices to three ferry skiffs along Salt-Rib Pier.".to_owned(),
                    place_id: Some(p_pier.clone()),
                    fired: false,
                },
                GrimPortent {
                    stage: 2,
                    sign: "Lamp-oil rations double in price at the Blue-Wick Taphouse, sparking dockside brawls.".to_owned(),
                    place_id: Some(p_taphouse.clone()),
                    fired: false,
                },
                GrimPortent {
                    stage: 3,
                    sign: "Armed factor barges blockade the inner harbor chain and arrest dissenting guild masters.".to_owned(),
                    place_id: Some(p_guildhall.clone()),
                    fired: false,
                },
                GrimPortent {
                    stage: 4,
                    sign: "The Factors seize the harbor charter and lock the breakwater gates against all debtors.".to_owned(),
                    place_id: Some(p_belfry.clone()),
                    fired: false,
                },
            ],
            impending_doom: "Marrowharbor falls under ruthless private debt-rule.".to_owned(),
            active: true,
            resolved_note: None,
        },
    ];
    fronts.truncate(usize::from(cfg.fronts_count));

    let clocks = vec![
        NarrativeClock {
            id: "clock:cistern_pressure".to_owned(),
            name: "Cistern Brine Pressure".to_owned(),
            kind: ClockKind::Danger,
            segments: 6,
            filled: 0,
            on_fill_consequence:
                "The sealed cistern grate bursts, spilling black brine into the pier.".to_owned(),
            place_id: Some(p_cistern.clone()),
            linked_front_id: Some("front:black_brine_rising".to_owned()),
            completed: false,
        },
        NarrativeClock {
            id: "clock:harbor_trust".to_owned(),
            name: "Harborfolk Trust".to_owned(),
            kind: ClockKind::Progress,
            segments: 4,
            filled: 0,
            on_fill_consequence:
                "The pier guilds rally openly behind the party with boats, oil, and testimony."
                    .to_owned(),
            place_id: Some(p_pier.clone()),
            linked_front_id: None,
            completed: false,
        },
    ];

    let npc_orrin = "npc:orrin_pike".to_owned();
    let npc_mira = "npc:mira_glass".to_owned();
    let npc_corvus = "npc:corvus_hale".to_owned();
    let npc_tamsin = "npc:tamsin_reed".to_owned();
    let npc_bren = "npc:bren_salt".to_owned();
    let npc_vesper = "npc:vesper_kane".to_owned();

    let factor_or_warden = if kept_factions.contains(&f_factors) {
        f_factors.clone()
    } else {
        f_wardens.clone()
    };

    let mut cast = vec![
        EntityCard {
            id: npc_orrin.clone(),
            kind: EntityKind::Npc,
            display_name: "Orrin Pike".to_owned(),
            aliases: vec!["Ferryman Orrin".to_owned()],
            status: EntityStatus::Alive,
            location_id: Some(p_pier.clone()),
            faction_id: Some(f_tappers.clone()),
            summary: "Weathered harbor ferryman with a missing left thumb".to_owned(),
            look: Some("Stocky older man in salt-stiff oilskin, copper lantern hooked on his pole, blue-stained knuckles".to_owned()),
            visual_condition: None,
            voice: Some(MemoryVoiceProfile {
                rhythm: "unhurried nautical drawl".to_owned(),
                diction: "plain dockside idioms".to_owned(),
                verbal_tics: vec!["tide waits for no purse".to_owned()],
                voice_pack: Some("harbor_guild".to_owned()),
                voice_gender: Some("male".to_owned()),
                voice_age: Some("elder".to_owned()),
            }),
            motivations: vec!["Pay off his skiff tally before solstice".to_owned()],
            flaws_or_sore_spots: vec!["Deep resentment of the Salt-Debt Factors".to_owned()],
            backstory: Some("Survived the Night the Third Bell Cracked as a cabin boy and has ferried marrow crews ever since.".to_owned()),
            backstory_profile: Some(CharacterBackstoryProfile {
                formative_wound_or_loss: "Watched two pilot cutters go down in the Toll Mutiny and lost his left thumb hauling a drowning deckhand onto the skiff.".to_owned(),
                core_drive_or_pride: "Forty winters of never losing a passenger to the rib-channel, even when the lamps gutter.".to_owned(),
                emotional_triggers: vec![
                    "Debt bailiffs seizing a working boat".to_owned(),
                    "Anyone mocking the cracked Third Bell or the drowned pilots".to_owned(),
                ],
                coping_style: "Dry gallows humor and stubborn silence until someone shows honest grit.".to_owned(),
                speech_cadence: "Unhurried nautical drawl, clipped pauses before hard truths, low gravel sighs.".to_owned(),
                baseline_mood: EmotionalTone::Weary,
            }),
            emotional_state: EmotionalState::from_baseline(EmotionalTone::Weary),
            attitude: Attitude::Warm,
            rapport: 10,
            created_turn: 0,
            updated_turn: 0,
        },
        EntityCard {
            id: npc_mira.clone(),
            kind: EntityKind::Npc,
            display_name: "Mira Glass".to_owned(),
            aliases: vec!["Keeper Mira".to_owned()],
            status: EntityStatus::Alive,
            location_id: Some(p_taphouse.clone()),
            faction_id: Some(f_tappers.clone()),
            summary: "Sharp-eyed proprietor of the Blue-Wick Taphouse".to_owned(),
            look: Some("Tall woman with braided silver-streaked hair, leather apron smelling of cloves and lamp oil".to_owned()),
            visual_condition: None,
            voice: Some(MemoryVoiceProfile {
                rhythm: "crisp and dry".to_owned(),
                diction: "practical tavern keeper".to_owned(),
                verbal_tics: vec!["keep your coins dry".to_owned()],
                voice_pack: Some("harbor_guild".to_owned()),
                voice_gender: Some("female".to_owned()),
                voice_age: Some("adult".to_owned()),
            }),
            motivations: vec!["Keep her taphouse neutral ground for all harbor crews".to_owned()],
            flaws_or_sore_spots: vec!["Hides a sister's debt tally behind the hearth".to_owned()],
            backstory: Some("Former oil-assayer who bought the taphouse after losing her assaying license during the quarantine.".to_owned()),
            backstory_profile: Some(CharacterBackstoryProfile {
                formative_wound_or_loss: "Lost her guild assaying seal when she refused to falsify watered marrow-oil grades during the Frost-Tide Quarantine.".to_owned(),
                core_drive_or_pride: "Keeping the Blue-Wick a warm, honest hearth where dock crews can speak without Factor spies listening.".to_owned(),
                emotional_triggers: vec![
                    "Threats against her indebted younger sister".to_owned(),
                    "Arrogant outsiders talking down to harborfolk".to_owned(),
                ],
                coping_style: "Crisp hospitality masking fierce protectiveness; pours hot cider while sizing up every motive.".to_owned(),
                speech_cadence: "Crisp, welcoming lilt that snaps razor-dry when someone crosses a line.".to_owned(),
                baseline_mood: EmotionalTone::Warm,
            }),
            emotional_state: EmotionalState::from_baseline(EmotionalTone::Warm),
            attitude: Attitude::Neutral,
            rapport: 0,
            created_turn: 0,
            updated_turn: 0,
        },
        EntityCard {
            id: npc_corvus.clone(),
            kind: EntityKind::Npc,
            display_name: "Warden Corvus Hale".to_owned(),
            aliases: vec!["Corvus".to_owned()],
            status: EntityStatus::Alive,
            location_id: Some(p_belfry.clone()),
            faction_id: Some(f_wardens.clone()),
            summary: "Commander of the Tide-Bell Spire watch".to_owned(),
            look: Some("Lean stern man in storm-grey cloak with a bronze clapper clasp and wind-chapped jaw".to_owned()),
            visual_condition: None,
            voice: Some(MemoryVoiceProfile {
                rhythm: "clipped military cadence".to_owned(),
                diction: "formal harbor regulations".to_owned(),
                verbal_tics: Vec::new(),
                voice_pack: Some("harbor_watch".to_owned()),
                voice_gender: Some("male".to_owned()),
                voice_age: Some("adult".to_owned()),
            }),
            motivations: vec!["Prevent another harbor drowning at any cost".to_owned()],
            flaws_or_sore_spots: vec!["Stubborn pride over the cracked Third Bell".to_owned()],
            backstory: Some("His grandfather captained one of the pilot cutters lost during the Toll Mutiny.".to_owned()),
            backstory_profile: Some(CharacterBackstoryProfile {
                formative_wound_or_loss: "Grew up hearing the flat ring of the cracked Third Bell that cost his grandfather's cutter its bearings.".to_owned(),
                core_drive_or_pride: "Unyielding vigilance over the harbor chain so no bell-watch ever fails on his shift.".to_owned(),
                emotional_triggers: vec![
                    "Suggestions of treason or leaks inside his own watch".to_owned(),
                    "Smugglers or Factors bending harbor safety rules for profit".to_owned(),
                ],
                coping_style: "Armors himself in rigid regulation and cold distance rather than admit fear.".to_owned(),
                speech_cadence: "Clipped, low command cadence with taut pauses when suspicious.".to_owned(),
                baseline_mood: EmotionalTone::Guarded,
            }),
            emotional_state: EmotionalState::from_baseline(EmotionalTone::Guarded),
            attitude: Attitude::Guarded,
            rapport: -5,
            created_turn: 0,
            updated_turn: 0,
        },
        EntityCard {
            id: npc_tamsin.clone(),
            kind: EntityKind::Npc,
            display_name: "Tamsin Reed".to_owned(),
            aliases: vec!["Master Tapper Tamsin".to_owned()],
            status: EntityStatus::Alive,
            location_id: Some(p_guildhall.clone()),
            faction_id: Some(f_tappers.clone()),
            summary: "Chief engineer of the Marrow-Tappers Guild".to_owned(),
            look: Some("Compact wiry woman in scorched canvas coveralls with brass pressure gauges strapped to her forearm".to_owned()),
            visual_condition: None,
            voice: Some(MemoryVoiceProfile {
                rhythm: "fast and restless".to_owned(),
                diction: "technical valve and siphon terms".to_owned(),
                verbal_tics: Vec::new(),
                voice_pack: Some("harbor_guild".to_owned()),
                voice_gender: Some("female".to_owned()),
                voice_age: Some("adult".to_owned()),
            }),
            motivations: vec!["Seal the black-brine fissure before anyone finds out the guild drilled too deep".to_owned()],
            flaws_or_sore_spots: vec!["Panics when questioned about Cistern Valve Four".to_owned()],
            backstory: Some("Designed the deep-rib siphon that doubled oil yields during the Frost-Tide Quarantine.".to_owned()),
            backstory_profile: Some(CharacterBackstoryProfile {
                formative_wound_or_loss: "Drilled too deep into the leviathan's marrow heart to save the harbor from freezing, unleashing the black brine she now cannot stop.".to_owned(),
                core_drive_or_pride: "Brilliance as the guild's finest siphon-wright and fierce loyalty to the crews counting on her lamps.".to_owned(),
                emotional_triggers: vec![
                    "Any direct question about Cistern Valve Four or frostbitten tappers".to_owned(),
                    "Being accused of reckless ambition rather than desperate survival".to_owned(),
                ],
                coping_style: "Talks fast in technical jargon and busies her hands with gauges whenever guilt presses close.".to_owned(),
                speech_cadence: "Quick, breathless bursts punctuated by hesitant stops and sharp self-corrections.".to_owned(),
                baseline_mood: EmotionalTone::Conflicted,
            }),
            emotional_state: EmotionalState::from_baseline(EmotionalTone::Conflicted),
            attitude: Attitude::Guarded,
            rapport: -5,
            created_turn: 0,
            updated_turn: 0,
        },
        EntityCard {
            id: npc_bren.clone(),
            kind: EntityKind::Npc,
            display_name: "Bren Salt".to_owned(),
            aliases: vec!["Clerk Bren".to_owned()],
            status: EntityStatus::Alive,
            location_id: Some(p_belfry.clone()),
            faction_id: Some(f_wardens.clone()),
            summary: "Nervous junior clerk keeping the Tide-Bell shipping ledger".to_owned(),
            look: Some("Young man with ink-smudged cuffs, round spectacles, and constantly darting eyes".to_owned()),
            visual_condition: None,
            voice: Some(MemoryVoiceProfile {
                rhythm: "halting and apologetic".to_owned(),
                diction: "bookkeeping jargon".to_owned(),
                verbal_tics: Vec::new(),
                voice_pack: Some("harbor_watch".to_owned()),
                voice_gender: Some("male".to_owned()),
                voice_age: Some("adult".to_owned()),
            }),
            motivations: vec!["Buy back his brother's indenture without Corvus discovering his leak".to_owned()],
            flaws_or_sore_spots: vec!["Flushes red whenever shipping manifests are mentioned".to_owned()],
            backstory: Some("Recruited into the belfry two years ago right after the Factors bought his family's fishing debt.".to_owned()),
            backstory_profile: Some(CharacterBackstoryProfile {
                formative_wound_or_loss: "Watched his elder brother hauled onto a Factor debt-barge and signed a secret informant pact to buy him free.".to_owned(),
                core_drive_or_pride: "Desperate devotion to his family even while shame eats at his conscience.".to_owned(),
                emotional_triggers: vec![
                    "Unexpected audits of the Tide-Bell shipping manifests".to_owned(),
                    "Hearing Factor Vesper Kane's name or Warden Corvus's footsteps".to_owned(),
                ],
                coping_style: "Over-apologizes, fumbles with ledger pages, and blurs details when cornered.".to_owned(),
                speech_cadence: "Halting, hurried stammer with nervous throat-clearing and hushed asides.".to_owned(),
                baseline_mood: EmotionalTone::Anxious,
            }),
            emotional_state: EmotionalState::from_baseline(EmotionalTone::Anxious),
            attitude: Attitude::Neutral,
            rapport: 0,
            created_turn: 0,
            updated_turn: 0,
        },
        EntityCard {
            id: npc_vesper.clone(),
            kind: EntityKind::Npc,
            display_name: "Factor Vesper Kane".to_owned(),
            aliases: vec!["Vesper".to_owned()],
            status: EntityStatus::Alive,
            location_id: Some(p_taphouse.clone()),
            faction_id: Some(factor_or_warden),
            summary: "Smooth-tongued envoy of the Salt-Debt Factors".to_owned(),
            look: Some("Immaculately groomed figure in grey oiled silk, silver tally-rod tucked in a velvet sash".to_owned()),
            visual_condition: None,
            voice: Some(MemoryVoiceProfile {
                rhythm: "measured and velvet-smooth".to_owned(),
                diction: "legalistic contracts and wagers".to_owned(),
                verbal_tics: vec!["everything has a ledger price".to_owned()],
                voice_pack: Some("merchant_factors".to_owned()),
                voice_gender: Some("neutral".to_owned()),
                voice_age: Some("adult".to_owned()),
            }),
            motivations: vec!["Force the guild and wardens to sign over harbor rights before solstice".to_owned()],
            flaws_or_sore_spots: vec!["Underestimates people who care more for loyalty than silver".to_owned()],
            backstory: Some("Rose from inland counting-houses to orchestrate the Frost-Tide debt buyout.".to_owned()),
            backstory_profile: Some(CharacterBackstoryProfile {
                formative_wound_or_loss: "Watched their parents' coastal trading house ruined by sentimental partners who forgave bad debts.".to_owned(),
                core_drive_or_pride: "Proving that cold arithmetic and iron contracts outlast every harbor oath.".to_owned(),
                emotional_triggers: vec![
                    "Being called a parasite or reminded of inland counting-house snubs".to_owned(),
                    "Debtors refusing an objectively generous buyout out of sheer stubbornness".to_owned(),
                ],
                coping_style: "Silky sarcasm and smiling condescension that sharpens to cold venom when thwarted.".to_owned(),
                speech_cadence: "Velvet-smooth, unhurried syllables dripping with dry amusement and disdain.".to_owned(),
                baseline_mood: EmotionalTone::Bitter,
            }),
            emotional_state: EmotionalState::from_baseline(EmotionalTone::Bitter),
            attitude: Attitude::Guarded,
            rapport: -10,
            created_turn: 0,
            updated_turn: 0,
        },
    ];
    for hero in heroes {
        cast.push(entity_card_from_hero_snapshot(hero, &p_pier));
    }

    let secrets = vec![
        ForgedSecret {
            id: "secret:tamsin_valve_four".to_owned(),
            subject_id: npc_tamsin.clone(),
            text: "Tamsin Reed illegally drilled Valve Four into the leviathan's marrow heart, waking the black brine.".to_owned(),
            known_by: vec![npc_tamsin.clone()],
            reveal_conditions: "Confronted with black-brine samples from the cistern or pressed after earning her trust".to_owned(),
            place_id: Some(p_cistern.clone()),
            salience: 5,
        },
        ForgedSecret {
            id: "secret:bren_manifest_leak".to_owned(),
            subject_id: npc_bren.clone(),
            text: "Bren Salt secretly copies Tide-Bell shipping manifests for Factor Vesper Kane to pay his brother's debt.".to_owned(),
            known_by: vec![npc_bren.clone(), npc_vesper.clone()],
            reveal_conditions: "Shown a forged amnesty seal or promised protection from the Factors".to_owned(),
            place_id: Some(p_belfry.clone()),
            salience: 5,
        },
    ];

    let bonds = vec![
        df_narrative::CharacterBond {
            from: npc_orrin.clone(),
            to: npc_mira.clone(),
            kind: "old_allies".to_owned(),
            history: "Mira hid Orrin's skiff papers during the Frost-Tide Quarantine.".to_owned(),
            public: true,
        },
        df_narrative::CharacterBond {
            from: npc_bren.clone(),
            to: npc_vesper.clone(),
            kind: "blackmailed_informant".to_owned(),
            history: "Vesper holds Bren's brother's debt tally as leverage over the belfry."
                .to_owned(),
            public: false,
        },
    ];

    let schedules = vec![
        NpcScheduleSlot {
            npc_id: npc_orrin.clone(),
            period: V2DayPeriod::Morning,
            place_id: p_pier.clone(),
            activity: "Poling the harbor ferry skiff".to_owned(),
        },
        NpcScheduleSlot {
            npc_id: npc_orrin.clone(),
            period: V2DayPeriod::Evening,
            place_id: p_taphouse.clone(),
            activity: "Warming his hands over spiced cider at the Blue-Wick".to_owned(),
        },
        NpcScheduleSlot {
            npc_id: npc_tamsin.clone(),
            period: V2DayPeriod::Afternoon,
            place_id: p_cistern.clone(),
            activity: "Inspecting Valve Four's brass pressure seals".to_owned(),
        },
        NpcScheduleSlot {
            npc_id: npc_tamsin.clone(),
            period: V2DayPeriod::Morning,
            place_id: p_guildhall.clone(),
            activity: "Allocating blue-oil rations".to_owned(),
        },
        NpcScheduleSlot {
            npc_id: npc_vesper.clone(),
            period: V2DayPeriod::Afternoon,
            place_id: p_pier.clone(),
            activity: "Auditing ferry skiff tallies on the pier".to_owned(),
        },
    ];

    let places = vec![
        ForgedPlaceSpec {
            id: p_pier.clone(),
            name: "Salt-Rib Pier".to_owned(),
            kind: PlaceKind::Street,
            scale: PlaceScale::Site,
            summary: "Timber jetties lashed beneath pale-blue marrow lanterns hanging from forty-foot petrified leviathan ribs.".to_owned(),
            hooks: vec![
                "Ferryman Orrin's lantern flickers strangely whenever the tide turns.".to_owned(),
            ],
            battle_level: Some("58d333ae".to_owned()),
            exits: vec![
                ForgedExitSpec {
                    to: p_taphouse.clone(),
                    label: "Lantern-lit steps to the Blue-Wick Taphouse".to_owned(),
                    kind: EdgeKind::Door,
                    compass: Some(CompassDir::N),
                    travel_minutes: 5,
                    bidirectional: true,
                    lock_reason: None,
                },
                ForgedExitSpec {
                    to: p_guildhall.clone(),
                    label: "Oil-slick causeway to the Marrow Guildhall".to_owned(),
                    kind: EdgeKind::Road,
                    compass: Some(CompassDir::E),
                    travel_minutes: 15,
                    bidirectional: true,
                    lock_reason: None,
                },
                ForgedExitSpec {
                    to: p_belfry.clone(),
                    label: "Breakwater stair up to the Tide-Bell Spire".to_owned(),
                    kind: EdgeKind::Stairs,
                    compass: Some(CompassDir::W),
                    travel_minutes: 20,
                    bidirectional: true,
                    lock_reason: None,
                },
            ],
        },
        ForgedPlaceSpec {
            id: p_taphouse.clone(),
            name: "The Blue-Wick Taphouse".to_owned(),
            kind: PlaceKind::Tavern,
            scale: PlaceScale::Room,
            summary: "Low-beamed harbor inn lit by glass-hooded marrow lamps, smelling of clove stew, wet wool, and tally wax.".to_owned(),
            hooks: vec!["Factor Vesper Kane holds court in the corner booth.".to_owned()],
            battle_level: Some("58d333ae".to_owned()),
            exits: vec![ForgedExitSpec {
                to: p_pier.clone(),
                label: "Back out onto Salt-Rib Pier".to_owned(),
                kind: EdgeKind::Door,
                compass: Some(CompassDir::S),
                travel_minutes: 5,
                bidirectional: true,
                lock_reason: None,
            }],
        },
        ForgedPlaceSpec {
            id: p_guildhall.clone(),
            name: "Marrow-Tappers Guildhall".to_owned(),
            kind: PlaceKind::Market,
            scale: PlaceScale::Site,
            summary: "Brass-piped refinery built inside the leviathan's shoulder arch, humming with hand-pumped oil siphons.".to_owned(),
            hooks: vec!["Siphon gauges shiver whenever black brine pulses below.".to_owned()],
            battle_level: Some("34eb266d".to_owned()),
            exits: vec![
                ForgedExitSpec {
                    to: p_pier.clone(),
                    label: "Causeway back to Salt-Rib Pier".to_owned(),
                    kind: EdgeKind::Road,
                    compass: Some(CompassDir::W),
                    travel_minutes: 15,
                    bidirectional: true,
                    lock_reason: None,
                },
                ForgedExitSpec {
                    to: p_cistern.clone(),
                    label: "Iron service hatch down to the Sunken Ribs Cistern".to_owned(),
                    kind: EdgeKind::Stairs,
                    compass: Some(CompassDir::Down),
                    travel_minutes: 10,
                    bidirectional: true,
                    lock_reason: None,
                },
            ],
        },
        ForgedPlaceSpec {
            id: p_belfry.clone(),
            name: "Tide-Bell Spire".to_owned(),
            kind: PlaceKind::Landmark,
            scale: PlaceScale::Site,
            summary: "Wind-scoured stone watchtower housing three bronze tide bells, one scarred with an old mutiny crack.".to_owned(),
            hooks: vec!["Clerk Bren guards the shipping ledger nervously.".to_owned()],
            battle_level: Some("34eb266d".to_owned()),
            exits: vec![ForgedExitSpec {
                to: p_pier.clone(),
                label: "Breakwater stair down to Salt-Rib Pier".to_owned(),
                kind: EdgeKind::Stairs,
                compass: Some(CompassDir::E),
                travel_minutes: 20,
                bidirectional: true,
                lock_reason: None,
            }],
        },
        ForgedPlaceSpec {
            id: p_cistern.clone(),
            name: "Sunken Ribs Cistern".to_owned(),
            kind: PlaceKind::Dungeon,
            scale: PlaceScale::Site,
            summary: "Echoing tidal vault beneath the petrified spine where Valve Four hisses above dark, phosphorescent pools.".to_owned(),
            hooks: vec!["Black brine beads along the brass bolts of Valve Four.".to_owned()],
            battle_level: Some("34eb266d".to_owned()),
            exits: vec![ForgedExitSpec {
                to: p_guildhall.clone(),
                label: "Iron ladder up to the Marrow-Tappers Guildhall".to_owned(),
                kind: EdgeKind::Stairs,
                compass: Some(CompassDir::Up),
                travel_minutes: 10,
                bidirectional: true,
                lock_reason: None,
            }],
        },
    ];

    let place_ids: Vec<EntityId> = places.iter().map(|p| p.id.clone()).collect();
    let charter = df_narrative::engine::WorldCharter {
        region_name: region_name.clone(),
        genre: StoryGenre::Mystery,
        tone,
        unmistakable_wonder: "A harbor built inside the calcified ribcage of a petrified sea-leviathan whose fossil marrow weeps pale-blue lantern oil.".to_owned(),
        mundane_consequences: vec![
            "Marrow-tappers have permanently indigo-stained knuckles and control every beacon in the bay.".to_owned(),
            "Ferry passage costs 3 silver across the rib-channel, paid in notched copper tallies.".to_owned(),
        ],
        active_tension: "Black brine is poisoning the marrow veins right as the Salt-Debt Factors move to foreclose on the harbor.".to_owned(),
        cultural_norms: vec![
            "Never extinguish a blue-flame lantern on a pier before slack tide.".to_owned(),
        ],
        world_rules: vec![
            "Marrow-oil flame turns icy blue in the presence of salt-drowned spirits.".to_owned(),
        ],
        history,
        starting_weather: "salt mist and gull-calls".to_owned(),
        starting_hour: 8,
        starting_minute: 0,
    };

    let blueprint = ForgedWorldBlueprint {
        charter,
        factions,
        fronts,
        clocks,
        cast,
        secrets,
        bonds,
        schedules,
        encounters: Vec::new(),
        surprises: Vec::new(),
        closing_questions: vec![
            "Who caused the black brine breach beneath the ribs, and can it be sealed?".to_owned(),
            "Will Marrowharbor stay free of the Salt-Debt Factors' foreclosure?".to_owned(),
        ],
        place_ids,
    };

    ForgedWorldOutput {
        blueprint,
        region_id: "marrowharbor".to_owned(),
        region_look: "Pale-blue marrow lanterns strung along soaring calcified leviathan ribs arching over timber piers, brass oil siphons, and a stone bell-spire in salt mist.".to_owned(),
        opening_place_id: p_pier,
        opening_narration: format!(
            "Pale-blue marrow lanterns sway beneath the towering calcified ribs of {region_name} as salt mist drifts across Salt-Rib Pier. Ferryman Orrin Pike coils his line beside a freshly nailed foreclosure notice while the cracked bronze bell atop Tide-Bell Spire hums a low, uneasy note across the water."
        ),
        places,
    }
}
