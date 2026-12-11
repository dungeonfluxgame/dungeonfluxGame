//! A built hero casting a spell outside combat: the rules' checks (`df_rules::hero::plan_cast`)
//! on the hero's sheet, then the slot spent through the one vitals path (`apply_vitals`).
//!
//! Owns `cast_spell` and its outcome. Every cast writes one `RULES cast hero= spell= level=
//! ritual= slots_left=` line and every refusal one `RULES cast_refused hero= spell= level=
//! ritual= cause=` line (`slots_left` counts the slots left of every level). Never does: say what
//! the spell shows (the dungeon master narrates it and Jev judges it against the scene), or spend
//! a slot anywhere but the vitals.
use std::fmt;

use serde::Serialize;

use df_rules::hero::{self, HeroSheet, VitalsError, costly_material_cp};

use super::request::CreationRouteError;
use super::rules::{HeroRules, sheet_id};
use super::store;
use super::vitals::{apply_vitals, hero_vitals};
use crate::io_cause::IoCause;
use crate::persona::intent::{Intent, IntentKind, IntentScene};
use crate::rules_gate::{CastGateSpec, GateDecision, GateRejection, PreGateInput, evaluate_intent};
use crate::state::AppState;
use crate::world::inventory::{
    InventoryChange, InventoryError, ItemUse, bag_view, change_own, inventory_of,
};

/// A cast the rules allowed, as the dungeon master is handed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CastOutcome {
    pub hero: u64,
    /// The spell's catalog id (`detect-magic`).
    pub spell: &'static str,
    pub name: &'static str,
    /// The level it was cast at: 0 for a cantrip.
    pub level: u8,
    pub ritual: bool,
    /// The level of the slot spent; none for a cantrip or a Ritual.
    pub slot_spent: Option<u8>,
    /// The spell slots of every level left after the cast.
    pub slots_left: u8,
    /// How long the casting takes, with a Ritual's 10 minutes added ("Action, plus 10 minutes as
    /// a Ritual").
    pub casting_time: String,
    /// The sheet's short key of the ability the cast used (`cha`): the granting source's own.
    pub ability: &'static str,
    /// What the grant restricts the cast to (Armor of Shadows: on yourself only), for the dungeon
    /// master to hold the cast to.
    pub restriction: Option<&'static str>,
    pub concentration: bool,
    pub range: &'static str,
    pub duration: &'static str,
    /// What the spell does, for the dungeon master's narration.
    pub summary: &'static str,
    /// The printed SRD 5.2.1 page of the spell.
    pub page: u16,
}

/// Why a cast was refused; nothing was spent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum CastError {
    /// The rules refused the cast: not a caster, an unknown or unprepared spell, not a ritual, a
    /// level that does not suit it, or no slot left.
    Refused { cause: hero::CastError },
    /// No seat has built this hero, or its build is not legal.
    UnknownHero { hero: u64 },
    /// The vitals refused the slot for a reason other than none being left.
    InvalidVitals { cause: VitalsError },
    /// The creation record or the hero's vitals could not be read or kept.
    Storage { cause: IoCause },
    /// No consumer is currently listening to apply a cast, so nothing is spent.
    NotAvailable,
    /// A task stopped without an answer.
    Stopped,
    /// The creation record answered another refusal, kept as it came.
    Creation { cause: CreationRouteError },
}

impl CastError {
    /// The key a refusal names: the rules' cause for a rules refusal (`not_prepared`, `no_slot`).
    pub fn key(&self) -> &'static str {
        match self {
            Self::Refused { cause } => cause.key(),
            Self::UnknownHero { .. } => "unknown_hero",
            Self::InvalidVitals { cause } => cause.key(),
            Self::Storage { .. } => "storage",
            Self::NotAvailable => "not_available",
            Self::Stopped => "stopped",
            Self::Creation { cause } => cause.key(),
        }
    }
}

