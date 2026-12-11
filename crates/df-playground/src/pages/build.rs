//! The phone's hero build after Lock in (`planning/phone-and-creation.md` P3): the quick hero
//! with its review sheet, and "Go deeper" into each part (background, ability scores, skills,
//! languages, equipment, the species' own choices), each with its one-line "because".
//!
//! Decided here from the host's `CreationView`, so native tests cover what each screen shows and
//! what each tap sends; the browser only draws it. A tap carries a `BuildTap` as its action. A
//! pick is a slot and an option id; a standard-array score taken from another ability swaps the
//! two; a multi-slot choice (skills, languages) fills its first empty slot. Every number shown is
//! the host's.

use super::creation::{BuildGroup, BuildOption, BuildState, CreationView};
use super::wire::HeroSheetView;
use crate::phone_kit::PhonePanels;
use crate::phone_kit::page::{Block, Chip, Mark, PickCard, Row, Stat};
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, LoadingState, PhoneHeader, PillTone};

/// The prefix of a build tap's action.
const BUILD_PREFIX: &str = "build:";
/// The standard array's slots take each score once, so a score taken swaps (SRD p. 21).
const STANDARD_ARRAY: &str = "standard-array";
const POINT_BUY: &str = "point-buy";
const POINT_BUY_BUDGET: i32 = 27;
const ABILITY_METHOD: &str = "ability-method";
const ABILITY_SCORES: &str = "ability-scores";
const INCREASES: &str = "increases";
const INCREASE_TWO: &str = "increase-two";
const INCREASE_ONE: &str = "increase-one";
/// The field ids for the backstory editor (optional steering prompt, quick-hit, and detailed).
pub const BACKSTORY_PROMPT_FIELD_ID: &str = "ph-build-backstory-prompt";
pub const BACKSTORY_QUICK_FIELD_ID: &str = "ph-build-backstory-quick";
pub const BACKSTORY_DETAILS_FIELD_ID: &str = "ph-build-backstory-details";
/// The field id for tying a saved hero to an account identifier.
pub const ACCOUNT_FIELD_ID: &str = "ph-build-account-id";

/// A part of the build "Go deeper" opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildPart {
    Background,
    Backstory,
    Abilities,
    Skills,
    Languages,
    Equipment,
    Species,
    /// What the class asks for: Expertise, weapon masteries, cantrips and a spellbook.
    Class,
}

impl BuildPart {
    pub const ALL: [Self; 8] = [
        Self::Background,
        Self::Backstory,
        Self::Abilities,
        Self::Skills,
        Self::Languages,
        Self::Equipment,
        Self::Species,
        Self::Class,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Backstory => "backstory",
            Self::Abilities => "abilities",
            Self::Skills => "skills",
            Self::Languages => "languages",
            Self::Equipment => "equipment",
            Self::Species => "species",
            Self::Class => "class",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Backstory => "Backstory",
            Self::Abilities => "Ability scores",
            Self::Skills => "Skills and tools",
            Self::Languages => "Languages and outlook",
            Self::Equipment => "Equipment",
            Self::Species => "Your people",
            Self::Class => "Class features",
        }
    }

    /// The part a group of the build belongs to; none for the species and class the look studio
    /// chose.
    fn of(group: &str) -> Option<Self> {
        Some(match group {
            "species" | "class" => return None,
            "background"
            | "gaming-set"
            | "background-cantrips"
            | "background-spell"
            | "background-casting-ability" => Self::Background,
            ABILITY_METHOD | ABILITY_SCORES | "ability-increase" | "increases" => Self::Abilities,
            "class-skills" | "instruments" | "monk-tool" => Self::Skills,
            "languages" | "alignment" => Self::Languages,
            "class-equipment" | "background-equipment" => Self::Equipment,
            "fighting-style" | "expertise" | "weapon-mastery" | "rogue-language" | "cantrips"
            | "spellbook" | "prepared-spells" | "divine-order" | "primal-order" | "invocation"
            | "tome-cantrips" | "tome-rituals" => Self::Class,
            _ => Self::Species,
        })
    }
}

/// A tap of the build screens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildTap {
    /// Open a part, or the review sheet (`None`).
    Open(Option<BuildPart>),
    /// Set these picks and clear these slots, then the rest is filled.
    Pick {
        set: Vec<(String, String)>,
        clear: Vec<String>,
    },
    Surprise,
    Submit,
    EditLook,
    SwitchHero,
    SaveBackstory,
    GenerateBackstory,
    ResetBackstory,
    PromoteBackstory,
    ResetHeroToBase,
    LinkAccount,
    GeneratePack,
}

impl BuildTap {
    pub fn action(&self) -> String {
        let body = match self {
            Self::Open(None) => "open".to_owned(),
            Self::Open(Some(part)) => format!("open-{}", part.key()),
            Self::Pick { set, clear } => {
                let set: Vec<String> = set
                    .iter()
                    .map(|(slot, option)| format!("{slot}={option}"))
                    .collect();
                format!("pick:{};{}", set.join(","), clear.join(","))
            }
            Self::Surprise => "surprise".to_owned(),
            Self::Submit => "submit".to_owned(),
            Self::EditLook => "edit-look".to_owned(),
            Self::SwitchHero => "switch-hero".to_owned(),
            Self::SaveBackstory => "backstory-save".to_owned(),
            Self::GenerateBackstory => "backstory-generate".to_owned(),
            Self::ResetBackstory => "backstory-reset".to_owned(),
            Self::PromoteBackstory => "backstory-promote".to_owned(),
            Self::ResetHeroToBase => "hero-reset".to_owned(),
            Self::LinkAccount => "account-link".to_owned(),
            Self::GeneratePack => "pack-generate".to_owned(),
        };
        format!("{BUILD_PREFIX}{body}")
    }

