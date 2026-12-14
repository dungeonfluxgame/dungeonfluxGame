//! Plain-language presentation of a [`HandView`] for the battle phone: unambiguous turn status,
//! self-explanatory action titles/subtitles, single-source resource costs, deduplicated tags and
//! feed entries, and unmistakable roll prompts. Pure data formatting so it runs and tests natively
//! without a browser DOM.

use std::borrow::Cow;

use crate::wire::{
    Economy, FeedEntry, HandOption, HandPhase, HandSide, HandView, HeroEntry, HeroSheet, MapStep,
    Offer, OfferKind, OptionGroup, OptionGroupKind, OptionId, RollAsk,
};

/// Tone of a compact pill tag on an action button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagTone {
    Cost,
    Good,
    Bad,
    Info,
}

impl TagTone {
    pub fn key(self) -> &'static str {
        match self {
            Self::Cost => "cost",
            Self::Good => "good",
            Self::Bad => "bad",
            Self::Info => "info",
        }
    }
}

/// One pill tag displayed under an option title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionTag {
    pub text: String,
    pub tone: TagTone,
}

/// One economy pill in the sticky header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EconomyChip {
    pub name: &'static str,
    pub state: String,
    pub spent: bool,
    pub aria_label: String,
    pub is_move: bool,
}

/// Top banner words for the current battle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerCopy {
    pub title: String,
    pub note: Option<String>,
    pub side: Option<HandSide>,
    pub lit: bool,
}

/// Unmistakable claim card shown when a hero is currently auto-played by the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimCopy {
    pub title: String,
    pub detail: String,
    pub button_title: String,
    pub button_sub: &'static str,
    pub turn_status: Option<String>,
}

/// Copy for a dice-roll prompt, showing the dice formula once on the primary button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollPromptCopy {
    pub title: String,
    pub note: &'static str,
    pub button_label: String,
}

/// Formatted hero-picker entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroCardCopy {
    pub summary: String,
    pub status: &'static str,
    pub controlled: bool,
    pub hp_text: String,
}

/// One standalone action button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentedOption {
    pub id: OptionId,
    pub title: String,
    pub subtitle: Option<String>,
    pub tags: Vec<OptionTag>,
}

/// One target row inside a target-second bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentedTarget {
    pub id: OptionId,
    pub target_name: String,
    pub tags: Vec<OptionTag>,
}

/// Several options sharing the same weapon/spell against different targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentedBundle {
    pub title: String,
    pub subtitle: Option<String>,
    pub count_label: String,
    pub shared_tags: Vec<OptionTag>,
    pub targets: Vec<PresentedTarget>,
}

/// One item in a rendered option group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupEntry {
    Single(PresentedOption),
    Bundle(PresentedBundle),
}

/// Quick-jump destination on the hero's turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpItem {
    pub label: &'static str,
    pub href: &'static str,
    pub is_end: bool,
}

/// End-turn button words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndTurnCopy {
    pub title: &'static str,
    pub subtitle: String,
}

/// Speed shield shown only when the economy strip is absent, preventing duplicated speed numbers.
pub fn speed_shield(sheet: &HeroSheet) -> Option<String> {
    if sheet.controlled {
        return None;
    }
    sheet.speed_ft.map(|ft| format!("{ft} ft"))
}

/// Clear economy pills stating readiness (`Ready` / `Used`) and remaining feet of movement.
pub fn economy_chips(economy: &Economy, speed_ft: Option<i64>) -> [EconomyChip; 4] {
    let action_state = |label: &'static str, count: u8, full_name: &'static str| {
        let (state, aria_state) = match count {
            0 => ("Used".to_owned(), "Used".to_owned()),
            1 => ("Ready".to_owned(), "Ready".to_owned()),
            n => (format!("{n} left"), format!("{n} left")),
        };
        EconomyChip {
            name: label,
            state,
            spent: count == 0,
            aria_label: format!("{full_name}: {aria_state}"),
            is_move: false,
        }
    };
    let move_left = economy.movement_ft.max(0);
    let move_aria = match speed_ft {
        Some(max_ft) if max_ft > 0 => {
            format!("Movement: {move_left} of {max_ft} ft left")
        }
        _ => format!("Movement: {move_left} ft left"),
    };
    [
        action_state("Action", economy.action, "Action"),
        action_state("Bonus", economy.bonus_action, "Bonus Action"),
        action_state("Reaction", economy.reaction, "Reaction"),
        EconomyChip {
            name: "Move",
            state: format!("{move_left} ft"),
            spent: move_left == 0,
            aria_label: move_aria,
            is_move: true,
        },
    ]
}

/// Formats one hero row in the hero-picker list without redundant words.
pub fn hero_card_copy(hero: &HeroEntry) -> HeroCardCopy {
    let status = if hero.controlled {
        "Claimed"
    } else {
        "Available"
    };
    HeroCardCopy {
        summary: hero.summary.clone(),
        status,
        controlled: hero.controlled,
        hp_text: format!("{}/{} HP", hero.hit_points, hero.maximum),
    }
}