impl fmt::Display for CastError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused { cause } => write!(formatter, "{cause}"),
            Self::UnknownHero { hero } => write!(formatter, "no seat has built hero {hero}"),
            Self::InvalidVitals { cause } => write!(formatter, "{cause}"),
            Self::Storage { cause } => {
                write!(formatter, "the hero's record could not be kept: {cause}")
            }
            Self::NotAvailable => {
                formatter.write_str("casting is not available at this table yet; nothing was spent")
            }
            Self::Stopped => formatter.write_str("the cast stopped without an answer"),
            Self::Creation { cause } => write!(formatter, "{cause}"),
        }
    }
}

impl std::error::Error for CastError {}

impl From<CreationRouteError> for CastError {
    fn from(error: CreationRouteError) -> Self {
        match error {
            CreationRouteError::UnknownHero { hero } => Self::UnknownHero { hero },
            CreationRouteError::InvalidVitals {
                cause: VitalsError::NoSpellSlot { level },
            } => Self::Refused {
                cause: hero::CastError::NoSlot { level },
            },
            CreationRouteError::InvalidVitals { cause } => Self::InvalidVitals { cause },
            CreationRouteError::Storage { cause } => Self::Storage { cause },
            CreationRouteError::Stopped => Self::Stopped,
            cause @ (CreationRouteError::InvalidBody(_)
            | CreationRouteError::InvalidQuery(_)
            | CreationRouteError::NotOpen
            | CreationRouteError::NoSeats
            | CreationRouteError::UnknownSeat { .. }
            | CreationRouteError::NoHero { .. }
            | CreationRouteError::SeatReady { .. }
            | CreationRouteError::BuildIncomplete { .. }
            | CreationRouteError::NotReady { .. }
            | CreationRouteError::Started
            | CreationRouteError::SeatsNotReady { .. }
            | CreationRouteError::TooManyPicks
            | CreationRouteError::SlotFixed { .. }
            | CreationRouteError::PickRefused { .. }
            | CreationRouteError::LobbyDeclined { .. }
            | CreationRouteError::CatalogChanged { .. }
            | CreationRouteError::KitNotGiven { .. }
            | CreationRouteError::GearKept { .. }
            | CreationRouteError::HandOffRefused
            | CreationRouteError::BackstoryFailed { .. }
            | CreationRouteError::Seat(_)) => Self::Creation { cause },
        }
    }
}

/// Whether this build offers spellcasting on the hero sheet: both development and production
/// hosts run a Storyteller consumer on `SeatDesk::next_line`, while each actual cast is still
/// checked at runtime against `SeatDesk::cast_consumer_ready(seat)` via [`require_cast_consumer`].
pub(crate) fn cast_consumer_ready() -> bool {
    true
}

/// Refuses a cast, before anything is spent, when no consumer will apply it.
pub(crate) fn require_cast_consumer(ready: bool) -> Result<(), CastError> {
    if ready {
        Ok(())
    } else {
        Err(CastError::NotAvailable)
    }
}

/// The sheet of hero `hero`'s finished build, as the rules derive it.
async fn sheet_of(app: &AppState, hero: u64) -> Result<HeroSheet, CastError> {
    let table = store::load(app).await?;
    table
        .as_ref()
        .and_then(|table| table.build_of(hero))
        .and_then(|build| HeroRules::sheet(build.hero.as_ref()?, &build.draft).ok())
        .ok_or(CastError::UnknownHero { hero })
}

/// Hero `hero` casts `spell` at `level` (0 for a cantrip), as a Ritual when `as_ritual`: the
/// rules check the spell is known and prepared (or a Ritual of the spellbook) and the slot, the
/// slot is spent, and the outcome is answered for the dungeon master. Refused with nothing spent.
#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) async fn cast_spell(
    app: &AppState,
    hero: u64,
    spell: &str,
    level: u8,
    as_ritual: bool,
) -> Result<CastOutcome, CastError> {
    cast_spell_from(app, hero, spell, level, as_ritual, None).await
}

