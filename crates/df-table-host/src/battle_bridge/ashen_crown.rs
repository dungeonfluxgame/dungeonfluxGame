//! Narrative Engine v2 story and 5-wave encounter definition for
//! *The Crucible of the Ashen Crown*.

use df_content::persona::backfill::{Latitude, NarrativeGuidance};
use df_narrative::{
    CharacterBackstory, CharacterBond, EncounterKind, GauntletWave, PlotSteeringState,
    StoryEncounter, StoryGenre, StorySurprise, SurpriseKind,
};

use crate::persona::story::{Story, StoryBeat, StoryCharacter, StoryScene};

/// Builds the full Narrative Engine v2 story and 5 escalating brutal high-level waves for
/// *The Crucible of the Ashen Crown* (Level 20 Champions vs CR 5–21 villains).
pub fn ashen_crown_gauntlet() -> (Story, Vec<GauntletWave>) {
    let scene = |id: &str, place: &str, dressing: &[&str], danger: &str, music: &str| StoryScene {
        id: id.to_owned(),
        place: place.to_owned(),
        dressing: dressing.iter().map(|s| (*s).to_owned()).collect(),
        danger: danger.to_owned(),
        music: music.to_owned(),
    };
    let beat = |id: &str, sc: &str, happens: &str, turns_on: &str| StoryBeat {
        id: id.to_owned(),
        scene: sc.to_owned(),
        happens: happens.to_owned(),
        turns_on: turns_on.to_owned(),
        leads: String::new(),
        moves: Vec::new(),
        exhibits: Vec::new(),
    };
    let hero_char = |id: &str,
                     name: &str,
                     role: &str,
                     history: &str,
                     interests: &[&str],
                     values: &[&str],
                     sore_spots: &[&str]| StoryCharacter {
        id: id.to_owned(),
        name: name.to_owned(),
        new: false,
        part: "player".to_owned(),
        role: role.to_owned(),
        look: String::new(),
        guidance: NarrativeGuidance {
            arc: Some("The Crucible of the Ashen Crown".to_owned()),
            phase: Some("gauntlet".to_owned()),
            beat: Some("hold the line".to_owned()),
            hooks: vec!["Shatter the Ashen Crown before the sovereign rises.".to_owned()],
            threads: vec!["ashen_crown".to_owned()],
            must_establish: vec![format!("{name} is a Level 20 champion of the vanguard.")],
            must_avoid: Vec::new(),
            tone: Some("heroic, fierce, tactical".to_owned()),
            latitude: Latitude::Guided,
            note: None,
        },
        backstory: CharacterBackstory {
            history: history.to_owned(),
            interests: interests.iter().map(|s| (*s).to_owned()).collect(),
            values: values.iter().map(|s| (*s).to_owned()).collect(),
            sore_spots: sore_spots.iter().map(|s| (*s).to_owned()).collect(),
        },
        secrets: Vec::new(),
    };
    let boss_char = |id: &str, name: &str, part: &str, role: &str, history: &str| StoryCharacter {
        id: id.to_owned(),
        name: name.to_owned(),
        new: true,
        part: part.to_owned(),
        role: role.to_owned(),
        look: String::new(),
        guidance: NarrativeGuidance {
            arc: Some("The Crucible of the Ashen Crown".to_owned()),
            phase: Some("gauntlet".to_owned()),
            beat: Some("break the vanguard".to_owned()),
            hooks: vec!["Defend the Ashen Crown at any cost.".to_owned()],
            threads: vec!["ashen_crown".to_owned()],
            must_establish: vec![format!("{name} serves the Ashen Sovereign.")],
            must_avoid: Vec::new(),
            tone: Some("menacing, calculating, ruthless".to_owned()),
            latitude: Latitude::Guided,
            note: None,
        },
        backstory: CharacterBackstory {
            history: history.to_owned(),
            interests: vec!["tactical domination".to_owned()],
            values: vec!["the Ashen Sovereign's dominion".to_owned()],
            sore_spots: vec!["underestimating mortal steel".to_owned()],
        },
        secrets: Vec::new(),
    };

    let story = Story {
        genre: StoryGenre::Quest,
        title: "The Crucible of the Ashen Crown".to_owned(),
        hook: "Five sealed wards of the Ashen Cathedral stand between four Level 20 champions \
               and the demon sovereign Ignis-Vorn."
            .to_owned(),
        truth:
            "Ignis-Vorn lured the realm's four greatest champions into the cathedral to harvest \
                their souls in five escalating trials."
                .to_owned(),
        culprit: "ignis_vorn".to_owned(),
        motive: "Breaking four Level 20 heroes fuels the Ashen Crown's final ascension.".to_owned(),
        closing_questions: vec![
            "whether the four champions broke the Ashen Crown or fell in the crucible".to_owned(),
            "which tactical combos turned the tide against the cathedral's bosses".to_owned(),
            "what price the vanguard paid to silence Ignis-Vorn and Vorathax".to_owned(),
        ],
        scenes: vec![
            scene(
                "velvet_nave",
                "The Velvet Nave",
                &[
                    "shattered stained glass",
                    "crimson hanging banners",
                    "rafter walkways",
                ],
                "Poisoned crossbow volleys and barbed devils closing from the flanks.",
                "Tense low strings with sharp percussion strikes.",
            ),
            scene(
                "blood_choir",
                "The Blood Choir",
                &[
                    "obsidian organ pipes",
                    "overflowing silver chalices",
                    "crypt grates",
                ],
                "Lord Cassian's vampiric ambush and necrotic drain.",
                "Haunting pipe organ building into frantic cello ostinato.",
            ),
            scene(
                "storm_cloister",
                "The Storm Cloister",
                &[
                    "acid-pitted pillars",
                    "crackling lightning rods",
                    "flooded flagstones",
                ],
                "Acid breath, lightning lines, and howling whirlwinds.",
                "Thunderous brass swells over pounding war drums.",
            ),
            scene(
                "arcane_sanctum",
                "The Arcane Sanctum",
                &[
                    "anti-magic ward circles",
                    "frozen reliquaries",
                    "floating mirrors",
                ],
                "Rakshasa spell immunity paired with draconic frost and vampiric steel.",
                "Crystalline chimes clashing with dark brass dissonance.",
            ),
            scene(
                "ashen_throne",
                "The Ashen Throne",
                &[
                    "molten brazier pits",
                    "cracked obsidian dais",
                    "the floating Ashen Crown",
                ],
                "Ignis-Vorn's fire aura and Vorathax's ancient acid breath.",
                "Apocalyptic full choir, roaring brass, and relentless anvil strikes.",
            ),
        ],
        characters: vec![
            hero_char(
                "ser_veyra",
                "Ser Veyra",
                "Level 20 Oath of Devotion Paladin",
                "Sworn shield of the Dawn Citadel who broke the Siege of Redspire.",
                &["forging sun-blessed blades", "tactical cavalry drills"],
                &["never abandoning a fallen comrade", "radiant justice"],
                &["the oathbreaker brother she could not save"],
            ),
            hero_char(
                "master_kuro",
                "Master Kuro",
                "Level 20 Way of the Open Hand Monk",
                "Grandmaster of the Silent Peak who shatters spells with bare palms.",
                &["calligraphy", "tea ceremonies before battle"],
                &["precision over brute force", "discipline under fire"],
                &["impatience with boastful mages"],
            ),
            hero_char(
                "archmage_orion",
                "Archmage Orion",
                "Level 20 Evocation Wizard",
                "High Evoker of the Starspire who bends fireballs around his own allies.",
                &["celestial cartography", "collecting rare spell inks"],
                &["mastery of the weave", "out-thinking arcane rivals"],
                &["creatures immune to his finest spells"],
            ),
            hero_char(
                "high_priestess_lyra",
                "High Priestess Lyra",
                "Level 20 Life Domain Cleric",
                "Keeper of the Silver Flame who has pulled legends back from death's door.",
                &["ancient hymns", "herbal medicine"],
                &["preserving life at any cost", "unwavering hope"],
                &["watching allies charge out of healing range"],
            ),
            boss_char(
                "lord_cassian",
                "Lord Cassian",
                "rival",
                "CR 13 Vampire Commander of the Blood Choir",
                "Former paladin captain turned vampire who still remembers Veyra's drills.",
            ),
            boss_char(
                "maledrix",
                "Maledrix the Mire",
                "antagonist",
                "CR 14 Adult Black Dragon",
                "Tyrant of the sunken fens bound to guard the Storm Cloister.",
            ),
            boss_char(
                "vizier_malakor",
                "Vizier Malakor",
                "schemer",
                "CR 13 Rakshasa Arch-Inquisitor",
                "Fiendish spymaster who engineered Orion's banishment from the Starspire.",
            ),
            boss_char(
                "ignis_vorn",
                "Ignis-Vorn",
                "antagonist",
                "CR 19 Balor Sovereign of the Ashen Crown",
                "Abyssal warlord forging the Ashen Crown from the souls of fallen champions.",
            ),
        ],
        bonds: vec![
            CharacterBond {
                from: "ser_veyra".to_owned(),
                to: "master_kuro".to_owned(),
                kind: "battle_partner".to_owned(),
                history: "Perfected the Stun-into-Smite execution combo across a dozen campaigns."
                    .to_owned(),
                public: true,
            },
            CharacterBond {
                from: "archmage_orion".to_owned(),
                to: "high_priestess_lyra".to_owned(),
                kind: "trusted_ally".to_owned(),
                history: "Orion sculpts his evocations around Lyra's Spirit Guardians vanguard."
                    .to_owned(),
                public: true,
            },
            CharacterBond {
                from: "lord_cassian".to_owned(),
                to: "ser_veyra".to_owned(),
                kind: "fallen_mentor".to_owned(),
                history: "Trained Veyra in swordcraft before falling to the Ashen Crown's curse."
                    .to_owned(),
                public: false,
            },
            CharacterBond {
                from: "vizier_malakor".to_owned(),
                to: "archmage_orion".to_owned(),
                kind: "arch_rival".to_owned(),
                history: "Mocks Orion's evocations behind his Greater Magic Resistance.".to_owned(),
                public: true,
            },
        ],
        evidence: Vec::new(),
        beats: vec![
            beat(
                "w1_beat",
                "velvet_nave",
                "Assassins and barbed devils spring from the rafters.",
                "Surviving the poisoned opening volley without burning every high slot.",
            ),
            beat(
                "w2_beat",
                "blood_choir",
                "Lord Cassian descends with his crimson killers.",
                "Breaking Cassian's grapple-bite loop with radiant smites and Spirit Guardians.",
            ),
            beat(
                "w3_beat",
                "storm_cloister",
                "Maledrix, Stormcoil, and a gale wraith unleash elemental fury.",
                "Spreading out against acid and lightning lines while locking down the dragon.",
            ),
            beat(
                "w4_beat",
                "arcane_sanctum",
                "Vizier Malakor laughs off magic alongside Frostmaw and Lady Vespera.",
                "Pivoting martial combos onto the Rakshasa while casters control the flank.",
            ),
            beat(
                "w5_beat",
                "ashen_throne",
                "Ignis-Vorn and Vorathax rise before the floating Ashen Crown.",
                "Executing every combo and clutch rescue to survive two apex legends at once.",
            ),
        ],
        encounters: vec![
            StoryEncounter {
                id: "gauntlet_w1_ambush".to_owned(),
                where_id: "velvet_nave".to_owned(),
                kind: EncounterKind::Ambush,
                setup: "Crossbow bolts and barbed flames rain from the velvet galleries."
                    .to_owned(),
                stakes: "Conserving spells and HP for the deeper wards.".to_owned(),
                trigger: "The vanguard crosses the nave threshold.".to_owned(),
                escalation: "Barbed devils pin the casters while assassins flank.".to_owned(),
                resolution_paths: vec![
                    "Sculpted AoE and Stunning Strike lockdown".to_owned(),
                    "Focus-fire the assassins before they poison the healers".to_owned(),
                ],
                participants: vec!["ser_veyra".to_owned(), "master_kuro".to_owned()],
                battle_preset: Some("gauntlet_w1_ambush".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w2_vampire".to_owned(),
                where_id: "blood_choir".to_owned(),
                kind: EncounterKind::Rival,
                setup: "Lord Cassian rises from the choir loft, fangs bared.".to_owned(),
                stakes: "Preventing necrotic max-HP drain before the dragon wards.".to_owned(),
                trigger: "The obsidian organ strikes a funeral chord.".to_owned(),
                escalation: "Cassian grapples a caster and drains their life force.".to_owned(),
                resolution_paths: vec!["Radiant Execution Smite and Spirit Guardians".to_owned()],
                participants: vec!["lord_cassian".to_owned(), "ser_veyra".to_owned()],
                battle_preset: Some("gauntlet_w2_vampire".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w3_dragons".to_owned(),
                where_id: "storm_cloister".to_owned(),
                kind: EncounterKind::Hazard,
                setup: "Acid and lightning tear across the rain-slick cloister.".to_owned(),
                stakes: "Surviving back-to-back breath weapons.".to_owned(),
                trigger: "Maledrix drops from the bell tower with a roar.".to_owned(),
                escalation: "Behir swallows a frontline hero while the dragon recharges."
                    .to_owned(),
                resolution_paths: vec!["Stunning Strike + focus-fire burst on Maledrix".to_owned()],
                participants: vec!["maledrix".to_owned(), "archmage_orion".to_owned()],
                battle_preset: Some("gauntlet_w3_dragons".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w4_sanctum".to_owned(),
                where_id: "arcane_sanctum".to_owned(),
                kind: EncounterKind::Complication,
                setup: "Vizier Malakor shrugs off Orion's opening bolt with a cruel smile."
                    .to_owned(),
                stakes: "Adapting tactics against Greater Magic Resistance.".to_owned(),
                trigger: "The ward circles flare violet.".to_owned(),
                escalation: "Frostmaw freezes the floor while Malakor curses the healer."
                    .to_owned(),
                resolution_paths: vec![
                    "Paladin and Monk blitz Malakor while casters handle Frostmaw".to_owned(),
                ],
                participants: vec!["vizier_malakor".to_owned(), "archmage_orion".to_owned()],
                battle_preset: Some("gauntlet_w4_sanctum".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w5_finale".to_owned(),
                where_id: "ashen_throne".to_owned(),
                kind: EncounterKind::Ambush,
                setup: "Ignis-Vorn cracks his flame whip beside the ancient wyrm Vorathax."
                    .to_owned(),
                stakes: "The fate of the realm and the survival of all four champions.".to_owned(),
                trigger: "The Ashen Crown ignites above the obsidian dais.".to_owned(),
                escalation: "Flame Whip pulls the healer into Fire Aura and acid breath."
                    .to_owned(),
                resolution_paths: vec![
                    "Full synergy: Stun, Execution Smite, Sculpted Evocation, Clutch Rescues"
                        .to_owned(),
                ],
                participants: vec![
                    "ignis_vorn".to_owned(),
                    "ser_veyra".to_owned(),
                    "high_priestess_lyra".to_owned(),
                ],
                battle_preset: Some("gauntlet_w5_finale".to_owned()),
            },
        ],
        surprises: vec![
            StorySurprise {
                id: "cassian_oath_echo".to_owned(),
                kind: SurpriseKind::Twist,
                setup_scene: "velvet_nave".to_owned(),
                foreshadowing: "The assassins' daggers bear the broken dawn crest of Veyra's old \
                                order."
                    .to_owned(),
                reveal_scene: "blood_choir".to_owned(),
                trigger_condition: "Round 2 of the Blood Choir battle.".to_owned(),
                truth_shift: "Lord Cassian is Veyra's own fallen mentor, bound to test her blade."
                    .to_owned(),
                affected_characters: vec!["lord_cassian".to_owned(), "ser_veyra".to_owned()],
            },
            StorySurprise {
                id: "malakor_ward_trap".to_owned(),
                kind: SurpriseKind::Reversal,
                setup_scene: "storm_cloister".to_owned(),
                foreshadowing: "Violet arcane filaments siphon stray lightning toward the inner \
                                sanctum."
                    .to_owned(),
                reveal_scene: "arcane_sanctum".to_owned(),
                trigger_condition: "Round 2 of the Arcane Sanctum battle.".to_owned(),
                truth_shift: "Malakor's ward drains direct spellfire, forcing pure steel and \
                              blessed fists to break him."
                    .to_owned(),
                affected_characters: vec!["vizier_malakor".to_owned(), "archmage_orion".to_owned()],
            },
            StorySurprise {
                id: "crown_soul_forge".to_owned(),
                kind: SurpriseKind::Betrayal,
                setup_scene: "arcane_sanctum".to_owned(),
                foreshadowing: "Four empty sockets glow inside the floating Ashen Crown."
                    .to_owned(),
                reveal_scene: "ashen_throne".to_owned(),
                trigger_condition: "Round 2 of the Ashen Throne finale.".to_owned(),
                truth_shift: "Every fallen boss fed power to Ignis-Vorn's crown — only shattering \
                              both apex beasts breaks the ritual."
                    .to_owned(),
                affected_characters: vec![
                    "ignis_vorn".to_owned(),
                    "high_priestess_lyra".to_owned(),
                ],
            },
        ],
        ways: Vec::new(),
        items: Vec::new(),
        narration: Vec::new(),
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Default::default(),
        phase: None,
        company: Default::default(),
        steering: PlotSteeringState::default(),
        world_experience: Default::default(),
    };

    let waves = vec![
        GauntletWave {
            wave_index: 0,
            scene_id: "velvet_nave".to_owned(),
            preset_id: "gauntlet_w1_ambush".to_owned(),
            title: "Wave 1: The Velvet Ambush".to_owned(),
            opening_beat: "The cathedral doors slam shut behind the four Level 20 champions as \
                           poisoned steel glints in the rafters."
                .to_owned(),
            boss_name: "Velvet Blade".to_owned(),
            boss_taunt: "The Ashen Sovereign wants your spell slots dry before the real feast!"
                .to_owned(),
            mid_fight_twist_round: None,
            mid_fight_surprise_id: None,
            victory_beat: "The ambushers fall; Veyra spots her old order's broken crest on their \
                           blades."
                .to_owned(),
            defeat_beat: "Poison and hellfire claim the vanguard at the very first threshold."
                .to_owned(),
            short_rest_after: false,
        },
        GauntletWave {
            wave_index: 1,
            scene_id: "blood_choir".to_owned(),
            preset_id: "gauntlet_w2_vampire".to_owned(),
            title: "Wave 2: The Blood Choir".to_owned(),
            opening_beat:
                "An obsidian organ roars as Lord Cassian sweeps down from the choir loft."
                    .to_owned(),
            boss_name: "Lord Cassian".to_owned(),
            boss_taunt: "Show me if you still remember the stance I taught you, Veyra!".to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("cassian_oath_echo".to_owned()),
            victory_beat: "Cassian turns to ash with a quiet nod of release; the cloister doors \
                           unseal."
                .to_owned(),
            defeat_beat: "The Blood Choir claims four legendary souls for the Sovereign."
                .to_owned(),
            short_rest_after: true,
        },
        GauntletWave {
            wave_index: 2,
            scene_id: "storm_cloister".to_owned(),
            preset_id: "gauntlet_w3_dragons".to_owned(),
            title: "Wave 3: The Storm & The Mire".to_owned(),
            opening_beat: "Acid rain hisses across the cloister as Maledrix and Stormcoil coil to \
                           strike."
                .to_owned(),
            boss_name: "Maledrix the Mire".to_owned(),
            boss_taunt: "Melt in the mire, little mortals — let the lightning pick your bones!"
                .to_owned(),
            mid_fight_twist_round: None,
            mid_fight_surprise_id: None,
            victory_beat: "The dragon crashes through the flagstones; violet arcane threads pulse \
                           from the sanctum ahead."
                .to_owned(),
            defeat_beat: "Acid and lightning reduce the champions to smoking ruin.".to_owned(),
            short_rest_after: true,
        },
        GauntletWave {
            wave_index: 3,
            scene_id: "arcane_sanctum".to_owned(),
            preset_id: "gauntlet_w4_sanctum".to_owned(),
            title: "Wave 4: The Arcane Sanctum".to_owned(),
            opening_beat: "Frost coats the rune-carved floor as Vizier Malakor applauds Orion's \
                           arrival."
                .to_owned(),
            boss_name: "Vizier Malakor".to_owned(),
            boss_taunt: "Cast your finest evocations, Archmage — watch them shatter on my fur!"
                .to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("malakor_ward_trap".to_owned()),
            victory_beat: "Malakor's illusions dissolve in radiant steel; the final obsidian gate \
                           yawns wide."
                .to_owned(),
            defeat_beat: "Rakshasa cunning and draconic frost break the vanguard.".to_owned(),
            short_rest_after: true,
        },
        GauntletWave {
            wave_index: 4,
            scene_id: "ashen_throne".to_owned(),
            preset_id: "gauntlet_w5_finale".to_owned(),
            title: "Wave 5: The Ashen Crown Finale".to_owned(),
            opening_beat: "Ignis-Vorn ignites his flame whip beside the ancient black dragon \
                           Vorathax beneath the floating Ashen Crown."
                .to_owned(),
            boss_name: "Ignis-Vorn".to_owned(),
            boss_taunt: "Four legends enter my crucible — four crowns of ash shall remain!"
                .to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("crown_soul_forge".to_owned()),
            victory_beat: "Ignis-Vorn detonates in dying flame as Vorathax collapses — the Ashen \
                           Crown shatters in radiant silence!"
                .to_owned(),
            defeat_beat: "The Ashen Crown flares blinding crimson as the vanguard falls at the \
                          throne."
                .to_owned(),
            short_rest_after: false,
        },
    ];

    (story, waves)
}