/// Banner words when the battle has ended.
pub fn ended_banner(view: &HandView) -> BannerCopy {
    let title = match view.winner.as_deref() {
        Some("heroes") => "Victory — the heroes win",
        Some("enemies") => "Defeat — the heroes fall",
        Some("draw") => "Battle ends in a draw",
        _ => "Battle complete",
    };
    let note = (view.round > 0).then(|| {
        if view.round == 1 {
            "Finished in 1 round".to_owned()
        } else {
            format!("Finished in {} rounds", view.round)
        }
    });
    BannerCopy {
        title: title.to_owned(),
        note,
        side: None,
        lit: false,
    }
}

/// Banner words while waiting for another combatant (or resolving an animation on the table).
pub fn waiting_banner(view: &HandView, sheet: &HeroSheet) -> BannerCopy {
    match &view.turn {
        Some(turn) if turn.id == sheet.id => BannerCopy {
            title: "Your turn".to_owned(),
            note: Some(round_note(
                view.round,
                "Resolving your action on the table...",
            )),
            side: Some(turn.side),
            lit: true,
        },
        Some(turn) if turn.side == HandSide::Heroes => BannerCopy {
            title: format!("{}'s turn", turn.name),
            note: Some(round_note(
                view.round,
                "Watch the table — your controls unlock on your turn.",
            )),
            side: Some(turn.side),
            lit: false,
        },
        Some(turn) => BannerCopy {
            title: format!("{}'s turn", turn.name),
            note: Some(round_note(view.round, "Enemy acting — watch the table.")),
            side: Some(turn.side),
            lit: false,
        },
        None => BannerCopy {
            title: "Battle starting".to_owned(),
            note: Some("Watch the table — rolling initiative.".to_owned()),
            side: None,
            lit: false,
        },
    }
}

/// Banner words when the hero has an active turn or reaction offer.
pub fn offer_banner(offer: &Offer, round: u32) -> BannerCopy {
    match offer.kind {
        OfferKind::Turn => {
            let has_move = offer.map.as_ref().is_some_and(|map| !map.steps.is_empty());
            let has_actions = offer
                .groups
                .iter()
                .any(|group| group.kind != OptionGroupKind::Turn && !group.options.is_empty());
            let default_note = match (has_actions, has_move) {
                (true, true) => "Choose a move or action below.",
                (true, false) => "Pick an action below, or tap End Turn.",
                (false, true) => "Choose a move below, or tap End Turn.",
                (false, false) => "No actions left — tap End Turn to pass.",
            };
            let note = match offer.prompt.as_deref().map(str::trim) {
                Some(prompt) if !prompt.is_empty() => round_note(round, prompt),
                _ => round_note(round, default_note),
            };
            BannerCopy {
                title: "Your turn".to_owned(),
                note: Some(note),
                side: Some(HandSide::Heroes),
                lit: true,
            }
        }
        OfferKind::Reaction => {
            let note = match offer.prompt.as_deref().map(str::trim) {
                Some(prompt) if !prompt.is_empty() => {
                    let trimmed = prompt.trim_end_matches('.');
                    format!("{trimmed}. Tap a response below.")
                }
                _ => "Tap a response below or skip to save your Reaction.".to_owned(),
            };
            BannerCopy {
                title: "Your reaction".to_owned(),
                note: Some(note),
                side: None,
                lit: true,
            }
        }
    }
}

fn round_note(round: u32, detail: &str) -> String {
    if round > 0 {
        format!("Round {round} \u{00b7} {detail}")
    } else {
        detail.to_owned()
    }
}

/// Unmistakable claim card copy when a phone views an unclaimed hero.
pub fn claim_copy(view: &HandView, sheet: &HeroSheet) -> ClaimCopy {
    let turn_status = if view.phase == HandPhase::Running {
        view.turn
            .as_ref()
            .map(|turn| round_note(view.round, &format!("{}'s turn", turn.name)))
    } else {
        None
    };
    ClaimCopy {
        title: format!("Take control of {}", sheet.name),
        detail: format!(
            concat!(
                "The table is auto-playing {} right now. ",
                "Take control to choose their actions and roll their dice here."
            ),
            sheet.name
        ),
        button_title: format!("Take control of {}", sheet.name),
        button_sub: "Play turns & roll dice from this phone",
        turn_status,
    }
}