/// `cast_spell` for the grant of `source` (a `SpellSource` key) when the phone names one.
pub(crate) async fn cast_spell_from(
    app: &AppState,
    hero: u64,
    spell: &str,
    level: u8,
    as_ritual: bool,
    source: Option<&str>,
) -> Result<CastOutcome, CastError> {
    let refused = |error: &CastError| {
        format!(
            "RULES cast_refused hero={hero} spell={spell} level={level} ritual={as_ritual} \
                cause={}",
            error.key()
        )
    };
    match cast(app, hero, (spell, level, as_ritual), source).await {
        Ok(outcome) => {
            app.record_line(format!(
                "RULES cast hero={hero} spell={} level={} ritual={} slots_left={}",
                outcome.spell, outcome.level, outcome.ritual, outcome.slots_left
            ));
            Ok(outcome)
        }
        Err(error) => {
            app.record_line(refused(&error));
            Err(error)
        }
    }
}

fn gate_rejection_error(cause: GateRejection) -> CastError {
    match cause {
        GateRejection::CastRefused { cause } => CastError::Refused { cause },
        GateRejection::NoSpellSlotLeft { level } => CastError::Refused {
            cause: hero::CastError::NoSlot { level },
        },
        GateRejection::ExhaustionDead => CastError::InvalidVitals {
            cause: VitalsError::ExhaustionDead,
        },
        GateRejection::Incapacitated => CastError::InvalidVitals {
            cause: VitalsError::Incapacitated,
        },
        GateRejection::NonProficientArmorSpellLockout { armor } => CastError::InvalidVitals {
            cause: VitalsError::NonProficientArmorSpellLockout { armor },
        },
        GateRejection::MissingMaterialComponent { spell, required_cp } => {
            CastError::InvalidVitals {
                cause: VitalsError::MissingMaterialComponent { spell, required_cp },
            }
        }
        _ => CastError::InvalidVitals {
            cause: VitalsError::Incapacitated,
        },
    }
}

