//! Hero launch preparation: look verification, starting kit and cross-campaign carry-over
//! snapshots, runner script staging, and per-seat environment variable formatting.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use df_playground::seat::wire::{CarriedItem, HeroCarryOver};

use super::{SCENARIO_DIRECTORY, persona_of};
use crate::look::studio::LookStudio;
use crate::seat::book::{HeroRecord, SeatRecord};
use crate::state::AppState;

/// The runner the scenario runs, relative to the checkout the host is started in.
const RUNNER: &str = "development/market-thread.sh";

/// The party of `launches`, each seat with the persona its hero plays the day as.
pub(super) fn party_of(launches: &[HeroLaunch]) -> Vec<(u64, Option<String>)> {
    launches
        .iter()
        .map(|launch| (launch.seat, Some(persona_of(launch.hero.id))))
        .collect()
}

/// What the runner needs of the hero: whose seat and who they are.
pub(crate) struct HeroLaunch {
    pub(crate) seat: u64,
    pub(crate) hero: HeroRecord,
}

impl HeroLaunch {
    /// The launch of `record`'s hero, when it chose one that the library holds.
    pub(crate) fn of(record: &SeatRecord, hero: Option<&HeroRecord>) -> Option<Self> {
        Some(Self {
            seat: record.seat,
            hero: hero?.clone(),
        })
    }
}

/// A short key of the hero's locked look (its words and its sheet): the runner keys what it makes
/// once and reuses (the opening plate) to it, so a hero locked again in a new look opens on it.
pub(super) fn look_key(sheet: &str, look: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{sheet}\n{look}").as_bytes());
    df_playground::seat::wire::hex_digits(&digest[..4])
}

/// What the runner is told of the hero's looks: the reference sheet the pictures of `persona`
/// follow (the look studio's one reference lookup, which answers the hero's pack sheet for the
/// seat bound to it) and the locked design in words. Every hero MUST have both a portrait and a
/// reference sheet on disk before a game starts (`no_portrait` / `no_reference` otherwise).
pub(super) async fn hero_looks(
    app: &AppState,
    persona: &str,
    hero: &HeroRecord,
) -> Result<(String, String), &'static str> {
    let media = crate::media_library::media_directory(app.playground().files());
    let portrait = hero
        .portrait
        .as_deref()
        .or_else(|| hero.pack.headshot.picture())
        .or_else(|| hero.pack.portrait.picture())
        .map(str::to_owned);
    let Some(portrait) = portrait else {
        return Err("no_portrait");
    };
    let sheet = LookStudio::reference_of(app, persona)
        .await
        .map_err(|error| error.key())?
        .or_else(|| hero.pack.sheet.picture().map(str::to_owned))
        .ok_or("no_reference")?;
    let (portrait_ok, sheet_ok) = {
        let portrait_path = media.join(&portrait);
        let sheet_path = media.join(&sheet);
        crate::blocking::run_blocking(
            move || Ok((portrait_path.is_file(), sheet_path.is_file())),
            "no_reference",
        )
        .await?
    };
    if !portrait_ok {
        return Err("no_portrait");
    }
    if !sheet_ok {
        return Err("no_reference");
    }
    let look = LookStudio::locked_look(app, hero)
        .await
        .map_err(|error| error.key())?
        .unwrap_or_else(|| format!("{}, a {} {}", hero.name, hero.species, hero.class));
    Ok((sheet, look))
}

/// Copies the runner beside its logs (bash reads a script as it goes, so an edit mid-run would
/// garble the one being run) and opens the log. Blocking.
pub(super) fn prepare(stamp: u128) -> std::io::Result<(PathBuf, std::fs::File, PathBuf)> {
    let directory = Path::new(SCENARIO_DIRECTORY);
    std::fs::create_dir_all(directory)?;
    let runner = directory.join("runner.sh");
    std::fs::copy(RUNNER, &runner)?;
    let log_path = directory.join(format!("play-{stamp}.log"));
    let log = std::fs::File::create(&log_path)?;
    Ok((runner, log, log_path))
}

/// Gives hero `hero` its bag for the day, a fresh journey (`planning/town-to-tomb.md` part C):
/// its starting kit and coins through creation's one hand-out, given again (which empties the bag
/// first, through the inventory's one reset). Starting twice gives the same bag. One `SCENARIO kit
/// hero= given|waits` line (`waits` with its reason); `Err` with the cause key `no_bag` when either
/// step fails.
pub(crate) async fn kit_for_day(app: &Arc<AppState>, hero: u64) -> Result<(), &'static str> {
    use crate::creation::KitOutcome;
    let given = crate::creation::give_kit_again(app, hero)
        .await
        .map_err(|error| {
            app.record_line(format!(
                "SCENARIO kit hero={hero} failed=kit cause={}",
                error.key()
            ));
            "no_bag"
        })?;
    app.record_line(match given {
        KitOutcome::Given | KitOutcome::AlreadyGiven => format!("SCENARIO kit hero={hero} given"),
        KitOutcome::Waits(reason) => {
            // Waiting is not success: a day never starts on a hero with no bag.
            app.record_line(format!("SCENARIO kit hero={hero} waits reason={reason}"));
            return Err("no_bag");
        }
    });
    apply_hero_carry_over(app, hero).await;
    Ok(())
}