    /// The tap an action string names, or `None` when it is something else's.
    pub fn from_action(action: &str) -> Option<Self> {
        let body = action.strip_prefix(BUILD_PREFIX)?;
        match body {
            "open" => return Some(Self::Open(None)),
            "surprise" => return Some(Self::Surprise),
            "submit" => return Some(Self::Submit),
            "edit-look" => return Some(Self::EditLook),
            "switch-hero" => return Some(Self::SwitchHero),
            "backstory-save" => return Some(Self::SaveBackstory),
            "backstory-generate" => return Some(Self::GenerateBackstory),
            "backstory-reset" => return Some(Self::ResetBackstory),
            "backstory-promote" => return Some(Self::PromoteBackstory),
            "hero-reset" => return Some(Self::ResetHeroToBase),
            "account-link" => return Some(Self::LinkAccount),
            "pack-generate" => return Some(Self::GeneratePack),
            _ => {}
        }
        if let Some(part) = body.strip_prefix("open-") {
            return BuildPart::ALL
                .into_iter()
                .find(|known| known.key() == part)
                .map(|part| Self::Open(Some(part)));
        }
        let (set, clear) = body.strip_prefix("pick:")?.split_once(';')?;
        let set = set
            .split(',')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                pair.split_once('=')
                    .map(|(slot, option)| (slot.to_owned(), option.to_owned()))
            })
            .collect::<Option<Vec<_>>>()?;
        let clear = clear
            .split(',')
            .filter(|slot| !slot.is_empty())
            .map(str::to_owned)
            .collect();
        Some(Self::Pick { set, clear })
    }
}

/// Local draft text for the backstory editor so redraws, busy states, errors, and background
/// polls never wipe what the player is typing or just typed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackstoryDraft {
    pub prompt: String,
    pub quick: Option<String>,
    pub details: Option<String>,
}

/// Which long-running backstory action is currently in flight, so button labels stay accurate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildBusyAction {
    SaveBackstory,
    GenerateBackstory,
    Other,
}

/// What the phone keeps of the build screens: the part open, whether a step is on its way, the
/// last refusal or confirmation notice, and unsaved backstory drafts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BuildUi {
    pub part: Option<BuildPart>,
    pub busy: bool,
    pub busy_action: Option<BuildBusyAction>,
    pub problem: Option<String>,
    pub notice: Option<String>,
    pub backstory_draft: BackstoryDraft,
}

/// Everything the build screens are drawn from.
#[derive(Debug, Clone, Copy)]
pub struct BuildInput<'a> {
    /// None until the host answered.
    pub view: Option<&'a CreationView>,
    pub ui: &'a BuildUi,
    /// The room's picture behind the screen.
    pub scene: Option<&'a str>,
}

fn button(label: &str, kind: ButtonKind, tap: &BuildTap, enabled: bool) -> ButtonSpec {
    ButtonSpec {
        label: label.to_owned(),
        kind,
        enabled,
        reason: None,
        action: Some(tap.action()),
    }
}

fn notice(tone: PillTone, text: &str) -> Block {
    Block::Notice {
        tone,
        text: text.to_owned(),
    }
}

fn signed(value: i64) -> String {
    format!("{value:+}")
}