/// Self-explanatory dice roll prompt with the dice expression displayed once on the button.
pub fn roll_prompt(roll: &RollAsk) -> RollPromptCopy {
    let trimmed = roll.label.trim();
    let (title, note) = match trimmed.to_ascii_lowercase().as_str() {
        "attack roll" | "attack" => (
            "Attack roll".to_owned(),
            "Roll to hit your target — dice land on the table.",
        ),
        "damage" | "damage roll" => (
            "Damage roll".to_owned(),
            "Roll damage dealt to your target — dice land on the table.",
        ),
        "saving throw" | "save" => (
            "Saving throw".to_owned(),
            "Roll to resist the effect — dice land on the table.",
        ),
        "death saving throw" | "death save" => (
            "Death saving throw".to_owned(),
            "10+ succeeds \u{00b7} 3 fails is fatal — dice land on the table.",
        ),
        "healing" | "healing roll" => (
            "Healing roll".to_owned(),
            "Roll hit points restored — dice land on the table.",
        ),
        "ability check" | "check" => (
            "Ability check".to_owned(),
            "Roll your check — dice land on the table.",
        ),
        "" => (
            "Roll dice".to_owned(),
            "Tap below to roll — dice land on the table.",
        ),
        _ => (
            trimmed.to_owned(),
            "Tap below to roll — dice land on the table.",
        ),
    };
    RollPromptCopy {
        title,
        note,
        button_label: format!("Tap to roll {}", roll.dice),
    }
}

/// Normalizes a roll target string (`"15 to hit: Goblin 2's AC"`) into plain language.
pub fn format_roll_need(need: &str) -> String {
    let trimmed = need.trim();
    if trimmed.starts_with("Needed ") || trimmed.starts_with("Needs ") {
        return trimmed.to_owned();
    }
    if let Some((goal, source)) = trimmed.split_once(": ") {
        format!("Needed {goal} ({source})")
    } else {
        format!("Needed {trimmed}")
    }
}

/// Deduplicated, newest-first feed lines, omitting lines still hidden behind a live roll or
/// already displayed in the `roll_result` card right above the feed.
pub fn visible_feed<'a>(
    feed: &'a [FeedEntry],
    limit: usize,
    before_seq: Option<u64>,
    exclude_seq: Option<u64>,
) -> Vec<&'a FeedEntry> {
    let mut lines: Vec<&'a FeedEntry> = Vec::with_capacity(limit);
    for entry in feed.iter().rev() {
        if before_seq.is_some_and(|seq| entry.seq >= seq) {
            continue;
        }
        if exclude_seq == Some(entry.seq) {
            continue;
        }
        let text = entry.text.trim();
        if text.is_empty() {
            continue;
        }
        if lines
            .last()
            .is_some_and(|previous| previous.text.trim() == text)
        {
            continue;
        }
        lines.push(entry);
        if lines.len() >= limit {
            break;
        }
    }
    lines
}

/// Section heading for an option group.
pub fn group_title(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "Reactions",
        OptionGroupKind::Attack => "Attacks",
        OptionGroupKind::Cast => "Spells",
        OptionGroupKind::Action => "Utility & defense",
        OptionGroupKind::BonusAction => "Bonus actions",
        OptionGroupKind::Feature => "Class features",
        OptionGroupKind::Turn => "End Turn",
    }
}

/// Anchor id for an option group.
pub fn group_id(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "bh-sec-reaction",
        OptionGroupKind::Attack => "bh-sec-attack",
        OptionGroupKind::Cast => "bh-sec-cast",
        OptionGroupKind::Action => "bh-sec-action",
        OptionGroupKind::BonusAction => "bh-sec-bonus",
        OptionGroupKind::Feature => "bh-sec-feature",
        OptionGroupKind::Turn => "bh-sec-end",
    }
}

fn group_href(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "#bh-sec-reaction",
        OptionGroupKind::Attack => "#bh-sec-attack",
        OptionGroupKind::Cast => "#bh-sec-cast",
        OptionGroupKind::Action => "#bh-sec-action",
        OptionGroupKind::BonusAction => "#bh-sec-bonus",
        OptionGroupKind::Feature => "#bh-sec-feature",
        OptionGroupKind::Turn => "#bh-sec-end",
    }
}

fn jump_label(kind: OptionGroupKind) -> &'static str {
    match kind {
        OptionGroupKind::Reaction => "React",
        OptionGroupKind::Attack => "Attacks",
        OptionGroupKind::Cast => "Spells",
        OptionGroupKind::Action => "Defense",
        OptionGroupKind::BonusAction => "Bonus",
        OptionGroupKind::Feature => "Features",
        OptionGroupKind::Turn => "End Turn",
    }
}

/// Quick-jump chips for the hero's turn. Empty when there is only one destination.
pub fn jump_destinations(offer: &Offer) -> Vec<JumpItem> {
    let mut items = Vec::new();
    if offer.map.is_some() {
        items.push(JumpItem {
            label: "Move",
            href: "#bh-sec-map",
            is_end: false,
        });
    }
    for group in &offer.groups {
        if group.kind == OptionGroupKind::Turn || group.options.is_empty() {
            continue;
        }
        items.push(JumpItem {
            label: jump_label(group.kind),
            href: group_href(group.kind),
            is_end: false,
        });
    }
    if items.len() < 2 {
        items.clear();
    }
    items
}