async fn cast(
    app: &AppState,
    hero: u64,
    (spell, level, as_ritual): (&str, u8, bool),
    source: Option<&str>,
) -> Result<CastOutcome, CastError> {
    let sheet = sheet_of(app, hero).await?;
    let before = hero_vitals(app, hero)
        .await?
        .ok_or(CastError::UnknownHero { hero })?;
    let owner = sheet_id(hero);
    let bag = match bag_view(app, &owner).await {
        Ok(bag) => Some(bag),
        Err(InventoryError::UnknownOwner { .. }) => None,
        Err(_) => None,
    };
    let bag_items = if bag.is_some() {
        inventory_of(app, &owner)
    } else {
        Vec::new()
    };

    let mut cast_intent = Intent::fallback();
    cast_intent.kind = IntentKind::Cast;
    cast_intent.fallback = false;
    cast_intent.question = None;
    let empty_scene = IntentScene {
        place: None,
        things: Vec::new(),
        people: Vec::new(),
        carries: Vec::new(),
    };
    let decision = evaluate_intent(&PreGateInput {
        speaker: &owner,
        intent: &cast_intent,
        scene: &empty_scene,
        bag: bag.as_ref(),
        bag_items: &bag_items,
        hero_sheet: Some(&sheet),
        vitals: Some(&before),
        now_game_secs: 0,
        cast_spec: Some(CastGateSpec {
            spell_id: spell,
            slot_level: level,
            as_ritual,
            grant: source,
        }),
        attack_spec: None,
        tool_id: None,
        rest_kind: None,
        living_npc_ids: &[],
    });
    let (plan, vitals_changes, consumed_material) = match decision {
        GateDecision::AllowCast {
            plan,
            vitals_changes,
            consumed_material,
            ..
        } => (plan, vitals_changes, consumed_material),
        GateDecision::Reject { cause, .. } => return Err(gate_rejection_error(cause)),
        _ => {
            return Err(CastError::InvalidVitals {
                cause: VitalsError::Incapacitated,
            });
        }
    };

    // Deduct consumed costly Material components BEFORE spending any slot or updating vitals.
    if let Some(consumed) = consumed_material {
        let usage = bag_items
            .iter()
            .find(|item| item.id == consumed.item_id)
            .map_or(ItemUse::Consumed, |item| item.usage);
        let why = format!("consumed casting {}", plan.spell.id);
        let change = match usage {
            ItemUse::Consumed => InventoryChange::Consume {
                item: consumed.item_id,
                count: consumed.count,
                why,
            },
            ItemUse::Kept => InventoryChange::Remove {
                item: consumed.item_id,
                count: consumed.count,
                why,
            },
        };
        if change_own(app, &owner, change, (None, None)).is_err() {
            return Err(CastError::InvalidVitals {
                cause: VitalsError::MissingMaterialComponent {
                    spell: plan.spell.id.to_owned(),
                    required_cp: costly_material_cp(plan.spell.components).unwrap_or(0),
                },
            });
        }
    }

    let mut vitals = before;
    for change in vitals_changes {
        vitals = apply_vitals(app, hero, change).await?;
    }
    let facts = plan.spell;
    let casting_time = if plan.ritual {
        format!(
            "{}, plus {} minutes as a Ritual",
            plan.casting_time, plan.extra_minutes
        )
    } else {
        plan.casting_time.to_owned()
    };
    Ok(CastOutcome {
        hero,
        spell: facts.id,
        name: facts.name,
        level: plan.level,
        ritual: plan.ritual,
        slot_spent: plan.slot,
        slots_left: vitals.spell_slots.iter().map(|slots| slots.left).sum(),
        casting_time,
        ability: plan.ability,
        restriction: plan.restriction,
        concentration: facts.concentration,
        range: facts.range,
        duration: facts.duration,
        summary: facts.summary,
        page: facts.page,
    })
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod srd_gate_tests {
    use std::sync::Arc;

    use df_rules::hero::{Condition, VitalsChange, VitalsError};
    use df_table::creation::{CreationTable, HeroStart};
    use df_table::identity::SeatId;
    use df_table::machine::{CarryItem, Entry};

    use super::*;
    use crate::creation::rules::HeroRules;
    use crate::creation::store;
    use crate::creation::vitals::{apply_vitals, hero_vitals};
    use crate::world::document::WorldDelta;
    use crate::world::inventory::{Inventory, InventoryItem, ItemUse, OwnerKind, inventory_of};

    const WIZARD: u64 = 42;

    const WIZARD_PICKS: [(&str, &str); 33] = [
        ("background", "sage"),
        ("background-cantrip-1", "light"),
        ("background-cantrip-2", "mage-hand"),
        ("background-spell", "detect-magic"),
        ("background-casting-ability", "intelligence"),
        ("ability-method", "point-buy"),
        ("strength", "8"),
        ("dexterity", "14"),
        ("constitution", "15"),
        ("intelligence", "15"),
        ("wisdom", "10"),
        ("charisma", "8"),
        ("ability-increase", "one-each"),
        ("class-skill-1", "investigation"),
        ("class-skill-2", "medicine"),
        ("language-1", "dwarvish"),
        ("language-2", "elvish"),
        ("alignment", "neutral-good"),
        ("class-equipment", "a"),
        ("background-equipment", "a"),
        ("cantrip-1", "light"),
        ("cantrip-2", "mage-hand"),
        ("cantrip-3", "prestidigitation"),
        ("spellbook-1", "detect-magic"),
        ("spellbook-2", "find-familiar"),
        ("spellbook-3", "identify"),
        ("spellbook-4", "magic-missile"),
        ("spellbook-5", "shield"),
        ("spellbook-6", "sleep"),
        ("prepared-1", "magic-missile"),
        ("prepared-2", "find-familiar"),
        ("prepared-3", "sleep"),
        ("prepared-4", "detect-magic"),
    ];

    async fn app_with_wizard_bag(items: Vec<InventoryItem>) -> (tempfile::TempDir, Arc<AppState>) {
        use df_table::testkit::{MARKER_KIND, registry_from};
        let directory = tempfile::TempDir::new().expect("temp dir");
        let log = Arc::new(crate::event_log::EventLog::default());
        let app = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(registry_from(&[MARKER_KIND])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            directory.path().to_path_buf(),
            crate::playground::PlaygroundFiles::new(
                directory.path().join("assets"),
                directory.path().join("pkg"),
            ),
        ));
        std::fs::create_dir_all(store::directory(&app)).expect("players dir");
        let seat = SeatId::new(1);
        let mut table =
            CreationTable::enter(&Entry::carrying(vec![CarryItem::Seat(seat)])).expect("enter");
        table
            .begin(
                seat,
                HeroStart {
                    hero: WIZARD,
                    name: "Bram".to_owned(),
                    species: "dwarf".to_owned(),
                    class: "wizard".to_owned(),
                    portrait: None,
                    public_story: Vec::new(),
                },
                &HeroRules,
            )
            .expect("begin");
        for (slot, option) in WIZARD_PICKS {
            table
                .choose(seat, slot, option, &HeroRules)
                .expect("choose");
        }
        store::change(&app, |_| Ok((table, ())))
            .await
            .expect("store creation");
        let owner = sheet_id(WIZARD);
        let inv = Inventory::new(&owner, OwnerKind::Character, items).expect("valid bag");
        app.world_book()
            .commit(WorldDelta::inventories(vec![(owner, None)], vec![inv]))
            .expect("commit bag");
        (directory, app)
    }

    #[tokio::test]
    async fn live_cast_blocks_zero_hp_incapacitated_exhaustion_six_and_non_proficient_armor() {
        // 1) Non-proficient armor (chain-mail on Wizard) blocks casting with zero slots spent.
        let chain_mail = InventoryItem {
            id: "chain-mail".to_owned(),
            name: "Chain Mail".to_owned(),
            look: "heavy steel rings".to_owned(),
            usage: ItemUse::Kept,
            count: 1,
            price_cp: Some(7_500),
            coin: None,
        };
        let (_dir, app) = app_with_wizard_bag(vec![chain_mail]).await;
        let armor_err = cast_spell(&app, WIZARD, "magic-missile", 1, false)
            .await
            .expect_err("non-proficient armor blocks casting");
        assert!(matches!(
            armor_err,
            CastError::InvalidVitals {
                cause: VitalsError::NonProficientArmorSpellLockout { .. }
            }
        ));
        assert_eq!(
            hero_vitals(&app, WIZARD)
                .await
                .unwrap()
                .unwrap()
                .slots_left(1),
            2
        );

        // 2) 0 HP / Unconscious / Incapacitated / Exhaustion 6 all block casting.
        let (_dir2, app2) = app_with_wizard_bag(Vec::new()).await;
        apply_vitals(
            &app2,
            WIZARD,
            VitalsChange::AddCondition {
                condition: Condition::Incapacitated,
            },
        )
        .await
        .expect("incapacitated");
        let incap_err = cast_spell(&app2, WIZARD, "magic-missile", 1, false)
            .await
            .expect_err("incapacitated blocks casting");
        assert_eq!(
            incap_err,
            CastError::InvalidVitals {
                cause: VitalsError::Incapacitated
            }
        );

        apply_vitals(
            &app2,
            WIZARD,
            VitalsChange::RemoveCondition {
                condition: Condition::Incapacitated,
            },
        )
        .await
        .expect("remove condition");
        let max_hp = hero_vitals(&app2, WIZARD).await.unwrap().unwrap().max_hp;
        apply_vitals(&app2, WIZARD, VitalsChange::Damage { amount: max_hp })
            .await
            .expect("drop to 0 hp");
        let zero_hp_err = cast_spell(&app2, WIZARD, "magic-missile", 1, false)
            .await
            .expect_err("0 HP blocks casting");
        assert_eq!(
            zero_hp_err,
            CastError::InvalidVitals {
                cause: VitalsError::Incapacitated
            }
        );

        apply_vitals(&app2, WIZARD, VitalsChange::AddExhaustion { levels: 6 })
            .await
            .expect("exhaustion 6");
        let dead_err = cast_spell(&app2, WIZARD, "light", 0, false)
            .await
            .expect_err("exhaustion 6 blocks even cantrips");
        assert_eq!(
            dead_err,
            CastError::InvalidVitals {
                cause: VitalsError::ExhaustionDead
            }
        );
        assert_eq!(
            hero_vitals(&app2, WIZARD)
                .await
                .unwrap()
                .unwrap()
                .slots_left(1),
            2
        );
    }

    #[tokio::test]
    async fn live_cast_enforces_concentration_replacement_and_consumes_costly_material() {
        // Spyglass (1,000 GP) does NOT satisfy Find Familiar's 10 GP incense requirement.
        let spyglass = InventoryItem {
            id: "spyglass".to_owned(),
            name: "Spyglass".to_owned(),
            look: "brass spyglass".to_owned(),
            usage: ItemUse::Kept,
            count: 1,
            price_cp: Some(100_000),
            coin: None,
        };
        let (_dir, app) = app_with_wizard_bag(vec![spyglass]).await;
        let missing = cast_spell(&app, WIZARD, "find-familiar", 1, false)
            .await
            .expect_err("spyglass cannot substitute for incense");
        assert!(matches!(
            missing,
            CastError::InvalidVitals {
                cause: VitalsError::MissingMaterialComponent {
                    required_cp: 1_000,
                    ..
                }
            }
        ));
        assert_eq!(
            hero_vitals(&app, WIZARD)
                .await
                .unwrap()
                .unwrap()
                .slots_left(1),
            2
        );

        // Concentration replacement: casting detect-magic then sleep replaces concentration.
        cast_spell(&app, WIZARD, "detect-magic", 1, true)
            .await
            .expect("detect-magic ritual");
        assert_eq!(
            hero_vitals(&app, WIZARD)
                .await
                .unwrap()
                .unwrap()
                .concentrating_on
                .as_deref(),
            Some("detect-magic")
        );
        cast_spell(&app, WIZARD, "sleep", 1, false)
            .await
            .expect("sleep replaces concentration");
        assert_eq!(
            hero_vitals(&app, WIZARD)
                .await
                .unwrap()
                .unwrap()
                .concentrating_on
                .as_deref(),
            Some("sleep")
        );

        // Casting Find Familiar WITH 10 GP incense succeeds and consumes 1 incense from the bag.
        let owner = sheet_id(WIZARD);
        change_own(
            &app,
            &owner,
            InventoryChange::Add {
                item: "incense".to_owned(),
                count: 2,
                name: Some("Ritual Incense".to_owned()),
                look: Some("fragrant ritual incense".to_owned()),
                usage: Some(ItemUse::Consumed),
                price_cp: Some(1_000),
                why: "bought".to_owned(),
            },
            (None, None),
        )
        .expect("adds incense");
        cast_spell(&app, WIZARD, "find-familiar", 1, true)
            .await
            .expect("find-familiar with incense");
        let after_incense = inventory_of(&app, &owner)
            .into_iter()
            .find(|item| item.id == "incense")
            .expect("incense entry");
        assert_eq!(
            after_incense.count, 1,
            "one incense consumed by Find Familiar"
        );
    }
}

#[cfg(test)]
mod cast_availability_tests {
    use super::{CastError, cast_consumer_ready, require_cast_consumer};

    #[test]
    fn casting_is_offered_in_production_and_dev_builds_while_runtime_gate_still_refuses_when_idle()
    {
        assert!(
            cast_consumer_ready(),
            "production builds must not permanently hide spellcasting"
        );
        require_cast_consumer(true).expect("ready consumer allows cast");
        assert_eq!(
            require_cast_consumer(false),
            Err(CastError::NotAvailable),
            "runtime check still refuses casts when no consumer is polling"
        );

        let picks = std::collections::BTreeMap::from([
            ("species".to_owned(), "human".to_owned()),
            ("class".to_owned(), "wizard".to_owned()),
        ]);
        let filled =
            df_rules::hero::fill_build(&picks, &Default::default(), &mut |count| count / 2)
                .expect("fills wizard build");
        let sheet = df_rules::hero::derive_hero("hero-1", "Brin", &filled).expect("legal sheet");
        let view = crate::creation::sheet_view(&sheet);
        assert!(
            view.spellcasting
                .expect("wizard has spellcasting")
                .casting_available,
            "sheet_view must advertise casting_available in production builds"
        );
    }
}