/// The words for a title id: `high-elf` reads "High Elf".
fn titled(id: &str) -> String {
    id.split('-')
        .map(|word| {
            let mut characters = word.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The label of `option` in `group`, or the option id in words.
fn option_label(group: Option<&BuildGroup>, option: &str) -> String {
    group
        .and_then(|group| group.options.iter().find(|known| known.id == option))
        .map_or_else(|| titled(option), |known| known.label.clone())
}

fn group<'v>(view: &'v CreationView, id: &str) -> Option<&'v BuildGroup> {
    view.groups.iter().find(|group| group.id == id)
}

/// The picks of `group`, in slot order, as their labels.
fn picked(view: &CreationView, id: &str) -> Vec<String> {
    let Some(found) = group(view, id) else {
        return Vec::new();
    };
    found
        .slots
        .iter()
        .filter_map(|slot| view.picks.get(slot))
        .map(|option| option_label(Some(found), option))
        .collect()
}

/// The screen of the build: loading, the review sheet, or the part open.
pub fn build_panels(input: &BuildInput<'_>) -> PhonePanels {
    let Some(view) = input.view else {
        if let Some(problem) = &input.ui.problem {
            return PhonePanels {
                scene: input.scene.map(str::to_owned),
                blocks: vec![notice(PillTone::Warn, problem)],
                ..PhonePanels::default()
            };
        }
        return PhonePanels {
            scene: input.scene.map(str::to_owned),
            loading: Some(LoadingState {
                text: "Getting your hero ready".to_owned(),
            }),
            ..PhonePanels::default()
        };
    };
    let header = view.hero.as_ref().map(|hero| PhoneHeader {
        name: hero.name.clone(),
        subtitle: Some(format!(
            "{} {}: your build",
            titled(&hero.species),
            titled(&hero.class)
        )),
        portrait: hero.portrait.clone(),
        hp: None,
    });
    let mut blocks = Vec::new();
    if let Some(problem) = &input.ui.problem {
        blocks.push(notice(PillTone::Warn, problem));
    } else if let Some(info) = &input.ui.notice {
        blocks.push(notice(PillTone::Good, info));
    }
    let buttons = match input.ui.part {
        None => review(view, input.ui, &mut blocks),
        Some(BuildPart::Backstory) => backstory_blocks(view, input.ui, &mut blocks),
        Some(part) => part_blocks(view, input.ui, part, &mut blocks),
    };
    PhonePanels {
        scene: input.scene.map(str::to_owned),
        header,
        buttons,
        blocks,
        ..PhonePanels::default()
    }
}

/// The value of a review line, or what it waits for.
fn line_value(values: Vec<String>) -> String {
    if values.is_empty() {
        "Not chosen yet".to_owned()
    } else {
        values.join(", ")
    }
}

/// Strips an option letter prefix like `"A: "` from an equipment summary and replaces the
/// placeholder `"the tool you chose"` with the hero's chosen tool when available.
fn clean_equipment_pick(view: &CreationView, raw: &str) -> String {
    let trimmed = raw
        .strip_prefix("A: ")
        .or_else(|| raw.strip_prefix("B: "))
        .or_else(|| raw.strip_prefix("C: "))
        .unwrap_or(raw);
    if !trimmed.contains("the tool you chose") {
        return trimmed.to_owned();
    }
    let chosen_tool = ["gaming-set", "instruments", "monk-tool"]
        .into_iter()
        .flat_map(|id| picked(view, id))
        .collect::<Vec<_>>()
        .join(", ");
    if chosen_tool.is_empty() {
        trimmed.to_owned()
    } else {
        trimmed.replace("the tool you chose", &chosen_tool)
    }
}

/// The review line of a part made of several groups: each group's picks on its own line under its
/// own label ("Spellbook: ...\nPrepared spells (four from your spellbook): ..."), so a pick one
/// group makes from another's (a prepared spell is a spellbook spell) reads as what it is, never
/// as the same spell listed twice.
fn groups_line(view: &CreationView, part: BuildPart) -> String {
    let chosen: Vec<String> = view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
        .filter_map(|group| {
            let picks: Vec<String> = picked(view, &group.id)
                .into_iter()
                .map(|pick| {
                    if part == BuildPart::Equipment {
                        clean_equipment_pick(view, &pick)
                    } else {
                        pick
                    }
                })
                .collect();
            (!picks.is_empty()).then(|| format!("{}: {}", group.label, picks.join(", ")))
        })
        .collect();
    if chosen.is_empty() {
        line_value(chosen)
    } else {
        chosen.join("\n")
    }
}

fn review_row(view: &CreationView, part: BuildPart, value: String, because: &str) -> Row {
    let waiting = view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
        .any(|group| {
            group
                .slots
                .iter()
                .any(|slot| !view.picks.contains_key(slot))
        });
    Row {
        label: part.title().to_owned(),
        value: Some(value),
        because: Some(because.to_owned()),
        change: Some("Change".to_owned()),
        mark: waiting.then(|| Mark {
            text: "To choose".to_owned(),
            tone: PillTone::Warn,
        }),
        picture: None,
        action: Some(BuildTap::Open(Some(part)).action()),
    }
}

/// Background review summary: the chosen background alone when there are no sub-choices, or the
/// background plus any sub-choices (gaming set, Magic Initiate spells) on separate lines.
fn background_line(view: &CreationView) -> String {
    let base = line_value(picked(view, "background"));
    let extras: Vec<String> = view
        .groups
        .iter()
        .filter(|group| {
            group.id != "background" && BuildPart::of(&group.id) == Some(BuildPart::Background)
        })
        .filter_map(|group| {
            let picks = picked(view, &group.id);
            (!picks.is_empty()).then(|| format!("{}: {}", group.label, picks.join(", ")))
        })
        .collect();
    if extras.is_empty() {
        base
    } else {
        let mut lines = Vec::with_capacity(1 + extras.len());
        lines.push(base);
        lines.extend(extras);
        lines.join("\n")
    }
}

/// Skills and tools review summary: trained skills, plus tool proficiencies on a second line when
/// the hero has any.
fn skills_and_tools_line(view: &CreationView) -> String {
    let skills = view.sheet.as_ref().map_or_else(Vec::new, |sheet| {
        sheet
            .skills
            .iter()
            .filter(|skill| skill.source.is_some())
            .map(|skill| format!("{} {}", skill.name, signed(i64::from(skill.bonus))))
            .collect()
    });
    let tools = view
        .sheet
        .as_ref()
        .map(|sheet| sheet.tools.clone())
        .unwrap_or_default();
    if tools.is_empty() {
        line_value(skills)
    } else if skills.is_empty() {
        format!("Tools: {}", tools.join(", "))
    } else {
        format!("Skills: {}\nTools: {}", skills.join(", "), tools.join(", "))
    }
}

fn scores_line(sheet: Option<&HeroSheetView>) -> String {
    sheet.map_or_else(
        || "Not chosen yet".to_owned(),
        |sheet| {
            sheet
                .abilities
                .iter()
                .map(|ability| format!("{}\u{00A0}{}", ability.key.to_uppercase(), ability.score))
                .collect::<Vec<_>>()
                .join("  ")
        },
    )
}

/// The currently selected option of `group_id`, when the group has a single slot and a pick.
fn selected_option<'v>(view: &'v CreationView, group_id: &str) -> Option<&'v BuildOption> {
    let found = group(view, group_id)?;
    let slot = found.slots.first()?;
    let chosen = view.picks.get(slot)?;
    found.options.iter().find(|option| &option.id == chosen)
}