/// Clear words for the End Turn confirmation, listing every unspent turn resource truthfully
/// (Action, Bonus Action, Reaction) instead of mentioning only Action.
pub fn end_turn_copy(economy: &Economy) -> EndTurnCopy {
    let mut unused = Vec::new();
    if economy.action > 0 {
        unused.push("Action");
    }
    if economy.bonus_action > 0 {
        unused.push("Bonus Action");
    }
    if economy.reaction > 0 {
        unused.push("Reaction");
    }
    let subtitle = match unused.as_slice() {
        [only] => format!("Finish your turn \u{00b7} unused {only} will end"),
        [first, second] => {
            format!("Finish your turn \u{00b7} unused {first} and {second} will end")
        }
        [first, second, third] => {
            format!("Finish your turn \u{00b7} unused {first}, {second}, and {third} will end")
        }
        _ if economy.movement_ft > 0 => {
            "Finish your turn and pass to the next combatant".to_owned()
        }
        _ => "All turn actions spent \u{00b7} pass to the next combatant".to_owned(),
    };
    EndTurnCopy {
        title: "End Turn",
        subtitle,
    }
}

/// Plain-language confirmation label for moving to a selected map square.
pub fn move_confirm_words(step: &MapStep) -> String {
    let raw = step.words.trim();
    if let Some(rest) = raw.strip_prefix("Move here (") {
        format!("Move to tile ({rest}")
    } else if let Some(rest) = raw.strip_prefix("Drop here:") {
        format!("Drop to tile:{rest}")
    } else if !raw.is_empty() {
        raw.to_owned()
    } else if let Some(fall_ft) = step.fall_ft {
        format!("Drop to tile: fall {fall_ft} ft (1d6 per 10 ft, prone)")
    } else if step.climb_ft > 0 {
        format!(
            "Move to tile ({} ft, climb +{} ft)",
            step.cost_ft, step.climb_ft
        )
    } else {
        format!("Move to tile ({} ft)", step.cost_ft)
    }
}

/// Plain-language label for moving while dragging a grappled creature.
pub fn move_drag_words(step: &MapStep) -> String {
    format!("Move to tile & drag grappled foe ({} ft)", step.cost_ft)
}

/// Idle prompt under the movement grid before a square is tapped.
pub fn move_idle_hint(has_steps: bool, movement_ft: i64) -> String {
    if !has_steps {
        return "No movement left this turn.".to_owned();
    }
    let left = movement_ft.max(0);
    if left > 0 {
        format!("Tap a green tile to preview a move ({left} ft left).")
    } else {
        "Tap a green tile to preview a move.".to_owned()
    }
}

/// Splits `"Action on Target"` or `"Weapon at Target"` into `(prefix, target)`.
pub fn split_target(label: &str) -> Option<(&str, &str)> {
    label
        .rsplit_once(" on ")
        .or_else(|| label.rsplit_once(" at "))
        .filter(|(action, target)| !action.is_empty() && !target.is_empty())
}

/// Builds standalone options and target-second bundles for one option group.
pub fn group_entries(group: &OptionGroup, speed_ft: Option<i64>) -> Vec<GroupEntry> {
    let mut entries = Vec::new();
    let mut index = 0;
    while index < group.options.len() {
        let current = &group.options[index];
        if let Some((prefix, _)) = split_target(&current.label) {
            let mut end = index + 1;
            while end < group.options.len()
                && split_target(&group.options[end].label).is_some_and(|(other, _)| other == prefix)
            {
                end += 1;
            }
            if end - index >= 2 {
                entries.push(GroupEntry::Bundle(present_bundle(
                    group.kind,
                    prefix,
                    &group.options[index..end],
                    speed_ft,
                )));
                index = end;
                continue;
            }
        }
        entries.push(GroupEntry::Single(present_option(
            group.kind, current, speed_ft,
        )));
        index += 1;
    }
    entries
}

fn present_bundle(
    kind: OptionGroupKind,
    raw_prefix: &str,
    options: &[HandOption],
    speed_ft: Option<i64>,
) -> PresentedBundle {
    let first = &options[0];
    let first_presented = present_option(kind, first, speed_ft);
    let is_ranged = first
        .detail
        .as_deref()
        .is_some_and(|detail| has_token(detail, "ranged"));
    let title = bundle_title(kind, raw_prefix, is_ranged);
    let shared_tags: Vec<OptionTag> = first_presented
        .tags
        .iter()
        .filter(|tag| tag.tone == TagTone::Cost || tag.text == "Cantrip")
        .cloned()
        .collect();
    let subtitle = bundle_subtitle(kind, raw_prefix, speed_ft);
    let targets = options
        .iter()
        .map(|option| {
            let presented = present_option(kind, option, speed_ft);
            let target_name = split_target(&option.label)
                .map_or(option.label.as_str(), |(_, target)| target)
                .to_owned();
            let tags = presented
                .tags
                .into_iter()
                .filter(|tag| {
                    !shared_tags
                        .iter()
                        .any(|shared| shared.text.eq_ignore_ascii_case(&tag.text))
                })
                .collect();
            PresentedTarget {
                id: option.id,
                target_name,
                tags,
            }
        })
        .collect();
    PresentedBundle {
        title,
        subtitle,
        count_label: format!("{} targets", options.len()),
        shared_tags,
        targets,
    }
}

