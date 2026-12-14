//! Pure TV HUD text and deduplication helpers shared by `hud` and `turn_order_page`, kept free of
//! `web_sys` so they compile and test natively.

use crate::turn_order::RowMark;
use crate::wire::{BattleView, CombatantView, FeedLine};

/// A bar at or under this share of its hit points reads as wounded, and at or under the second
/// as critical.
pub(crate) const WOUNDED_SHARE: f64 = 0.5;
pub(crate) const CRITICAL_SHARE: f64 = 0.25;

/// Top-center turn banner words and tone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerText {
    pub wave: String,
    pub round: String,
    pub main: String,
    pub note: String,
    pub tone: &'static str,
}

/// Converts a rules snake_case key (`enemies_defeated`) into space-separated words.
pub(crate) fn words(key: &str) -> String {
    key.replace('_', " ")
}

/// Capitalises the first character of `text`.
pub(crate) fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Builds the top-center TV turn banner without awkward `"Draw win"` phrasing, and surfaces
/// active phone turns and reaction prompts clearly in `note`.
pub(crate) fn banner_text(battle: &BattleView, active: Option<&CombatantView>) -> BannerText {
    let (main, mut note, tone) = match (&battle.winner, battle.phase.as_str()) {
        (Some(winner), _) => {
            let mut victory_note = battle
                .reason
                .as_deref()
                .map_or_else(String::new, |reason| capitalised(&words(reason)));
            if winner == "heroes"
                && let Some(gauntlet) = &battle.gauntlet
            {
                if gauntlet.wave_number < gauntlet.total_waves {
                    victory_note = format!(
                        "Wave {} cleared \u{00b7} Ready for Wave {}",
                        gauntlet.wave_number,
                        gauntlet.wave_number + 1
                    );
                } else {
                    victory_note = "Gauntlet conquered!".to_owned();
                }
            }
            let heading = match winner.as_str() {
                "heroes" => "Heroes win".to_owned(),
                "enemies" => "Enemies win".to_owned(),
                "draw" => "Battle ends in a draw".to_owned(),
                other => format!("{} win", capitalised(other)),
            };
            (heading, victory_note, "over")
        }
        (None, "ended") => ("The battle is over".to_owned(), String::new(), "over"),
        (None, "running") => match active {
            Some(combatant) => {
                let wait_note = waiting_banner_note(battle, combatant);
                (
                    format!("{}'s turn", combatant.name),
                    wait_note,
                    combatant.side.key(),
                )
            }
            None => ("Between turns".to_owned(), String::new(), "neutral"),
        },
        _ => (
            "The battle is starting".to_owned(),
            String::new(),
            "neutral",
        ),
    };
    if battle.paused && battle.winner.is_none() {
        note = "Paused".to_owned();
    }
    let wave = match &battle.gauntlet {
        Some(gauntlet) => format!(
            "Wave {} of {} \u{00b7} {}",
            gauntlet.wave_number, gauntlet.total_waves, gauntlet.boss_name
        ),
        None => String::new(),
    };
    let round = if battle.round > 0 {
        format!("Round {}", battle.round)
    } else {
        String::new()
    };
    BannerText {
        wave,
        round,
        main,
        note,
        tone,
    }
}

fn waiting_banner_note(battle: &BattleView, active: &CombatantView) -> String {
    let Some(waiting_id) = battle.waiting_on.as_deref() else {
        return String::new();
    };
    if waiting_id == active.id {
        return "Choose on your phone".to_owned();
    }
    match battle
        .combatants
        .iter()
        .find(|combatant| combatant.id == waiting_id)
    {
        Some(waiter) => format!("Waiting on {}'s reaction", waiter.name),
        None => "Waiting on reaction".to_owned(),
    }
}

/// Concise status line under a combatant's name in the TV initiative ladder. Surfaces both active
/// phone turns and off-turn reaction prompts.
pub(crate) fn ladder_row_note(
    mark: RowMark,
    down: bool,
    dead: bool,
    waiting: bool,
) -> &'static str {
    if dead {
        "Dead"
    } else if down {
        "Down"
    } else if mark == RowMark::Active {
        if waiting { "On phone" } else { "Acting now" }
    } else if waiting {
        "Reaction \u{00b7} check phone"
    } else if mark == RowMark::Next {
        "Up next"
    } else {
        ""
    }
}

/// Deduplicated, capitalised conditions and death-save summary for a standing combatant's TV
/// nameplate.
pub(crate) fn plate_notes(conditions: &[String], death_saves: Option<(u8, u8)>) -> Option<String> {
    let mut notes: Vec<String> = Vec::new();
    for condition in conditions {
        if condition == "dead" {
            continue;
        }
        let label = capitalised(&words(condition));
        if !label.is_empty()
            && !notes
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&label))
        {
            notes.push(label);
        }
    }
    if let Some((successes, failures)) = death_saves {
        notes.push(format!("Death saves {successes} passed, {failures} failed"));
    }
    (!notes.is_empty()).then(|| notes.join(", "))
}

/// Returns a concise combat feed free of consecutive duplicate lines and empty back-to-back
/// `turn_start` dividers.
pub(crate) fn concise_feed(feed: &[FeedLine]) -> Vec<&FeedLine> {
    let mut kept: Vec<&FeedLine> = Vec::with_capacity(feed.len());
    for line in feed {
        let text = line.text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(last) = kept.last() {
            if last.kind == line.kind && last.text.trim() == text {
                continue;
            }
            if last.kind == "turn_start" && line.kind == "turn_start" {
                kept.pop();
            }
        }
        kept.push(line);
    }
    kept
}
