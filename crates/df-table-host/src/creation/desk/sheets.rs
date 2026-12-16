//! Read-only creation table views, derived sheet files, hero sheets, and party card summaries.

use df_playground::pages::wire::HeroSheetView;
use df_rules::local_journey::SpeciesSize;
use df_table::creation::{CreationTable, Derivation};

use crate::creation::request::{CreationRouteError, PublicSeatView, TableView};
use crate::creation::rules::{HeroRules, sheet_id};
use crate::creation::store;
use crate::creation::view::{sheet_view, with_vitals};
use crate::creation::vitals;
use crate::state::AppState;

use super::steps::hero_of;

/// Every seat as the TV sees it.
pub(crate) async fn table(app: &AppState) -> Result<TableView, CreationRouteError> {
    let table = store::load(app).await?.ok_or(CreationRouteError::NotOpen)?;
    Ok(TableView {
        started: table.is_started(),
        seats: table
            .public_seats()
            .into_iter()
            .map(|seat| PublicSeatView {
                seat: seat.seat.get(),
                name: seat.name,
                state: seat.state,
            })
            .collect(),
    })
}

/// The derived sheet of the hero the seat plays now, in the shape the check judge reads, for the
/// sheet file: that hero's build, never another hero's that sat there before.
pub(crate) async fn sheet_file(
    app: &AppState,
    seat: u64,
) -> Result<serde_json::Value, CreationRouteError> {
    let hero = hero_of(app, seat).await?;
    let table = store::load(app).await?.ok_or(CreationRouteError::NotOpen)?;
    match table
        .build_of(hero.hero)
        .and_then(|build| build.derivation.as_ref())
    {
        Some(Derivation::Complete { sheet, .. }) => Ok(sheet.as_value().clone()),
        Some(Derivation::Incomplete { issues }) => Err(CreationRouteError::BuildIncomplete {
            seat,
            issues: issues.len(),
        }),
        None => Err(CreationRouteError::BuildIncomplete { seat, issues: 0 }),
    }
}

/// The sheet of the hero the seat plays now, as its phone's Hero and Roll pages show it; none for
/// a seat with no hero, or whose hero has no legal build.
pub(crate) async fn hero_sheet(
    app: &AppState,
    seat: u64,
) -> Result<Option<HeroSheetView>, CreationRouteError> {
    let hero = match hero_of(app, seat).await {
        Ok(hero) => hero,
        Err(CreationRouteError::NoHero { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let table = store::load(app).await?;
    let live = vitals::hero_vitals(app, hero.hero).await?;
    let meta = hero_meta(app, hero.hero).await;
    Ok(table
        .as_ref()
        .and_then(|table| table.build_of(hero.hero))
        .and_then(|build| HeroRules::sheet(build.hero.as_ref()?, &build.draft).ok())
        .map(|sheet| {
            let mut sheet = with_vitals(sheet_view(&sheet), live.as_ref());
            sheet.backstory = meta.backstory;
            sheet.base_backstory = meta.base_backstory;
            sheet.revision = meta.revision;
            sheet.account_id = meta.account_id;
            sheet.pack = meta.pack;
            sheet
        }))
}

#[derive(Default)]
pub(super) struct HeroMeta {
    pub(super) backstory: df_playground::pages::creation::HeroBackstory,
    pub(super) base_backstory: df_playground::pages::creation::HeroBackstory,
    pub(super) revision: u64,
    pub(super) account_id: Option<String>,
    pub(super) pack: df_playground::look::wire::HeroPack,
}

pub(super) async fn hero_meta(app: &AppState, hero: u64) -> HeroMeta {
    let Ok(mut open) = app.seats().open().await else {
        return HeroMeta::default();
    };
    open.books()
        .hero(hero)
        .map(|record| HeroMeta {
            backstory: record.backstory.clone(),
            base_backstory: record.base_backstory.clone(),
            revision: record.revision,
            account_id: record.account_id.clone(),
            pack: record.pack.clone(),
        })
        .unwrap_or_default()
}

/// What the TV's party card shows of a hero built in creation: its live Hit Points and its Armor
/// Class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeroSheetSummary {
    pub hero_id: u64,
    pub max_hp: u32,
    /// The hero's live Hit Points (`hero_vitals`).
    pub current_hp: u32,
    pub temp_hp: u32,
    pub armor_class: i16,
    /// The final Strength score, for carrying capacity (SRD p. 178, Carrying Capacity).
    pub strength: u8,
    /// The hero's size; none for a species with no admitted source.
    pub size: Option<SpeciesSize>,
}

/// The summary of the hero whose character id is `character` (`hero-<id>`, the id its sheet
/// carries); none when no seat built that hero, or its build is not legal yet. Read-only.
pub async fn hero_summary(
    app: &AppState,
    character: &str,
) -> Result<Option<HeroSheetSummary>, CreationRouteError> {
    let (table, heroes) = store::load_both(app).await?;
    let Some(table) = table else {
        return Ok(None);
    };
    let Some(mut summary) = summary_of(&table, character) else {
        return Ok(None);
    };
    if let Some(live) = vitals::hero_vitals_from(&heroes, Some(&table), summary.hero_id) {
        summary.current_hp = live.current_hp;
        summary.temp_hp = live.temp_hp;
    }
    Ok(Some(summary))
}

/// Batched read of hero summaries for all `characters`, loading `creation.json` and
/// `hero-states.json` at most once.
pub async fn hero_summaries(
    app: &AppState,
    characters: &[String],
) -> Result<std::collections::BTreeMap<String, Option<HeroSheetSummary>>, CreationRouteError> {
    let mut results = std::collections::BTreeMap::new();
    if characters.is_empty() {
        return Ok(results);
    }
    let (table, heroes) = store::load_both(app).await?;
    for character in characters {
        let summary = table.as_ref().and_then(|table| {
            let mut summary = summary_of(table, character)?;
            if let Some(live) = vitals::hero_vitals_from(&heroes, Some(table), summary.hero_id) {
                summary.current_hp = live.current_hp;
                summary.temp_hp = live.temp_hp;
            }
            Some(summary)
        });
        results.insert(character.clone(), summary);
    }
    Ok(results)
}

/// The summary of the hero of `table` whose character id is `character`, whole (its live vitals
/// are `hero_vitals`').
pub(in crate::creation) fn summary_of(
    table: &CreationTable,
    character: &str,
) -> Option<HeroSheetSummary> {
    table.builds().find_map(|creation| {
        let hero = creation.hero.as_ref()?;
        if sheet_id(hero.hero) != character {
            return None;
        }
        let sheet = HeroRules::sheet(hero, &creation.draft).ok()?;
        Some(HeroSheetSummary {
            hero_id: hero.hero,
            max_hp: sheet.hit_points.maximum,
            current_hp: sheet.hit_points.maximum,
            temp_hp: 0,
            armor_class: sheet.armor_class.value,
            strength: sheet.ability_scores.strength,
            size: sheet.size.and_then(SpeciesSize::from_key),
        })
    })
}