/// Applies any saved cross-campaign carried gold and items from `HeroRecord::carry_over` into
/// `hero`'s live `WorldBook` inventory at the start of a new adventure.
pub(crate) async fn apply_hero_carry_over(app: &Arc<AppState>, hero: u64) {
    let carry_over = {
        let Ok(mut open) = app.seats().open().await else {
            return;
        };
        open.books()
            .hero(hero)
            .map(|record| record.carry_over.clone())
            .unwrap_or_default()
    };
    if carry_over.is_empty() {
        return;
    }
    let owner = persona_of(hero);
    let gp = carry_over.gold_cp / 100;
    let cp = carry_over.gold_cp % 100;
    if gp > 0 {
        let _ = crate::world::inventory::gain_starting_coins(
            app,
            &owner,
            df_rules::coins::Denomination::Gp,
            gp,
            "carried from a prior adventure",
        )
        .await;
    }
    if cp > 0 {
        let _ = crate::world::inventory::gain_starting_coins(
            app,
            &owner,
            df_rules::coins::Denomination::Cp,
            cp,
            "carried from a prior adventure",
        )
        .await;
    }
    let mut granted_items = 0_usize;
    for item in &carry_over.items {
        if item.qty == 0 || item.item_id.trim().is_empty() {
            continue;
        }
        if crate::world::inventory::receive(
            app,
            &owner,
            &item.item_id,
            u64::from(item.qty),
            "carried from a prior adventure",
        )
        .await
        .is_ok()
        {
            granted_items += 1;
        }
    }
    app.record_line(format!(
        "SCENARIO carry_over hero={hero} gold_cp={} xp={} items={granted_items}",
        carry_over.gold_cp, carry_over.xp
    ));
}

/// Snapshots a hero's live `WorldBook` inventory into a `HeroCarryOver` at run completion.
pub(crate) fn snapshot_carry_over(app: &Arc<AppState>, persona: &str) -> HeroCarryOver {
    let world = app.world_book().snapshot();
    let Some(inventory) = world.inventories.get(persona) else {
        return HeroCarryOver::default();
    };
    let mut gold_cp = 0_u64;
    let mut items = Vec::new();
    for entry in &inventory.items {
        if entry.count == 0 {
            continue;
        }
        if let Some(coin) = entry.coin {
            let unit_cp = match coin {
                df_rules::coins::Denomination::Cp => 1,
                df_rules::coins::Denomination::Sp => 10,
                df_rules::coins::Denomination::Ep => 50,
                df_rules::coins::Denomination::Gp => 100,
                df_rules::coins::Denomination::Pp => 1_000,
            };
            gold_cp = gold_cp.saturating_add(entry.count.saturating_mul(unit_cp));
        } else if items.len() < crate::seat::passport::MAX_CARRIED_ITEMS {
            items.push(CarriedItem {
                item_id: entry.id.clone(),
                name: entry.name.clone(),
                qty: u32::try_from(entry.count).unwrap_or(u32::MAX),
            });
        }
    }
    HeroCarryOver {
        gold_cp,
        xp: 0,
        items,
    }
}

/// What the runner is told of one hero of the party: who they are and their looks.
pub(super) struct Prepared {
    pub(super) launch: HeroLaunch,
    pub(super) persona: String,
    pub(super) sheet: String,
    pub(super) look: String,
}

impl Prepared {
    /// The variables of this hero, numbered by its seat: `DF_RUN_HERO_<seat>_*`.
    pub(super) fn numbered(&self) -> Vec<(String, String)> {
        let hero = &self.launch.hero;
        let prefix = format!("DF_RUN_HERO_{}", self.launch.seat);
        let chronicle_text = hero
            .chronicle
            .iter()
            .map(|entry| format!("{}: {}", entry.title, entry.summary))
            .collect::<Vec<_>>()
            .join(" | ");
        let fears_text = hero.fears_and_scars.join("; ");
        [
            ("ID", hero.id.to_string()),
            ("NAME", hero.name.clone()),
            ("SPECIES", hero.species.clone()),
            ("CLASS", hero.class.clone()),
            ("SHEET", self.sheet.clone()),
            ("LOOK", self.look.clone()),
            ("LOOK_KEY", look_key(&self.sheet, &self.look)),
            ("PERSONA", self.persona.clone()),
            ("CHRONICLE", chronicle_text),
            ("FEARS", fears_text),
        ]
        .into_iter()
        .map(|(name, value)| (format!("{prefix}_{name}"), value))
        .collect()
    }
}