fn bundle_title(kind: OptionGroupKind, raw_prefix: &str, is_ranged: bool) -> String {
    let prefix = raw_prefix.trim();
    match kind {
        OptionGroupKind::Cast => {
            if starts_with_ignore_case(prefix, "Cast ") {
                prefix.to_owned()
            } else {
                format!("Cast {prefix}")
            }
        }
        OptionGroupKind::Attack | OptionGroupKind::BonusAction => {
            if starts_with_ignore_case(prefix, "Throw ")
                || starts_with_ignore_case(prefix, "Cleave ")
                || starts_with_ignore_case(prefix, "Shoot ")
                || starts_with_ignore_case(prefix, "Attack ")
                || starts_with_ignore_case(prefix, "Strike ")
                || starts_with_ignore_case(prefix, "Cast ")
            {
                prefix.to_owned()
            } else if is_ranged {
                format!("Shoot {prefix}")
            } else {
                format!("Attack with {prefix}")
            }
        }
        _ => prefix.to_owned(),
    }
}

fn bundle_subtitle(
    kind: OptionGroupKind,
    raw_prefix: &str,
    speed_ft: Option<i64>,
) -> Option<String> {
    if kind == OptionGroupKind::Cast {
        return spell_hint(raw_prefix).map(str::to_owned);
    }
    feature_hint(raw_prefix, speed_ft)
}

/// Converts a raw server [`HandOption`] into a crystal-clear button title, plain-English subtitle,
/// and deduplicated tags with consistent cost labeling.
pub fn present_option(
    kind: OptionGroupKind,
    option: &HandOption,
    speed_ft: Option<i64>,
) -> PresentedOption {
    let raw_label = option.label.trim();
    let raw_detail = option.detail.as_deref().unwrap_or("").trim();
    let is_ranged = has_token(raw_detail, "ranged");

    let (title, subtitle, absorbed_detail) =
        describe_action(kind, raw_label, raw_detail, is_ranged, speed_ft);

    let mut tags = parse_detail_tags(raw_detail, absorbed_detail.as_deref(), &title);
    ensure_economy_cost_tag(kind, raw_label, &mut tags);
    dedup_tags(&mut tags, &title, subtitle.as_deref());

    PresentedOption {
        id: option.id,
        title,
        subtitle,
        tags,
    }
}