/// The review sheet: the numbers, each part as a line to change, what is not in play yet, and
/// sticky Surprise me and I'm ready buttons.
fn review(view: &CreationView, ui: &BuildUi, blocks: &mut Vec<Block>) -> Vec<ButtonSpec> {
    blocks.push(Block::Heading {
        text: "Your hero".to_owned(),
        caption: Some(
            "A quick hero, ready to play. Tap any line to change it; the rest stays.".to_owned(),
        ),
    });
    if let Some(sheet) = &view.sheet {
        blocks.push(Block::Stats {
            stats: vec![
                stat("Hit points", sheet.hit_points.to_string(), None),
                stat(
                    "Armor Class",
                    sheet.armor_class.to_string(),
                    Some(sheet.armor_note.clone()),
                ),
                stat("Initiative", signed(i64::from(sheet.initiative)), None),
                stat(
                    "Speed",
                    sheet
                        .speed_feet
                        .map_or_else(|| "Not in play yet".to_owned(), |feet| format!("{feet} ft")),
                    None,
                ),
            ],
        });
    }
    for issue in &view.issues {
        blocks.push(notice(PillTone::Warn, issue));
    }
    let background_because = selected_option(view, "background")
        .and_then(|option| option.detail.as_deref())
        .unwrap_or("Where your hero comes from: skills, a tool, a feat and gear.");
    let mut rows = vec![
        review_row(
            view,
            BuildPart::Background,
            background_line(view),
            background_because,
        ),
        review_row(
            view,
            BuildPart::Abilities,
            scores_line(view.sheet.as_ref()),
            "Strength to Charisma: what every roll adds.",
        ),
        review_row(
            view,
            BuildPart::Skills,
            skills_and_tools_line(view),
            "What your hero is trained in.",
        ),
        review_row(
            view,
            BuildPart::Languages,
            {
                let mut parts = picked(view, "languages");
                parts.extend(picked(view, "alignment"));
                line_value(parts)
            },
            "Common and two more; and how your hero tends to act.",
        ),
        review_row(
            view,
            BuildPart::Equipment,
            groups_line(view, BuildPart::Equipment),
            "What your hero carries into the day.",
        ),
        review_row(
            view,
            BuildPart::Backstory,
            backstory_summary(view),
            "Your hero's quick-hit summary and detailed story (flavour only).",
        ),
    ];
    for (part, because) in [
        (BuildPart::Species, "The choices your people make."),
        (
            BuildPart::Class,
            "What your class asks you to choose: expertise, masteries, spells.",
        ),
    ] {
        if !view
            .groups
            .iter()
            .any(|group| BuildPart::of(&group.id) == Some(part))
        {
            continue;
        }
        rows.push(review_row(view, part, groups_line(view, part), because));
    }
    blocks.push(Block::Rows { rows });
    pack_gallery_blocks(&view.pack, ui.busy, blocks);
    account_and_base_blocks(view, ui.busy, blocks);
    if let Some(sheet) = &view.sheet {
        for mark in &sheet.marks {
            blocks.push(notice(
                PillTone::Neutral,
                &format!("Not in play yet: {}", mark.note),
            ));
        }
    }
    let ready = view.state == BuildState::Reviewing && !ui.busy;
    let ready_reason = if ui.busy {
        Some("Updating your hero...".to_owned())
    } else if view.state != BuildState::Reviewing {
        view.issues
            .first()
            .cloned()
            .or_else(|| Some("Finish any choices marked To choose before readying up.".to_owned()))
    } else {
        None
    };
    let mut ready_button = button("I'm ready", ButtonKind::Primary, &BuildTap::Submit, ready);
    ready_button.reason = ready_reason;
    vec![
        ready_button,
        button(
            "Surprise me",
            ButtonKind::Secondary,
            &BuildTap::Surprise,
            !ui.busy,
        ),
        button(
            "Edit look",
            ButtonKind::Secondary,
            &BuildTap::EditLook,
            !ui.busy,
        ),
        button(
            "Switch hero",
            ButtonKind::Secondary,
            &BuildTap::SwitchHero,
            !ui.busy,
        ),
    ]
}

/// Backstory review summary showing both quick-hit and detailed manual notes when present.
fn backstory_summary(view: &CreationView) -> String {
    let mut lines = Vec::new();
    let quick = view.backstory.quick.trim();
    if !quick.is_empty() {
        lines.push(format!("Quick hit: {quick}"));
    }
    let details = view.backstory.details.trim();
    if !details.is_empty() {
        let preview = if details.chars().count() > 160 {
            let cut: String = details.chars().take(157).collect();
            format!("{cut}...")
        } else {
            details.to_owned()
        };
        lines.push(format!("Details: {preview}"));
    }
    if lines.is_empty() {
        "Not written yet — generate a quick hit or write your own.".to_owned()
    } else {
        lines.join("\n")
    }
}

/// The Backstory editor: quick-hit generation with optional steering prompt plus full read/edit
/// boxes for both the quick-hit summary and detailed manual backstory.
fn backstory_blocks(view: &CreationView, ui: &BuildUi, blocks: &mut Vec<Block>) -> Vec<ButtonSpec> {
    blocks.push(Block::Heading {
        text: BuildPart::Backstory.title().to_owned(),
        caption: Some(
            concat!(
                "Flavour only — people at the table react to it, and it never changes your stats. ",
                "Generate a quick hit or edit both sections directly."
            )
            .to_owned(),
        ),
    });
    if let Some(bg) = selected_option(view, "background") {
        let context = match &bg.detail {
            Some(detail) => format!("Background — {}: {detail}", bg.label),
            None => format!("Background: {}", bg.label),
        };
        blocks.push(notice(PillTone::Neutral, &context));
    }
    let quick_value = ui
        .backstory_draft
        .quick
        .clone()
        .unwrap_or_else(|| view.backstory.quick.clone());
    let details_value = ui
        .backstory_draft
        .details
        .clone()
        .unwrap_or_else(|| view.backstory.details.clone());
    blocks.push(Block::Field {
        label: "Quick generation prompt (optional)".to_owned(),
        value: ui.backstory_draft.prompt.clone(),
        placeholder: concat!(
            "Steer the quick generator — e.g. orphan who stole a spellbook from a noble, ",
            "dry humor, owes a debt"
        )
        .to_owned(),
        message: Some(
            "Leave blank to generate from your species, class, background, and alignment."
                .to_owned(),
        ),
        tall: false,
        id: Some(BACKSTORY_PROMPT_FIELD_ID.to_owned()),
    });
    blocks.push(Block::Field {
        label: "Quick-hit backstory".to_owned(),
        value: quick_value.clone(),
        placeholder: "2-3 punchy sentences introducing your hero — generated or written by you."
            .to_owned(),
        message: Some(
            "Tap Generate / Reroll to create or refresh this, then edit any word you like."
                .to_owned(),
        ),
        tall: true,
        id: Some(BACKSTORY_QUICK_FIELD_ID.to_owned()),
    });
    blocks.push(Block::Field {
        label: "Detailed backstory (manual)".to_owned(),
        value: details_value,
        placeholder: concat!(
            "Write their fuller story: origin, personality, quirks, bonds, flaws, ",
            "and what drives them."
        )
        .to_owned(),
        message: Some("Your manual notes stay untouched when you reroll the quick hit.".to_owned()),
        tall: true,
        id: Some(BACKSTORY_DETAILS_FIELD_ID.to_owned()),
    });
    if !view.base_backstory.is_empty() && view.backstory != view.base_backstory {
        blocks.push(notice(
            PillTone::Neutral,
            &format!(
                "Campaign edits differ from your saved base backstory (rev {}). \
                 Reset for a fresh campaign, or keep these changes as your new base.",
                view.revision.max(1)
            ),
        ));
        blocks.push(Block::Buttons {
            buttons: vec![
                button(
                    "Reset to base",
                    ButtonKind::Secondary,
                    &BuildTap::ResetBackstory,
                    !ui.busy,
                ),
                button(
                    "Keep for next campaign",
                    ButtonKind::Secondary,
                    &BuildTap::PromoteBackstory,
                    !ui.busy,
                ),
            ],
        });
    }
    let saving = ui.busy && ui.busy_action == Some(BuildBusyAction::SaveBackstory);
    let generating = ui.busy && ui.busy_action == Some(BuildBusyAction::GenerateBackstory);
    vec![
        button(
            if saving {
                "Saving..."
            } else {
                "Save backstory"
            },
            ButtonKind::Primary,
            &BuildTap::SaveBackstory,
            !ui.busy,
        ),
        button(
            if generating {
                "Generating..."
            } else if ui.busy {
                "Working..."
            } else if quick_value.trim().is_empty() {
                "Generate quick hit"
            } else {
                "Reroll quick hit"
            },
            ButtonKind::Secondary,
            &BuildTap::GenerateBackstory,
            !ui.busy,
        ),
        button(
            "Back to my hero",
            ButtonKind::Secondary,
            &BuildTap::Open(None),
            !ui.busy,
        ),
    ]
}

/// Shows the hero's generated profile photos and 3-view character reference sheet, with a button
/// to generate any missing items.
pub(crate) fn pack_gallery_blocks(
    pack: &crate::look::wire::HeroPack,
    busy: bool,
    blocks: &mut Vec<Block>,
) {
    use crate::look::wire::{PackItem, PackStatus};
    use crate::phone_kit::page::StripItem;
    let specs = [
        ("Headshot", PackItem::Headshot),
        ("Half portrait", PackItem::Portrait),
        ("Ready stance", PackItem::Ready),
        ("Reference sheet", PackItem::Sheet),
    ];
    let mut ready_count = 0usize;
    let mut pending_count = 0usize;
    let mut missing_count = 0usize;
    let mut items = Vec::new();
    for (label, item) in specs {
        match pack.get(item) {
            PackStatus::Ready { picture } => {
                ready_count += 1;
                items.push(StripItem {
                    label: label.to_owned(),
                    picture: Some(picture.clone()),
                    selected: false,
                    action: None,
                });
            }
            PackStatus::Pending => {
                pending_count += 1;
                items.push(StripItem {
                    label: format!("{label} (making...)"),
                    picture: None,
                    selected: false,
                    action: None,
                });
            }
            PackStatus::Missing | PackStatus::Failed { .. } => {
                missing_count += 1;
                items.push(StripItem {
                    label: format!("{label} (missing)"),
                    picture: None,
                    selected: false,
                    action: None,
                });
            }
        }
    }
    if ready_count > 0 || pending_count > 0 {
        blocks.push(Block::Strip {
            label: format!("Profile photos & reference sheet ({ready_count} of 4 ready)"),
            items,
        });
    }
    if missing_count > 0 && pending_count == 0 {
        blocks.push(Block::Buttons {
            buttons: vec![button(
                "Generate ref sheet & profile photos",
                ButtonKind::Secondary,
                &BuildTap::GeneratePack,
                !busy,
            )],
        });
    }
}