fn describe_action(
    kind: OptionGroupKind,
    label: &str,
    detail: &str,
    is_ranged: bool,
    speed_ft: Option<i64>,
) -> (String, Option<String>, Option<String>) {
    if label.eq_ignore_ascii_case("Let it pass") {
        return (
            "Skip reaction".to_owned(),
            Some("Save your Reaction for later this round".to_owned()),
            None,
        );
    }
    if label.eq_ignore_ascii_case("End turn") {
        return (
            "End Turn".to_owned(),
            Some("Finish your turn and pass to the next combatant".to_owned()),
            None,
        );
    }
    if let Some(weapon) = label.strip_prefix("Opportunity attack with ") {
        if let Some(target) = detail.strip_prefix("at ") {
            return (
                format!("Opportunity attack {target} with {weapon}"),
                Some(format!("Strike as {target} leaves your reach")),
                Some(detail.to_owned()),
            );
        }
        return (
            label.to_owned(),
            Some("Strike a foe leaving your reach".to_owned()),
            None,
        );
    }
    if let Some(weapon) = label.strip_prefix("Readied attack with ") {
        if let Some(target) = detail.strip_prefix("at ") {
            return (
                format!("Readied attack {target} with {weapon}"),
                Some(format!("Unleash your readied strike on {target}")),
                Some(detail.to_owned()),
            );
        }
        return (
            label.to_owned(),
            Some("Unleash your readied strike".to_owned()),
            None,
        );
    }
    if label.eq_ignore_ascii_case("Dash") {
        let sub = match speed_ft {
            Some(ft) if ft > 0 => format!("Gain +{ft} ft movement this turn"),
            _ => "Double your movement speed this turn".to_owned(),
        };
        return ("Dash".to_owned(), Some(sub), None);
    }
    if label.eq_ignore_ascii_case("Disengage") {
        return (
            "Disengage".to_owned(),
            Some("Move safely without provoking opportunity attacks".to_owned()),
            None,
        );
    }
    if label.eq_ignore_ascii_case("Dodge") {
        return (
            "Dodge".to_owned(),
            Some("Foes attack you with Disadvantage until your next turn".to_owned()),
            None,
        );
    }
    if label.eq_ignore_ascii_case("Hide") {
        return (
            "Hide".to_owned(),
            Some("Roll Stealth to become unseen by enemies".to_owned()),
            None,
        );
    }
    if label.eq_ignore_ascii_case("Search") {
        return (
            "Search".to_owned(),
            Some("Roll to spot hidden foes or details nearby".to_owned()),
            None,
        );
    }
    if label.eq_ignore_ascii_case("Escape") {
        return (
            "Escape grapple".to_owned(),
            Some("Try to break free from being grappled".to_owned()),
            None,
        );
    }
    if label.eq_ignore_ascii_case("Stand up") {
        let sub = match speed_ft {
            Some(ft) if ft > 0 => format!("End Prone (costs {} ft of movement)", ft / 2),
            _ => "End Prone (costs half your speed)".to_owned(),
        };
        return (
            "Stand up".to_owned(),
            Some(sub),
            Some("half your speed".to_owned()),
        );
    }
    if label.eq_ignore_ascii_case("Drop prone") {
        return (
            "Drop prone".to_owned(),
            Some("Lie flat (ranged foes have Disadvantage; melee has Advantage)".to_owned()),
            None,
        );
    }
    if let Some(target) = label.strip_prefix("Help against ") {
        return (
            label.to_owned(),
            Some(format!(
                "Give an ally Advantage on their next attack against {target}"
            )),
            Some("an ally's next attack has Advantage".to_owned()),
        );
    }
    if let Some(target) = label.strip_prefix("Stabilize ") {
        return (
            label.to_owned(),
            Some(format!(
                "Stop {target} from making death saves (DC 10 Medicine)"
            )),
            None,
        );
    }
    if let Some(target) = label.strip_prefix("Wake ") {
        return (
            label.to_owned(),
            Some(format!("Rouse {target} from sleep or unconsciousness")),
            None,
        );
    }
    if let Some(target) = label.strip_prefix("Pull off ") {
        return (
            label.to_owned(),
            Some(format!("Detach {target} from yourself")),
            None,
        );
    }
    if let Some(weapon) = label.strip_prefix("Ready ") {
        return (
            format!("Ready {weapon}"),
            Some("Prepare to strike the first foe entering your reach".to_owned()),
            Some("strike a foe that enters your reach".to_owned()),
        );
    }
    if let Some(target) = label.strip_prefix("Grapple ") {
        return (
            label.to_owned(),
            Some(format!(
                "Grab {target} so their speed becomes 0 (Unarmed Strike)"
            )),
            Some("Unarmed Strike".to_owned()),
        );
    }
    if let Some(rest) = label.strip_prefix("Shove ") {
        if let Some(target) = rest.strip_suffix(" 5 ft away") {
            return (
                format!("Shove {target} back 5 ft"),
                Some(format!("Push {target} one tile away (Unarmed Strike)")),
                Some("Unarmed Strike".to_owned()),
            );
        }
        if let Some(target) = rest.strip_suffix(" prone") {
            return (
                label.to_owned(),
                Some(format!("Knock {target} to the ground (Unarmed Strike)")),
                Some("Unarmed Strike".to_owned()),
            );
        }
    }
    if kind == OptionGroupKind::Cast {
        let spell_base = split_target(label).map_or(label, |(prefix, _)| prefix);
        let title = if starts_with_ignore_case(label, "Cast ") {
            label.to_owned()
        } else {
            format!("Cast {label}")
        };
        return (title, spell_hint(spell_base).map(str::to_owned), None);
    }
    if matches!(kind, OptionGroupKind::Attack | OptionGroupKind::BonusAction)
        && let Some((weapon, target)) = label.rsplit_once(" at ")
        && !weapon.is_empty()
        && !target.is_empty()
    {
        if starts_with_ignore_case(weapon, "Throw ")
            || starts_with_ignore_case(weapon, "Cleave ")
            || starts_with_ignore_case(weapon, "Shoot ")
            || starts_with_ignore_case(weapon, "Attack ")
            || starts_with_ignore_case(weapon, "Strike ")
        {
            return (label.to_owned(), None, None);
        }
        let verb = if is_ranged { "Shoot" } else { "Attack" };
        let title = if is_ranged {
            format!("{verb} {weapon} at {target}")
        } else {
            format!("{verb} {target} with {weapon}")
        };
        return (title, None, None);
    }
    if let Some(hint) = feature_hint(label, speed_ft) {
        return (label.to_owned(), Some(hint), None);
    }
    if kind == OptionGroupKind::Reaction
        && let Some(hint) = spell_hint(label)
    {
        let title = if starts_with_ignore_case(label, "Cast ") {
            label.to_owned()
        } else {
            format!("Cast {label}")
        };
        return (title, Some(hint.to_owned()), None);
    }
    (label.to_owned(), None, None)
}

fn spell_hint(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "shield" => Some("Add +5 AC against the incoming attack until your next turn"),
        "counterspell" => Some("Try to interrupt an enemy's spell as it is cast"),
        "absorb elements" => Some("Gain resistance to incoming elemental damage"),
        "healing word" => Some("Restore hit points to an ally at range"),
        "cure wounds" => Some("Restore hit points to a creature you touch"),
        "bless" => Some("Allies add 1d4 to attacks and saving throws"),
        "magic missile" => Some("Fire unerring force darts that automatically hit"),
        "guiding bolt" => Some("Radiant strike; next attack against the target has Advantage"),
        "sacred flame" => Some("Radiant flame from above (DEX save; ignores cover)"),
        "fireball" => Some("Explosive 20-ft sphere of fire (DEX save for half)"),
        "misty step" => Some("Teleport up to 30 ft to an open space"),
        _ => None,
    }
}

fn feature_hint(label: &str, speed_ft: Option<i64>) -> Option<String> {
    let base = label
        .split_once(" on ")
        .map_or(label, |(head, _)| head)
        .trim();
    let lower = base.to_ascii_lowercase();
    if lower == "cunning action: dash" {
        let sub = match speed_ft {
            Some(ft) if ft > 0 => format!("Gain +{ft} ft movement this turn"),
            _ => "Double your movement speed this turn".to_owned(),
        };
        return Some(sub);
    }
    let text = match lower.as_str() {
        "cunning action: disengage" => "Move safely without provoking opportunity attacks",
        "cunning action: hide" => "Roll Stealth to become unseen by enemies",
        "second wind" => "Regain hit points to stay in the fight",
        "action surge" => "Gain one extra Action this turn",
        "rage" => "Take half physical damage and deal bonus melee damage",
        "reckless attack" => "Gain Advantage on melee attacks; foes gain Advantage on you",
        "lay on hands" => "Restore hit points from your healing pool",
        "bardic inspiration" => "Grant an ally a bonus die for an upcoming roll",
        "flurry of blows" => "Make extra Unarmed Strikes",
        "patient defense" => "Take Disengage or Dodge to protect yourself",
        "step of the wind" => "Dash or Disengage for extra mobility",
        "uncanny dodge" => "Halve damage from an incoming attack",
        "deflect attacks" => "Reduce damage from an incoming attack",
        "wild shape" => "Transform into a beast form",
        _ => return None,
    };
    Some(text.to_owned())
}

fn parse_detail_tags(detail: &str, absorbed: Option<&str>, title: &str) -> Vec<OptionTag> {
    if detail.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = detail
        .split(", ")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let mut tags = Vec::new();
    let mut index = 0;
    while index < parts.len() {
        let part = parts[index];
        if absorbed.is_some_and(|used| used.eq_ignore_ascii_case(part)) {
            index += 1;
            continue;
        }
        // Handle `"level N, free use"` split across two comma segments.
        if let Some(level) = part.strip_prefix("level ")
            && level.chars().all(|c| c.is_ascii_digit())
            && parts
                .get(index + 1)
                .is_some_and(|next| next.eq_ignore_ascii_case("free use"))
        {
            tags.push(OptionTag {
                text: format!("Lv {level} \u{00b7} Free cast"),
                tone: TagTone::Good,
            });
            index += 2;
            continue;
        }
        if let Some(tag) = normalize_tag(part, title) {
            tags.push(tag);
        }
        index += 1;
    }
    tags
}

fn normalize_tag(part: &str, title: &str) -> Option<OptionTag> {
    let lower = part.to_ascii_lowercase();
    if lower == "advantage" {
        return Some(OptionTag {
            text: "Advantage".to_owned(),
            tone: TagTone::Good,
        });
    }
    if lower == "disadvantage" {
        return Some(OptionTag {
            text: "Disadvantage".to_owned(),
            tone: TagTone::Bad,
        });
    }
    if lower == "action" {
        return Some(OptionTag {
            text: "Action".to_owned(),
            tone: TagTone::Cost,
        });
    }
    if lower == "bonus action" {
        return Some(OptionTag {
            text: "Bonus Action".to_owned(),
            tone: TagTone::Cost,
        });
    }
    if lower == "reaction" {
        return Some(OptionTag {
            text: "Reaction".to_owned(),
            tone: TagTone::Cost,
        });
    }
    if lower == "cantrip" {
        return Some(OptionTag {
            text: "Cantrip".to_owned(),
            tone: TagTone::Info,
        });
    }
    if lower == "ranged" {
        if starts_with_ignore_case(title, "Shoot ") || starts_with_ignore_case(title, "Throw ") {
            return None;
        }
        return Some(OptionTag {
            text: "Ranged".to_owned(),
            tone: TagTone::Info,
        });
    }
    if lower == "nick" {
        return Some(OptionTag {
            text: "Nick (free off-hand)".to_owned(),
            tone: TagTone::Good,
        });
    }
    if lower.ends_with(" cover") {
        return Some(OptionTag {
            text: capitalise_first(part),
            tone: TagTone::Bad,
        });
    }
    if let Some(level) = lower
        .strip_prefix("level ")
        .and_then(|rest| rest.strip_suffix(" slot"))
    {
        return Some(OptionTag {
            text: format!("Spell Slot Lv {level}"),
            tone: TagTone::Cost,
        });
    }
    if let Some(rest) = lower.strip_prefix("uses ")
        && (rest.contains("charge") || rest.contains("use"))
    {
        return Some(OptionTag {
            text: rest.to_owned(),
            tone: TagTone::Cost,
        });
    }
    if let Some(rest) = lower.strip_prefix("catches ") {
        return format_area_counts(rest);
    }
    Some(OptionTag {
        text: part.to_owned(),
        tone: TagTone::Info,
    })
}