/// Shows the saved character's revision, account link control, and base-reset action for new
/// campaigns.
fn account_and_base_blocks(view: &CreationView, busy: bool, blocks: &mut Vec<Block>) {
    let status = match &view.account_id {
        Some(account) => format!(
            "Saved hero (rev {}) — tied to account: {account}",
            view.revision.max(1)
        ),
        None if view.revision > 0 => format!(
            "Saved hero (rev {}) — tie to an account to keep across devices and campaigns.",
            view.revision
        ),
        None => "Tie this hero to your account to keep their profile photos, reference sheet, \
                 and base snapshot across campaigns."
            .to_owned(),
    };
    blocks.push(notice(PillTone::Neutral, &status));
    blocks.push(Block::Field {
        label: "Account ID or email".to_owned(),
        value: view.account_id.clone().unwrap_or_default(),
        placeholder: "e.g. cam@dungeonflux.com".to_owned(),
        message: None,
        tall: false,
        id: Some(ACCOUNT_FIELD_ID.to_owned()),
    });
    let mut actions = vec![button(
        if view.account_id.is_some() {
            "Update account"
        } else {
            "Tie hero to account"
        },
        ButtonKind::Secondary,
        &BuildTap::LinkAccount,
        !busy,
    )];
    if view.revision > 0 {
        actions.push(button(
            "Reset hero to base",
            ButtonKind::Secondary,
            &BuildTap::ResetHeroToBase,
            !busy,
        ));
    }
    blocks.push(Block::Buttons { buttons: actions });
}

fn stat(label: &str, value: String, sub: Option<String>) -> Stat {
    Stat {
        label: label.to_owned(),
        value,
        sub,
        spent: false,
    }
}

/// Compact subtitle for a card option: shows design-only note if present, otherwise a concise
/// description (and for backgrounds, appends the feat and skills headline from `impact`).
fn card_sub(group: &BuildGroup, option: &BuildOption) -> Option<String> {
    if let Some(note) = &option.not_in_play {
        return Some(note.clone());
    }
    let detail = option.detail.as_deref();
    if group.id == "background" {
        let mut headline = Vec::new();
        if let Some(impact) = &option.impact {
            for line in impact.lines() {
                if let Some(feat) = line.strip_prefix("Origin Feat: ") {
                    headline.push(format!("Feat: {feat}"));
                } else if let Some(skills) = line.strip_prefix("Skills: ") {
                    headline.push(format!("Skills: {skills}"));
                }
            }
        }
        return match (detail, headline.is_empty()) {
            (Some(desc), false) => Some(format!("{desc} — {}", headline.join(" · "))),
            (Some(desc), true) => Some(desc.to_owned()),
            (None, false) => Some(headline.join(" · ")),
            (None, true) => None,
        };
    }
    detail.map(str::to_owned)
}

/// Renders the chosen background's story meaning and structured mechanical breakdown right below
/// the background picker cards so the player sees immediately what changing background means for
/// their character's backstory, feat, abilities, skills, tool, and starting gear.
fn background_detail_blocks(view: &CreationView, group: &BuildGroup, blocks: &mut Vec<Block>) {
    let Some(slot) = group.slots.first() else {
        return;
    };
    let Some(chosen_id) = view.picks.get(slot) else {
        return;
    };
    let Some(chosen) = group.options.iter().find(|opt| &opt.id == chosen_id) else {
        return;
    };
    if chosen.detail.is_none() && chosen.impact.is_none() {
        return;
    }
    let mut rows = Vec::new();
    if let Some(detail) = &chosen.detail {
        rows.push(Row {
            label: format!("{} — what this means for your story", chosen.label),
            value: Some(detail.clone()),
            because: Some(
                "Shapes who your hero was before adventuring. Pairs with your Backstory page."
                    .to_owned(),
            ),
            change: Some("Edit backstory".to_owned()),
            mark: None,
            picture: None,
            action: Some(BuildTap::Open(Some(BuildPart::Backstory)).action()),
        });
    }
    if let Some(impact) = &chosen.impact {
        rows.push(Row {
            label: format!("{} — what you get & what changes", chosen.label),
            value: Some(impact.clone()),
            because: Some(
                "Switching background updates your origin feat, ability increase options, \
                 background skills, tool proficiency, and starting gear."
                    .to_owned(),
            ),
            change: None,
            mark: None,
            picture: None,
            action: None,
        });
    }
    if !rows.is_empty() {
        blocks.push(Block::Rows { rows });
    }
}

/// A part: each of its groups as cards (one pick of few, long choices) or chips, with a sticky
/// Back to my hero button in the dock.
fn part_blocks(
    view: &CreationView,
    ui: &BuildUi,
    part: BuildPart,
    blocks: &mut Vec<Block>,
) -> Vec<ButtonSpec> {
    let caption = match part {
        BuildPart::Background => {
            "Who your hero was before adventuring — sets their origin feat, ability bonuses, \
             trained skills, tool, and starting gear."
        }
        BuildPart::Abilities => {
            "Switch freely between Standard Array and Point Buy, swap scores, and set your \
             background bonuses."
        }
        _ => "Pick what you like; whatever you leave is chosen for you.",
    };
    blocks.push(Block::Heading {
        text: part.title().to_owned(),
        caption: Some(caption.to_owned()),
    });
    for group in view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
    {
        if group.id == ABILITY_SCORES {
            score_blocks(view, group, blocks);
            continue;
        }
        if let Some(because) = &group.because {
            blocks.push(Block::Caption {
                text: format!("{}: {because}", group.label),
            });
        }
        if is_card_group(group) {
            blocks.push(Block::Cards {
                cards: group
                    .options
                    .iter()
                    .map(|option| {
                        let selected = view.picks.get(&group.slots[0]) == Some(&option.id);
                        let mark = option
                            .not_in_play
                            .as_ref()
                            .map(|_| Mark {
                                text: "Not in play yet".to_owned(),
                                tone: PillTone::Neutral,
                            })
                            .or_else(|| {
                                selected.then(|| Mark {
                                    text: "Chosen".to_owned(),
                                    tone: PillTone::Good,
                                })
                            });
                        PickCard {
                            title: option.label.clone(),
                            sub: card_sub(group, option),
                            picture: None,
                            glyph: None,
                            mark,
                            rarity: None,
                            selected,
                            off: false,
                            action: Some(
                                BuildTap::Pick {
                                    set: vec![(group.slots[0].clone(), option.id.clone())],
                                    clear: Vec::new(),
                                }
                                .action(),
                            ),
                            crop: None,
                        }
                    })
                    .collect(),
                small: false,
            });
            if group.id == "background" {
                background_detail_blocks(view, group, blocks);
            }
        } else if group.options.iter().any(|option| option.detail.is_some()) {
            blocks.push(Block::Caption {
                text: pick_label(view, group),
            });
            blocks.push(rows_block(view, group));
        } else {
            blocks.push(chips_block(view, group));
        }
    }
    vec![button(
        "Back to my hero",
        ButtonKind::Secondary,
        &BuildTap::Open(None),
        !ui.busy,
    )]
}

/// A single pick among long choices: cards.
fn is_card_group(group: &BuildGroup) -> bool {
    group.slots.len() == 1
        && matches!(
            group.id.as_str(),
            "background"
                | "class-equipment"
                | "background-equipment"
                | "fighting-style"
                | "versatile"
        )
}

/// The tap on `option` of a group of picks, if any, and whether it is chosen.
///
/// - Single-slot groups (`slots.len() == 1`) behave as radio choices: tapping another option
///   replaces the slot directly, and tapping the already-selected option keeps it instead of
///   clearing a required choice and hiding dependent groups (such as `ability-method` or
///   `ability-increase`).
/// - Background `+2` / `+1` increases (`increases`): tapping a chosen ability takes back its slot
///   (`+2` or `+1`), tapping an unchosen ability fills any free slot, and when both slots are full
///   tapping the third ability rotates it into `+1` so no button is ever dead.
/// - Other multi-slot groups (skills, languages, spells, masteries): tapping a chosen option takes
///   back its slot; tapping an unchosen option fills the first empty slot; when full, an unchosen
///   option has no tap until one is taken back so nothing is replaced unseen.
fn pick_tap(view: &CreationView, group: &BuildGroup, option: &str) -> (Option<BuildTap>, bool) {
    if let [only] = group.slots.as_slice() {
        let chosen = view.picks.get(only).map(String::as_str) == Some(option);
        let pick = BuildTap::Pick {
            set: vec![(only.clone(), option.to_owned())],
            clear: Vec::new(),
        };
        return (Some(pick), chosen);
    }
    let held = group
        .slots
        .iter()
        .find(|slot| view.picks.get(*slot).map(String::as_str) == Some(option));
    if let Some(slot) = held {
        let take_back = BuildTap::Pick {
            set: Vec::new(),
            clear: vec![slot.clone()],
        };
        return (Some(take_back), true);
    }
    if let Some(free) = group
        .slots
        .iter()
        .find(|slot| !view.picks.contains_key(*slot))
    {
        return (
            Some(BuildTap::Pick {
                set: vec![(free.clone(), option.to_owned())],
                clear: Vec::new(),
            }),
            false,
        );
    }
    if group.id == INCREASES {
        return (
            Some(BuildTap::Pick {
                set: vec![(INCREASE_ONE.to_owned(), option.to_owned())],
                clear: Vec::new(),
            }),
            false,
        );
    }
    (None, false)
}

/// The label of a group of picks: for more than one, how many of them are chosen, and how to change
/// a full group.
fn pick_label(view: &CreationView, group: &BuildGroup) -> String {
    let count = group.slots.len();
    if count < 2 {
        return group.label.clone();
    }
    let chosen = group
        .slots
        .iter()
        .filter(|slot| view.picks.contains_key(*slot))
        .count();
    if chosen < count {
        format!("{}: {chosen} of {count} chosen", group.label)
    } else if group.id == INCREASES {
        format!(
            "{}: {count} of {count} chosen — tap a chosen ability to free +2/+1, or tap another \
             for +1",
            group.label
        )
    } else {
        format!(
            "{}: {count} of {count} chosen — take one back to change",
            group.label
        )
    }
}