fn format_area_counts(rest: &str) -> Option<OptionTag> {
    let (foes_part, allies_part) = rest.split_once(" and ")?;
    let foes: u32 = foes_part.split_whitespace().next()?.parse().ok()?;
    let allies: u32 = allies_part.split_whitespace().next()?.parse().ok()?;
    let foe_word = if foes == 1 { "foe" } else { "foes" };
    let ally_word = if allies == 1 { "ally" } else { "allies" };
    match (foes, allies) {
        (0, 0) => None,
        (f, 0) => Some(OptionTag {
            text: format!("Hits {f} {foe_word}"),
            tone: TagTone::Good,
        }),
        (0, a) => Some(OptionTag {
            text: format!("Affects {a} {ally_word}"),
            tone: TagTone::Info,
        }),
        (f, a) => Some(OptionTag {
            text: format!("Hits {f} {foe_word}, {a} {ally_word}"),
            tone: TagTone::Info,
        }),
    }
}

fn ensure_economy_cost_tag(kind: OptionGroupKind, raw_label: &str, tags: &mut Vec<OptionTag>) {
    let has_turn_cost = tags.iter().any(|tag| {
        tag.text.eq_ignore_ascii_case("Action")
            || tag.text.eq_ignore_ascii_case("Bonus Action")
            || tag.text.eq_ignore_ascii_case("Reaction")
            || tag.text.eq_ignore_ascii_case("Movement")
            || tag.text.starts_with("Nick")
    });
    if has_turn_cost {
        return;
    }
    let cost = match kind {
        OptionGroupKind::BonusAction => Some(("Bonus Action", TagTone::Cost)),
        OptionGroupKind::Reaction if !raw_label.eq_ignore_ascii_case("Let it pass") => {
            Some(("Reaction", TagTone::Cost))
        }
        OptionGroupKind::Action if raw_label.eq_ignore_ascii_case("Stand up") => {
            Some(("Movement", TagTone::Cost))
        }
        OptionGroupKind::Action if raw_label.eq_ignore_ascii_case("Drop prone") => {
            Some(("Free", TagTone::Info))
        }
        OptionGroupKind::Action | OptionGroupKind::Attack | OptionGroupKind::Cast => {
            Some(("Action", TagTone::Cost))
        }
        _ => None,
    };
    if let Some((text, tone)) = cost {
        tags.insert(
            0,
            OptionTag {
                text: text.to_owned(),
                tone,
            },
        );
    }
}

fn tag_repeats_subtitle(tag_text: &str, subtitle: &str) -> bool {
    let tag_lower = tag_text.to_ascii_lowercase();
    let sub_lower = subtitle.to_ascii_lowercase();
    if sub_lower == tag_lower || sub_lower.contains(&tag_lower) {
        return true;
    }
    let words: Vec<&str> = tag_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| word.len() >= 4)
        .collect();
    if words.len() >= 2 {
        let shared = words
            .iter()
            .filter(|word| sub_lower.contains(**word))
            .count();
        if shared >= 2 || shared == words.len() {
            return true;
        }
    }
    false
}

fn dedup_tags(tags: &mut Vec<OptionTag>, title: &str, subtitle: Option<&str>) {
    let mut kept: Vec<OptionTag> = Vec::with_capacity(tags.len());
    for tag in tags.drain(..) {
        if kept
            .iter()
            .any(|existing| existing.text.eq_ignore_ascii_case(&tag.text))
        {
            continue;
        }
        if tag.tone == TagTone::Info {
            let duplicate_title = title.eq_ignore_ascii_case(&tag.text);
            let duplicate_sub = subtitle.is_some_and(|sub| tag_repeats_subtitle(&tag.text, sub));
            if duplicate_title || duplicate_sub {
                continue;
            }
        }
        kept.push(tag);
    }
    // Order cost tags first, then good/bad modifiers, then info.
    kept.sort_by_key(|tag| match tag.tone {
        TagTone::Cost => 0_u8,
        TagTone::Good | TagTone::Bad => 1,
        TagTone::Info => 2,
    });
    *tags = kept;
}

fn has_token(detail: &str, target: &str) -> bool {
    detail
        .split(", ")
        .map(str::trim)
        .any(|part| part.eq_ignore_ascii_case(target))
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn capitalise_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// Concise text for an opening turn-order entry.
pub fn opening_order_line(name: &str, initiative: Option<i64>) -> Cow<'_, str> {
    match initiative {
        Some(total) => Cow::Owned(format!("{name} \u{00b7} Initiative {total}")),
        None => Cow::Borrowed(name),
    }
}