/// A choice as chips. For Background ability increases (`+2` / `+1`), chosen chips show which
/// bonus they hold so the player can see and change `+2` vs `+1` directly.
fn chips_block(view: &CreationView, group: &BuildGroup) -> Block {
    let multi_slot = group.slots.len() > 1;
    let chips = group
        .options
        .iter()
        .map(|option| {
            let (tap, chosen) = pick_tap(view, group, &option.id);
            let mut text = match &option.not_in_play {
                Some(_) => format!("{} (not in play yet)", option.label),
                None => option.label.clone(),
            };
            if group.id == INCREASES {
                if view.picks.get(INCREASE_TWO) == Some(&option.id) {
                    text.push_str(" (+2)");
                } else if view.picks.get(INCREASE_ONE) == Some(&option.id) {
                    text.push_str(" (+1)");
                }
            }
            Chip {
                text,
                selected: chosen,
                removable: chosen && multi_slot,
                action: tap.map(|tap| tap.action()),
            }
        })
        .collect();
    Block::Chips {
        label: pick_label(view, group),
        chips,
    }
}

/// A choice whose options need more than a name (spells, weapon masteries), one to a line: the
/// name, the host's line about it and whether it is chosen.
fn rows_block(view: &CreationView, group: &BuildGroup) -> Block {
    let single_slot = group.slots.len() == 1;
    let rows = group
        .options
        .iter()
        .map(|option| {
            let (tap, chosen) = pick_tap(view, group, &option.id);
            let tap = if single_slot && chosen { None } else { tap };
            let mark = if chosen {
                Some(Mark {
                    text: "Chosen".to_owned(),
                    tone: PillTone::Good,
                })
            } else {
                option.not_in_play.as_ref().map(|_| Mark {
                    text: "Not in play yet".to_owned(),
                    tone: PillTone::Neutral,
                })
            };
            Row {
                label: option.label.clone(),
                value: None,
                because: option.detail.clone().or_else(|| option.not_in_play.clone()),
                change: tap
                    .as_ref()
                    .map(|_| if chosen { "Take back" } else { "Pick" }.to_owned()),
                mark,
                picture: None,
                action: tap.map(|tap| tap.action()),
            }
        })
        .collect();
    Block::Rows { rows }
}

/// SRD 5.2.1 point-buy cost for a base score from 8 to 15 (SRD p. 21).
fn point_buy_cost(score: &str) -> Option<i32> {
    Some(match score {
        "8" => 0,
        "9" => 1,
        "10" => 2,
        "11" => 3,
        "12" => 4,
        "13" => 5,
        "14" => 7,
        "15" => 9,
        _ => return None,
    })
}

/// The scores, one ability to a line. Under the standard array a score another ability holds is
/// swapped with it. Under point buy, shows the live remaining budget and each score's point cost.
fn score_blocks(view: &CreationView, group: &BuildGroup, blocks: &mut Vec<Block>) {
    let method = view.picks.get(ABILITY_METHOD).map(String::as_str);
    let swaps = method == Some(STANDARD_ARRAY);
    let point_buy = method == Some(POINT_BUY);
    if point_buy {
        let spent: i32 = group
            .slots
            .iter()
            .filter_map(|slot| view.picks.get(slot))
            .filter_map(|value| point_buy_cost(value))
            .sum();
        let remaining = POINT_BUY_BUDGET - spent;
        let (tone, text) = match remaining.cmp(&0) {
            std::cmp::Ordering::Greater => (
                PillTone::Neutral,
                format!("Point buy: {remaining} of {POINT_BUY_BUDGET} points left."),
            ),
            std::cmp::Ordering::Equal => (
                PillTone::Good,
                format!("Point buy: all {POINT_BUY_BUDGET} points spent."),
            ),
            std::cmp::Ordering::Less => (
                PillTone::Warn,
                format!(
                    "Point buy: {} over the {POINT_BUY_BUDGET}-point budget — lower a score.",
                    -remaining
                ),
            ),
        };
        blocks.push(notice(tone, &text));
    }
    for slot in &group.slots {
        let current = view.picks.get(slot);
        let chips = group
            .options
            .iter()
            .map(|option| {
                let mut set = vec![(slot.clone(), option.id.clone())];
                let mut clear = Vec::new();
                if swaps
                    && let Some(other) = group
                        .slots
                        .iter()
                        .find(|other| *other != slot && view.picks.get(*other) == Some(&option.id))
                {
                    if let Some(mine) = current {
                        set.push((other.clone(), mine.clone()));
                    } else if let Some(unused) = group.options.iter().find(|candidate| {
                        candidate.id != option.id
                            && !group
                                .slots
                                .iter()
                                .any(|s| view.picks.get(s) == Some(&candidate.id))
                    }) {
                        set.push((other.clone(), unused.id.clone()));
                    } else {
                        clear.push(other.clone());
                    }
                }
                let text = if point_buy && let Some(cost) = point_buy_cost(&option.id) {
                    format!("{} ({cost}pt)", option.label)
                } else {
                    option.label.clone()
                };
                Chip {
                    text,
                    selected: current == Some(&option.id),
                    removable: false,
                    action: Some(BuildTap::Pick { set, clear }.action()),
                }
            })
            .collect();
        let label = view
            .sheet
            .as_ref()
            .and_then(|sheet| {
                sheet
                    .abilities
                    .iter()
                    .find(|ability| ability.key.eq_ignore_ascii_case(slot))
            })
            .map_or_else(
                || titled(slot),
                |ability| {
                    format!(
                        "{} — {} ({})",
                        titled(slot),
                        ability.score,
                        signed(i64::from(ability.modifier))
                    )
                },
            );
        blocks.push(Block::Chips { label, chips });
    }
}
