//! The phone's hero build after Lock in (`planning/phone-and-creation.md` P3): the quick hero
//! review hub and focused editors for abilities, skills, backstory, background, class features,
//! equipment, species, and languages.
//!
//! Decided here from the host's `CreationView`, so native tests cover what each screen shows and
//! what each tap sends; the browser only draws it (`phone_kit::draw::creator`). Every derived
//! score, modifier, skill bonus, key ability, and point-buy cost comes from the host.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use super::creation::{BuildGroup, BuildOption, BuildState, CreationView};
use super::wire::{HeroSheetView, SheetAbility, SheetSkill};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::page::{Block, Mark};
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, LoadingState, PhoneHeader, PillTone};

const BUILD_PREFIX: &str = "build:";
const STANDARD_ARRAY: &str = "standard-array";
const POINT_BUY: &str = "point-buy";
const ABILITY_METHOD: &str = "ability-method";
const ABILITY_SCORES: &str = "ability-scores";
const ABILITY_INCREASE: &str = "ability-increase";
const TWO_AND_ONE: &str = "two-and-one";
const ONE_EACH: &str = "one-each";
const INCREASES: &str = "increases";
const INCREASE_TWO: &str = "increase-two";
const INCREASE_ONE: &str = "increase-one";
const CLASS_SKILLS: &str = "class-skills";

/// The field ids for the backstory editor (optional steering prompt, quick-hit, and detailed).
pub const BACKSTORY_PROMPT_FIELD_ID: &str = "ph-build-backstory-prompt";
pub const BACKSTORY_QUICK_FIELD_ID: &str = "ph-build-backstory-quick";
pub const BACKSTORY_DETAILS_FIELD_ID: &str = "ph-build-backstory-details";
/// The field id for tying a saved hero to an account identifier.
pub const ACCOUNT_FIELD_ID: &str = "ph-build-account-id";

/// A part of the build opened from the review hub.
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

    /// Guided creator flow order for the thumb-zone "Next: <Part>" progression button.
    const FLOW: [Self; 8] = [
        Self::Background,
        Self::Abilities,
        Self::Skills,
        Self::Class,
        Self::Species,
        Self::Backstory,
        Self::Equipment,
        Self::Languages,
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

    fn short_title(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Backstory => "Backstory",
            Self::Abilities => "Abilities",
            Self::Skills => "Skills",
            Self::Languages => "Languages",
            Self::Equipment => "Equipment",
            Self::Species => "Species",
            Self::Class => "Class",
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
            ABILITY_METHOD | ABILITY_SCORES | ABILITY_INCREASE | INCREASES => Self::Abilities,
            CLASS_SKILLS | "instruments" | "monk-tool" => Self::Skills,
            "languages" | "alignment" => Self::Languages,
            "class-equipment" | "background-equipment" => Self::Equipment,
            "fighting-style" | "expertise" | "weapon-mastery" | "rogue-language" | "cantrips"
            | "spellbook" | "prepared-spells" | "divine-order" | "primal-order" | "invocation"
            | "tome-cantrips" | "tome-rituals" => Self::Class,
            _ => Self::Species,
        })
    }
}

/// Which secondary panel is open on the review screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreatorDrawer {
    HeroMenu,
    SaveAndShare,
}

impl CreatorDrawer {
    pub fn key(self) -> &'static str {
        match self {
            Self::HeroMenu => "hero-menu",
            Self::SaveAndShare => "save-share",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "hero-menu" => Some(Self::HeroMenu),
            "save-share" => Some(Self::SaveAndShare),
            _ => None,
        }
    }
}

/// One structured note cue inserted into the Full Backstory Notes field on tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackstoryCue {
    Origin,
    Bond,
    Flaw,
    Goal,
}

impl BackstoryCue {
    pub const ALL: [Self; 4] = [Self::Origin, Self::Bond, Self::Flaw, Self::Goal];

    pub fn key(self) -> &'static str {
        match self {
            Self::Origin => "origin",
            Self::Bond => "bond",
            Self::Flaw => "flaw",
            Self::Goal => "goal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Origin => "Origin",
            Self::Bond => "Bond",
            Self::Flaw => "Flaw",
            Self::Goal => "Goal",
        }
    }

    pub fn heading_prefix(self) -> &'static str {
        match self {
            Self::Origin => "Origin: ",
            Self::Bond => "Bond: ",
            Self::Flaw => "Flaw: ",
            Self::Goal => "Goal: ",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cue| cue.key() == key)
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
    /// Focus an ability row in Standard Array mode so the pool strip swaps directly into it.
    SelectAbility(String),
    /// Apply one host-supplied backstory inspiration spark by index.
    BackstorySpark(usize),
    /// Insert a structured Origin / Bond / Flaw / Goal heading into detailed backstory notes.
    BackstoryCue(BackstoryCue),
    /// Toggle a collapsible review drawer (Hero menu or Save & share).
    ToggleDrawer(CreatorDrawer),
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
            Self::SelectAbility(slot) => format!("focus-ability:{slot}"),
            Self::BackstorySpark(index) => format!("spark:{index}"),
            Self::BackstoryCue(cue) => format!("cue:{}", cue.key()),
            Self::ToggleDrawer(drawer) => format!("drawer:{}", drawer.key()),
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
        if let Some(slot) = body.strip_prefix("focus-ability:") {
            return (!slot.is_empty()).then(|| Self::SelectAbility(slot.to_owned()));
        }
        if let Some(index) = body.strip_prefix("spark:") {
            return index.parse::<usize>().ok().map(Self::BackstorySpark);
        }
        if let Some(cue) = body.strip_prefix("cue:") {
            return BackstoryCue::from_key(cue).map(Self::BackstoryCue);
        }
        if let Some(drawer) = body.strip_prefix("drawer:") {
            return CreatorDrawer::from_key(drawer).map(Self::ToggleDrawer);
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

/// Local draft text for the backstory editor so redraws, Back navigation, busy states, errors, and
/// background polls never wipe what the player is typing.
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

/// What the phone keeps of the build screens: the open part, focused ability, open drawer, busy
/// state, notices, last standard-array swap feedback, and unsaved backstory drafts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BuildUi {
    pub part: Option<BuildPart>,
    pub busy: bool,
    pub busy_action: Option<BuildBusyAction>,
    pub problem: Option<String>,
    pub notice: Option<String>,
    pub backstory_draft: BackstoryDraft,
    /// Focused ability slot in Standard Array mode (defaults to first key ability or strength).
    pub focused_ability: Option<String>,
    /// Confirmation note for the most recent Standard Array swap (e.g. `"Swapped with WIS"`).
    pub swap_note: Option<String>,
    /// Currently expanded secondary drawer on the review screen, if any.
    pub open_drawer: Option<CreatorDrawer>,
    /// Build sections the player has explicitly opened or modified (distinguished from
    /// auto-populated defaults).
    pub reviewed_parts: Vec<BuildPart>,
}

impl BuildUi {
    /// Whether the player has actively opened or confirmed `part`.
    pub fn is_reviewed(&self, part: BuildPart) -> bool {
        self.reviewed_parts.contains(&part)
    }

    /// Marks `part` as actively reviewed by the player.
    pub fn mark_reviewed(&mut self, part: BuildPart) {
        if !self.reviewed_parts.contains(&part) {
            self.reviewed_parts.push(part);
        }
    }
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

/// One cell of the compact 4-up vitals bar (HP, AC, Init, Speed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VitalCell {
    pub label: String,
    pub value: String,
}

/// A compact tappable chip inside a creator bar or segmented switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatorChip {
    pub label: String,
    #[serde(default)]
    pub sub: Option<String>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub action: Option<String>,
}

/// One cell in the Review screen's 6-ability score + modifier strip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbilityBadge {
    pub short: String,
    pub score: u8,
    pub modifier: String,
    #[serde(default)]
    pub key_for_class: bool,
}

/// One row of the Review hub (Core build or Details).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub abilities: Vec<AbilityBadge>,
    #[serde(default)]
    pub badge: Option<Mark>,
    pub action: String,
}

/// Sticky header bar for Ability scores (Point Buy budget OR Standard Array pool).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AbilityBarMode {
    PointBuy {
        spent: u8,
        budget: u8,
        remaining: i16,
        percent: u8,
        status: Mark,
    },
    StandardArray {
        focused_label: String,
        pool: Vec<CreatorChip>,
    },
}

/// Inline background bonus state for one ability row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbilityBonusControls {
    pub two_active: bool,
    pub two_action: Option<String>,
    pub one_active: bool,
    pub one_action: Option<String>,
    /// Static `+1` badge when in `+1 to all three` mode.
    pub static_one: bool,
}

/// One compact ability row (`<= 64px` tall) in the unified 6-ability allotment matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbilityRow {
    pub slot: String,
    pub short: String,
    pub name: String,
    pub key_for_class: bool,
    pub focused: bool,
    pub focus_action: Option<String>,
    /// Live host-derived formula, e.g. `"14 · +2 → 16 (+3)"` or `"15 → 15 (+2)"`.
    pub formula: String,
    pub base_score: String,
    pub dec_action: Option<String>,
    pub dec_cost: Option<String>,
    pub inc_action: Option<String>,
    pub inc_cost: Option<String>,
    pub bonus: Option<AbilityBonusControls>,
}

/// Visual state of one skill / tool / feature row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillRowState {
    Available,
    Picked,
    Granted,
    Locked,
}

/// One compact skill, tool, or feature pick row (`<= 54px` tall for skills/tools).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillRow {
    pub title: String,
    #[serde(default)]
    pub ability: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    /// Live host modifier or preview (`"+4"`, `"+2 → +4"`, `"+5"`).
    #[serde(default)]
    pub modifier: Option<String>,
    #[serde(default)]
    pub badge: Option<Mark>,
    pub state: SkillRowState,
    #[serde(default)]
    pub action: Option<String>,
}

/// One single-column option card with zero empty art placeholder (Background, Equipment, Feat).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreatorOptionCard {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub badge: Option<Mark>,
    pub selected: bool,
    #[serde(default)]
    pub action: Option<String>,
}

/// Presentation view for the two-layer Backstory Studio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackstoryStudioView {
    #[serde(default)]
    pub background_chip: Option<String>,
    pub unsaved: bool,
    pub saved: bool,
    pub prompt_value: String,
    pub quick_value: String,
    pub details_value: String,
    pub generate_label: String,
    pub generate_enabled: bool,
    pub generate_action: String,
    pub sparks: Vec<CreatorChip>,
    pub cues: Vec<CreatorChip>,
    pub campaign_diff: Option<BackstoryDiffView>,
}

/// Compact campaign diff strip when campaign backstory differs from saved base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackstoryDiffView {
    pub summary: String,
    pub reset_action: String,
    pub promote_action: String,
    pub enabled: bool,
}

/// Bespoke mobile presentation blocks for the Character Creator (`pages::build`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "creator_kind", rename_all = "snake_case")]
pub enum CreatorBlock {
    Stepper {
        step: u8,
    },
    VitalsBar {
        items: Vec<VitalCell>,
    },
    IncompleteBar {
        summary: String,
        jumps: Vec<CreatorChip>,
    },
    SectionHead {
        title: String,
        #[serde(default)]
        badge: Option<Mark>,
        #[serde(default)]
        hint: Option<String>,
        #[serde(default)]
        sticky: bool,
        #[serde(default)]
        progress_percent: Option<u8>,
    },
    SegmentBar {
        #[serde(default)]
        label: Option<String>,
        options: Vec<CreatorChip>,
    },
    ReviewList {
        items: Vec<ReviewItem>,
    },
    DrawerToggle {
        label: String,
        summary: String,
        open: bool,
        action: String,
    },
    HeroMenuSheet {
        items: Vec<ButtonSpec>,
        close_action: String,
    },
    AbilityBar {
        mode: AbilityBarMode,
        #[serde(default)]
        swap_note: Option<String>,
    },
    AbilityMatrix {
        rows: Vec<AbilityRow>,
    },
    SkillList {
        rows: Vec<SkillRow>,
    },
    OptionCards {
        cards: Vec<CreatorOptionCard>,
    },
    BackgroundStory {
        title: String,
        story: String,
        backstory_action: String,
    },
    BackstoryStudio(BackstoryStudioView),
    Banner {
        tone: PillTone,
        text: String,
    },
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

fn banner(tone: PillTone, text: &str) -> Block {
    Block::Creator(CreatorBlock::Banner {
        tone,
        text: text.to_owned(),
    })
}

fn signed(value: i64) -> String {
    format!("{value:+}")
}

/// The words for a title id: `high-elf` reads "High Elf".
fn titled(id: &str) -> String {
    id.split(['-', '_'])
        .map(|word| {
            let mut characters = word.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn short_ability(slot_or_name: &str) -> &'static str {
    match slot_or_name.to_ascii_lowercase().as_str() {
        "str" | "strength" => "STR",
        "dex" | "dexterity" => "DEX",
        "con" | "constitution" => "CON",
        "int" | "intelligence" => "INT",
        "wis" | "wisdom" => "WIS",
        "cha" | "charisma" => "CHA",
        _ => "ABL",
    }
}

/// Matches a `SheetAbility` by its full `roll_key`, short `key`, or `name` (fixes P0-1 where
/// `slot` is `"strength"` and `ability.key` is `"str"`).
fn find_sheet_ability<'s>(sheet: &'s HeroSheetView, slot: &str) -> Option<&'s SheetAbility> {
    sheet.abilities.iter().find(|ability| {
        ability.roll_key.eq_ignore_ascii_case(slot)
            || ability.key.eq_ignore_ascii_case(slot)
            || ability.name.eq_ignore_ascii_case(slot)
    })
}

fn find_sheet_skill<'s>(sheet: &'s HeroSheetView, option_id: &str) -> Option<&'s SheetSkill> {
    let underscore = option_id.replace('-', "_");
    sheet
        .skills
        .iter()
        .find(|skill| skill.key.eq_ignore_ascii_case(&underscore))
}

fn option_label(group: Option<&BuildGroup>, option: &str) -> String {
    group
        .and_then(|group| group.options.iter().find(|known| known.id == option))
        .map_or_else(|| titled(option), |known| known.label.clone())
}

fn group<'v>(view: &'v CreationView, id: &str) -> Option<&'v BuildGroup> {
    view.groups.iter().find(|group| group.id == id)
}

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

fn selected_option<'v>(view: &'v CreationView, group_id: &str) -> Option<&'v BuildOption> {
    let found = group(view, group_id)?;
    let slot = found.slots.first()?;
    let chosen = view.picks.get(slot)?;
    found.options.iter().find(|option| &option.id == chosen)
}

fn is_key_ability(view: &CreationView, slot: &str) -> bool {
    view.key_abilities
        .iter()
        .any(|key| key.eq_ignore_ascii_case(slot) || short_ability(key) == short_ability(slot))
}

/// How many required slots in `part` are still empty (plus over/under point-buy check for
/// Abilities).
fn missing_slots_in_part(view: &CreationView, part: BuildPart) -> usize {
    let mut missing: usize = view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
        .flat_map(|group| group.slots.iter())
        .filter(|slot| !view.picks.contains_key(*slot))
        .count();
    if part == BuildPart::Abilities
        && let Some(pb) = &view.point_buy
        && pb.remaining != 0
    {
        missing += 1;
    }
    missing
}

fn part_has_groups(view: &CreationView, part: BuildPart) -> bool {
    part == BuildPart::Backstory
        || view
            .groups
            .iter()
            .any(|group| BuildPart::of(&group.id) == Some(part))
}

/// The next guided part after `current`, skipping parts with no groups for this hero.
fn next_part_after(view: &CreationView, current: BuildPart) -> Option<BuildPart> {
    let pos = BuildPart::FLOW.iter().position(|part| *part == current)?;
    BuildPart::FLOW[pos + 1..]
        .iter()
        .copied()
        .find(|part| part_has_groups(view, *part))
}

/// The screen of the build: loading, the review hub, or the open part editor.
pub fn build_panels(input: &BuildInput<'_>) -> PhonePanels {
    let Some(view) = input.view else {
        if let Some(problem) = &input.ui.problem {
            return PhonePanels {
                scene: input.scene.map(str::to_owned),
                blocks: vec![banner(PillTone::Warn, problem)],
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
    let level = view.sheet.as_ref().map_or(1, |sheet| sheet.level);
    let header = view.hero.as_ref().map(|hero| PhoneHeader {
        name: hero.name.clone(),
        subtitle: Some(format!(
            "{} {} · Lvl {level}",
            titled(&hero.species),
            titled(&hero.class)
        )),
        portrait: hero.portrait.clone(),
        hp: None,
    });
    let mut blocks = vec![Block::Creator(CreatorBlock::Stepper { step: 3 })];
    if let Some(info) = &input.ui.notice {
        blocks.push(banner(PillTone::Good, info));
    }
    let buttons = match input.ui.part {
        None => review(view, input.ui, &mut blocks),
        Some(BuildPart::Backstory) => backstory_blocks(view, input.ui, &mut blocks),
        Some(BuildPart::Abilities) => abilities_blocks(view, input.ui, &mut blocks),
        Some(BuildPart::Skills) => skills_blocks(view, input.ui, &mut blocks),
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
            if picks.is_empty() {
                None
            } else if part == BuildPart::Equipment {
                let joined = picks.join(", ");
                let is_gold_only = joined.ends_with("GP") && !joined.contains(',');
                let prefix = if group.id == "class-equipment" {
                    "Class"
                } else if group.id == "background-equipment" {
                    "Background"
                } else {
                    group.label.as_str()
                };
                if is_gold_only {
                    Some(format!("{prefix}: {joined} starting gold"))
                } else {
                    Some(format!("{prefix}: {joined}"))
                }
            } else {
                Some(format!("{}: {}", group.label, picks.join(", ")))
            }
        })
        .collect();
    if chosen.is_empty() {
        line_value(chosen)
    } else if part == BuildPart::Equipment {
        let mut out = chosen;
        if let Some(coins) = view.sheet.as_ref().map(|s| s.coins_gp).filter(|&c| c > 0) {
            out.push(format!("{coins} GP remaining"));
        }
        out.join(" · ")
    } else {
        chosen.join(" · ")
    }
}

fn background_summary(view: &CreationView) -> String {
    let Some(chosen) = selected_option(view, "background") else {
        return "Not chosen yet".to_owned();
    };
    let mut parts = vec![chosen.label.clone()];
    if let Some(feat) = chosen.tags.first() {
        parts.push(feat.clone());
    }
    for group in view.groups.iter().filter(|group| {
        group.id != "background" && BuildPart::of(&group.id) == Some(BuildPart::Background)
    }) {
        let picks = picked(view, &group.id);
        if !picks.is_empty() {
            parts.push(picks.join(", "));
        }
    }
    parts.join(" · ")
}

fn skills_and_tools_summary(view: &CreationView) -> String {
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
        format!("{} · Tools: {}", skills.join(", "), tools.join(", "))
    }
}

fn backstory_summary(view: &CreationView) -> String {
    let quick = view.backstory.quick.trim();
    if !quick.is_empty() {
        return truncate_chars(quick, 110);
    }
    let details = view.backstory.details.trim();
    if !details.is_empty() {
        return truncate_chars(details, 110);
    }
    "Add a quick intro or detailed notes".to_owned()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_owned()
    } else {
        let cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

fn completion_badge(missing: usize, reviewed: bool) -> Mark {
    if missing > 0 {
        Mark {
            text: format!("{missing} to choose"),
            tone: PillTone::Warn,
        }
    } else if reviewed {
        Mark {
            text: "✓ Reviewed".to_owned(),
            tone: PillTone::Good,
        }
    } else {
        Mark {
            text: "Auto-filled".to_owned(),
            tone: PillTone::Accent,
        }
    }
}

fn ability_badges(view: &CreationView) -> Vec<AbilityBadge> {
    let Some(sheet) = &view.sheet else {
        return Vec::new();
    };
    sheet
        .abilities
        .iter()
        .map(|ability| AbilityBadge {
            short: ability.key.to_uppercase(),
            score: ability.score,
            modifier: signed(i64::from(ability.modifier)),
            key_for_class: is_key_ability(view, &ability.roll_key)
                || is_key_ability(view, &ability.key),
        })
        .collect()
}

/// The review hub: compact vitals strip, single incomplete bar when drafting, Core Build &
/// Details groups with live completion badges, collapsed Save & share, and a compact dock.
fn review(view: &CreationView, ui: &BuildUi, blocks: &mut Vec<Block>) -> Vec<ButtonSpec> {
    if let Some(sheet) = &view.sheet {
        let speed = sheet
            .speed_feet
            .map_or_else(|| "—".to_owned(), |feet| format!("{feet} ft"));
        blocks.push(Block::Creator(CreatorBlock::VitalsBar {
            items: vec![
                VitalCell {
                    label: "HP".to_owned(),
                    value: sheet.hit_points.to_string(),
                },
                VitalCell {
                    label: "AC".to_owned(),
                    value: sheet.armor_class.to_string(),
                },
                VitalCell {
                    label: "Init".to_owned(),
                    value: signed(i64::from(sheet.initiative)),
                },
                VitalCell {
                    label: "Speed".to_owned(),
                    value: speed,
                },
            ],
        }));
        for mark in &sheet.marks {
            blocks.push(banner(
                PillTone::Warn,
                &format!("Not in play yet: {}", mark.note),
            ));
        }
    }

    let incomplete_parts: Vec<(BuildPart, usize)> = BuildPart::FLOW
        .into_iter()
        .filter(|part| *part != BuildPart::Backstory)
        .filter_map(|part| {
            let missing = missing_slots_in_part(view, part);
            (missing > 0).then_some((part, missing))
        })
        .collect();
    if view.state != BuildState::Reviewing {
        let total_missing: usize = incomplete_parts.iter().map(|(_, count)| *count).sum();
        let summary = if total_missing == 1 {
            "1 choice left before readying up".to_owned()
        } else if total_missing > 1 {
            format!("{total_missing} choices left before readying up")
        } else {
            view.issues
                .first()
                .cloned()
                .unwrap_or_else(|| "Finish open choices before readying up".to_owned())
        };
        let jumps = incomplete_parts
            .iter()
            .map(|(part, count)| CreatorChip {
                label: format!("{} ({count})", part.short_title()),
                sub: None,
                active: false,
                action: Some(BuildTap::Open(Some(*part)).action()),
            })
            .collect();
        blocks.push(Block::Creator(CreatorBlock::IncompleteBar {
            summary,
            jumps,
        }));
    }

    // Core build group: Background, Ability scores, Skills & tools, Class features, Species.
    blocks.push(Block::Creator(CreatorBlock::SectionHead {
        title: "Core build".to_owned(),
        badge: None,
        hint: None,
        sticky: false,
        progress_percent: None,
    }));
    let mut core_items = vec![
        ReviewItem {
            title: BuildPart::Background.title().to_owned(),
            summary: Some(background_summary(view)),
            abilities: Vec::new(),
            badge: Some(completion_badge(
                missing_slots_in_part(view, BuildPart::Background),
                ui.is_reviewed(BuildPart::Background),
            )),
            action: BuildTap::Open(Some(BuildPart::Background)).action(),
        },
        ReviewItem {
            title: BuildPart::Abilities.title().to_owned(),
            summary: view.sheet.is_none().then(|| "Not chosen yet".to_owned()),
            abilities: ability_badges(view),
            badge: Some(completion_badge(
                missing_slots_in_part(view, BuildPart::Abilities),
                ui.is_reviewed(BuildPart::Abilities),
            )),
            action: BuildTap::Open(Some(BuildPart::Abilities)).action(),
        },
        ReviewItem {
            title: BuildPart::Skills.title().to_owned(),
            summary: Some(skills_and_tools_summary(view)),
            abilities: Vec::new(),
            badge: Some(completion_badge(
                missing_slots_in_part(view, BuildPart::Skills),
                ui.is_reviewed(BuildPart::Skills),
            )),
            action: BuildTap::Open(Some(BuildPart::Skills)).action(),
        },
    ];
    for part in [BuildPart::Class, BuildPart::Species] {
        if part_has_groups(view, part) {
            core_items.push(ReviewItem {
                title: part.title().to_owned(),
                summary: Some(groups_line(view, part)),
                abilities: Vec::new(),
                badge: Some(completion_badge(
                    missing_slots_in_part(view, part),
                    ui.is_reviewed(part),
                )),
                action: BuildTap::Open(Some(part)).action(),
            });
        }
    }
    blocks.push(Block::Creator(CreatorBlock::ReviewList {
        items: core_items,
    }));

    // Details group: Equipment, Languages & outlook, Backstory.
    blocks.push(Block::Creator(CreatorBlock::SectionHead {
        title: "Details".to_owned(),
        badge: None,
        hint: None,
        sticky: false,
        progress_percent: None,
    }));
    let backstory_written = !view.backstory.is_empty();
    let backstory_badge = if backstory_written {
        Mark {
            text: "✓ Written".to_owned(),
            tone: PillTone::Good,
        }
    } else {
        Mark {
            text: "Optional".to_owned(),
            tone: PillTone::Neutral,
        }
    };
    let mut lang_parts = picked(view, "languages");
    lang_parts.extend(picked(view, "alignment"));
    let detail_items = vec![
        ReviewItem {
            title: BuildPart::Equipment.title().to_owned(),
            summary: Some(groups_line(view, BuildPart::Equipment)),
            abilities: Vec::new(),
            badge: Some(completion_badge(
                missing_slots_in_part(view, BuildPart::Equipment),
                ui.is_reviewed(BuildPart::Equipment),
            )),
            action: BuildTap::Open(Some(BuildPart::Equipment)).action(),
        },
        ReviewItem {
            title: BuildPart::Languages.title().to_owned(),
            summary: Some(line_value(lang_parts)),
            abilities: Vec::new(),
            badge: Some(completion_badge(
                missing_slots_in_part(view, BuildPart::Languages),
                ui.is_reviewed(BuildPart::Languages),
            )),
            action: BuildTap::Open(Some(BuildPart::Languages)).action(),
        },
        ReviewItem {
            title: BuildPart::Backstory.title().to_owned(),
            summary: Some(backstory_summary(view)),
            abilities: Vec::new(),
            badge: Some(backstory_badge),
            action: BuildTap::Open(Some(BuildPart::Backstory)).action(),
        },
    ];
    blocks.push(Block::Creator(CreatorBlock::ReviewList {
        items: detail_items,
    }));

    // Collapsed Save & share drawer (keeps account & ref-sheet pack out of the main build scroll).
    let save_open = ui.open_drawer == Some(CreatorDrawer::SaveAndShare);
    let save_summary = match &view.account_id {
        Some(account) => format!("Tied to {account} · rev {}", view.revision.max(1)),
        None => "Account link, ref sheet & profile photos".to_owned(),
    };
    blocks.push(Block::Creator(CreatorBlock::DrawerToggle {
        label: "Save & share".to_owned(),
        summary: save_summary,
        open: save_open,
        action: BuildTap::ToggleDrawer(CreatorDrawer::SaveAndShare).action(),
    }));
    if save_open {
        pack_gallery_blocks(&view.pack, ui.busy, blocks);
        account_and_base_blocks(view, ui.busy, blocks);
    }

    // Hero options drawer above the dock (Edit look & Switch hero tucked cleanly out of dock).
    if ui.open_drawer == Some(CreatorDrawer::HeroMenu) {
        blocks.push(Block::Creator(CreatorBlock::HeroMenuSheet {
            items: vec![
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
            ],
            close_action: BuildTap::ToggleDrawer(CreatorDrawer::HeroMenu).action(),
        }));
    }

    let ready = view.state == BuildState::Reviewing && !ui.busy;
    let ready_button = button(
        if ui.busy {
            "Entering lobby…"
        } else {
            "Enter Lobby"
        },
        ButtonKind::Primary,
        &BuildTap::Submit,
        ready,
    );
    vec![
        ready_button,
        button(
            "Surprise me",
            ButtonKind::Secondary,
            &BuildTap::Surprise,
            !ui.busy,
        ),
        button(
            if ui.open_drawer == Some(CreatorDrawer::HeroMenu) {
                "Close menu"
            } else {
                "Hero menu"
            },
            ButtonKind::Secondary,
            &BuildTap::ToggleDrawer(CreatorDrawer::HeroMenu),
            !ui.busy,
        ),
    ]
}

/// Compact two-layer Backstory Studio: Quick-Hit Summary + inline AI Storyteller Assist & 1-tap
/// sparks, plus Full Backstory Notes with persistent Origin/Bond/Flaw/Goal cue chips.
fn backstory_blocks(view: &CreationView, ui: &BuildUi, blocks: &mut Vec<Block>) -> Vec<ButtonSpec> {
    let background_chip = selected_option(view, "background").map(|bg| {
        if bg.tags.is_empty() {
            bg.label.clone()
        } else {
            let headline: Vec<&str> = bg.tags.iter().take(3).map(String::as_str).collect();
            format!("{} · {}", bg.label, headline.join(" · "))
        }
    });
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
    let unsaved = quick_value != view.backstory.quick || details_value != view.backstory.details;
    let saved = !unsaved && !view.backstory.is_empty();
    let saving = ui.busy && ui.busy_action == Some(BuildBusyAction::SaveBackstory);
    let generating = ui.busy && ui.busy_action == Some(BuildBusyAction::GenerateBackstory);

    let sparks = view
        .backstory_sparks
        .iter()
        .enumerate()
        .map(|(index, spark)| CreatorChip {
            label: spark.label.clone(),
            sub: None,
            active: ui.backstory_draft.prompt.trim() == spark.prompt.trim(),
            action: Some(BuildTap::BackstorySpark(index).action()),
        })
        .collect();
    let cues = BackstoryCue::ALL
        .into_iter()
        .map(|cue| CreatorChip {
            label: format!("+ {}", cue.label()),
            sub: None,
            active: details_value.contains(cue.heading_prefix()),
            action: Some(BuildTap::BackstoryCue(cue).action()),
        })
        .collect();
    let campaign_diff = (!view.base_backstory.is_empty() && view.backstory != view.base_backstory)
        .then(|| BackstoryDiffView {
            summary: format!("Changed since base hero (rev {})", view.revision.max(1)),
            reset_action: BuildTap::ResetBackstory.action(),
            promote_action: BuildTap::PromoteBackstory.action(),
            enabled: !ui.busy,
        });

    let generate_label = if generating {
        "Writing...".to_owned()
    } else if quick_value.trim().is_empty() {
        "Generate".to_owned()
    } else {
        "Reroll".to_owned()
    };

    blocks.push(Block::Creator(CreatorBlock::BackstoryStudio(
        BackstoryStudioView {
            background_chip,
            unsaved,
            saved,
            prompt_value: ui.backstory_draft.prompt.clone(),
            quick_value,
            details_value,
            generate_label,
            generate_enabled: !ui.busy,
            generate_action: BuildTap::GenerateBackstory.action(),
            sparks,
            cues,
            campaign_diff,
        },
    )));

    vec![
        button(
            "Overview",
            ButtonKind::Secondary,
            &BuildTap::Open(None),
            !ui.busy,
        ),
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
    ]
}

/// Ability Scores Studio: single-line method switch, sticky Point Buy budget / Standard Array
/// pool bar, single-line Background bonus mode switch, and a compact 6-row ability matrix showing
/// host-derived `Base · +Bonus → Final (Mod)`, key ability badges, steppers, and inline +2/+1.
fn abilities_blocks(view: &CreationView, ui: &BuildUi, blocks: &mut Vec<Block>) -> Vec<ButtonSpec> {
    if let Some(method_group) = group(view, ABILITY_METHOD) {
        blocks.push(Block::Creator(CreatorBlock::SegmentBar {
            label: None,
            options: segment_options(view, method_group),
        }));
    }

    let method = view.picks.get(ABILITY_METHOD).map(String::as_str);
    let is_point_buy = method == Some(POINT_BUY);
    let is_standard_array = method == Some(STANDARD_ARRAY);

    let Some(scores_group) = group(view, ABILITY_SCORES) else {
        return part_dock_buttons(view, ui, BuildPart::Abilities);
    };

    let focused_slot = ui
        .focused_ability
        .as_deref()
        .filter(|slot| scores_group.slots.iter().any(|s| s == slot))
        .or_else(|| {
            view.key_abilities
                .first()
                .map(String::as_str)
                .filter(|slot| scores_group.slots.iter().any(|s| s == slot))
        })
        .or_else(|| scores_group.slots.first().map(String::as_str))
        .unwrap_or("strength");

    if is_point_buy {
        if let Some(pb) = &view.point_buy {
            let percent = if pb.budget == 0 {
                0
            } else {
                let raw = (u32::from(pb.spent) * 100) / u32::from(pb.budget);
                u8::try_from(raw.min(100)).unwrap_or(100)
            };
            let status = match pb.remaining.cmp(&0) {
                Ordering::Greater => Mark {
                    text: format!("{} / {} left", pb.remaining, pb.budget),
                    tone: PillTone::Accent,
                },
                Ordering::Equal => Mark {
                    text: "All spent · Ready".to_owned(),
                    tone: PillTone::Good,
                },
                Ordering::Less => Mark {
                    text: format!("{} over budget", -pb.remaining),
                    tone: PillTone::Warn,
                },
            };
            blocks.push(Block::Creator(CreatorBlock::AbilityBar {
                mode: AbilityBarMode::PointBuy {
                    spent: pb.spent,
                    budget: pb.budget,
                    remaining: pb.remaining,
                    percent,
                    status,
                },
                swap_note: None,
            }));
        }
    } else if is_standard_array {
        let pool = scores_group
            .options
            .iter()
            .map(|option| {
                let holder = scores_group
                    .slots
                    .iter()
                    .find(|slot| view.picks.get(*slot) == Some(&option.id));
                let active = holder.is_some_and(|slot| slot == focused_slot);
                let action = standard_array_swap_tap(view, scores_group, focused_slot, &option.id)
                    .map(|tap| tap.action());
                CreatorChip {
                    label: option.label.clone(),
                    sub: holder.map(|slot| short_ability(slot).to_owned()),
                    active,
                    action,
                }
            })
            .collect();
        blocks.push(Block::Creator(CreatorBlock::AbilityBar {
            mode: AbilityBarMode::StandardArray {
                focused_label: titled(focused_slot),
                pool,
            },
            swap_note: ui.swap_note.clone(),
        }));
    }

    if let Some(inc_mode_group) = group(view, ABILITY_INCREASE) {
        let bg_name = selected_option(view, "background")
            .map(|opt| opt.label.as_str())
            .unwrap_or("Background");
        blocks.push(Block::Creator(CreatorBlock::SegmentBar {
            label: Some(format!("{bg_name} bonuses")),
            options: segment_options(view, inc_mode_group),
        }));
    }

    let inc_mode = view.picks.get(ABILITY_INCREASE).map(String::as_str);
    let eligible_increases = eligible_background_abilities(view);
    let ctx = AbilityRowContext {
        view,
        scores_group,
        is_point_buy,
        is_standard_array,
        inc_mode,
        eligible: &eligible_increases,
    };

    let rows = scores_group
        .slots
        .iter()
        .map(|slot| build_ability_row(&ctx, slot, focused_slot == slot))
        .collect();
    blocks.push(Block::Creator(CreatorBlock::AbilityMatrix { rows }));

    part_dock_buttons(view, ui, BuildPart::Abilities)
}

fn segment_options(view: &CreationView, group: &BuildGroup) -> Vec<CreatorChip> {
    group
        .options
        .iter()
        .map(|option| {
            let (tap, chosen) = pick_tap(view, group, &option.id);
            CreatorChip {
                label: option.label.clone(),
                sub: None,
                active: chosen,
                action: tap.map(|tap| tap.action()),
            }
        })
        .collect()
}

fn eligible_background_abilities(view: &CreationView) -> Vec<String> {
    if let Some(inc_group) = group(view, INCREASES) {
        return inc_group.options.iter().map(|opt| opt.id.clone()).collect();
    }
    let Some(bg) = selected_option(view, "background") else {
        return Vec::new();
    };
    let Some(impact) = &bg.impact else {
        return Vec::new();
    };
    for line in impact.lines() {
        if let Some(rest) = line.strip_prefix("Abilities: ") {
            return rest
                .split(',')
                .map(|item| item.trim().to_ascii_lowercase())
                .filter(|item| !item.is_empty())
                .collect();
        }
    }
    Vec::new()
}

fn background_bonus_for(
    view: &CreationView,
    slot: &str,
    inc_mode: Option<&str>,
    eligible: &[String],
) -> u8 {
    let is_eligible = eligible.iter().any(|item| item.eq_ignore_ascii_case(slot));
    if !is_eligible {
        return 0;
    }
    if inc_mode == Some(ONE_EACH) {
        return 1;
    }
    let mut bonus = 0_u8;
    if view
        .picks
        .get(INCREASE_TWO)
        .is_some_and(|val| val.eq_ignore_ascii_case(slot))
    {
        bonus = bonus.saturating_add(2);
    }
    if view
        .picks
        .get(INCREASE_ONE)
        .is_some_and(|val| val.eq_ignore_ascii_case(slot))
    {
        bonus = bonus.saturating_add(1);
    }
    bonus
}

fn bonus_controls_for(
    view: &CreationView,
    slot: &str,
    inc_mode: Option<&str>,
    eligible: &[String],
) -> Option<AbilityBonusControls> {
    if !eligible.iter().any(|item| item.eq_ignore_ascii_case(slot)) {
        return None;
    }
    if inc_mode == Some(ONE_EACH) {
        return Some(AbilityBonusControls {
            two_active: false,
            two_action: None,
            one_active: false,
            one_action: None,
            static_one: true,
        });
    }
    if inc_mode != Some(TWO_AND_ONE) {
        return None;
    }
    let current_two = view.picks.get(INCREASE_TWO).map(String::as_str);
    let current_one = view.picks.get(INCREASE_ONE).map(String::as_str);
    let two_active = current_two == Some(slot);
    let one_active = current_one == Some(slot);

    let two_tap = if two_active {
        BuildTap::Pick {
            set: Vec::new(),
            clear: vec![INCREASE_TWO.to_owned()],
        }
    } else if one_active {
        // Explicit swap: move +2 here and shift previous +2 into +1 (or clear +1).
        let mut set = vec![(INCREASE_TWO.to_owned(), slot.to_owned())];
        let mut clear = Vec::new();
        if let Some(prev_two) = current_two {
            set.push((INCREASE_ONE.to_owned(), prev_two.to_owned()));
        } else {
            clear.push(INCREASE_ONE.to_owned());
        }
        BuildTap::Pick { set, clear }
    } else {
        BuildTap::Pick {
            set: vec![(INCREASE_TWO.to_owned(), slot.to_owned())],
            clear: Vec::new(),
        }
    };

    let one_tap = if one_active {
        BuildTap::Pick {
            set: Vec::new(),
            clear: vec![INCREASE_ONE.to_owned()],
        }
    } else if two_active {
        let mut set = vec![(INCREASE_ONE.to_owned(), slot.to_owned())];
        let mut clear = Vec::new();
        if let Some(prev_one) = current_one {
            set.push((INCREASE_TWO.to_owned(), prev_one.to_owned()));
        } else {
            clear.push(INCREASE_TWO.to_owned());
        }
        BuildTap::Pick { set, clear }
    } else {
        BuildTap::Pick {
            set: vec![(INCREASE_ONE.to_owned(), slot.to_owned())],
            clear: Vec::new(),
        }
    };

    Some(AbilityBonusControls {
        two_active,
        two_action: Some(two_tap.action()),
        one_active,
        one_action: Some(one_tap.action()),
        static_one: false,
    })
}

fn standard_array_swap_tap(
    view: &CreationView,
    group: &BuildGroup,
    slot: &str,
    target_value: &str,
) -> Option<BuildTap> {
    let current = view.picks.get(slot);
    if current.map(String::as_str) == Some(target_value) {
        return None;
    }
    let mut set = vec![(slot.to_owned(), target_value.to_owned())];
    let mut clear = Vec::new();
    if let Some(other) = group.slots.iter().find(|other| {
        other.as_str() != slot && view.picks.get(*other).map(String::as_str) == Some(target_value)
    }) {
        if let Some(mine) = current {
            set.push((other.clone(), mine.clone()));
        } else if let Some(unused) = group.options.iter().find(|candidate| {
            candidate.id != target_value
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
    Some(BuildTap::Pick { set, clear })
}

struct AbilityRowContext<'a> {
    view: &'a CreationView,
    scores_group: &'a BuildGroup,
    is_point_buy: bool,
    is_standard_array: bool,
    inc_mode: Option<&'a str>,
    eligible: &'a [String],
}

fn build_ability_row(ctx: &AbilityRowContext<'_>, slot: &str, focused: bool) -> AbilityRow {
    let view = ctx.view;
    let scores_group = ctx.scores_group;
    let is_point_buy = ctx.is_point_buy;
    let is_standard_array = ctx.is_standard_array;
    let inc_mode = ctx.inc_mode;
    let eligible = ctx.eligible;
    let base_raw = view.picks.get(slot).map(String::as_str).unwrap_or("—");
    let base_num = base_raw.parse::<u8>().ok();
    let bonus_val = background_bonus_for(view, slot, inc_mode, eligible);
    let sheet_ab = view
        .sheet
        .as_ref()
        .and_then(|sheet| find_sheet_ability(sheet, slot));

    let formula = match (sheet_ab, bonus_val) {
        (Some(ability), bonus) if bonus > 0 => format!(
            "{base_raw} · +{bonus} → {} ({})",
            ability.score,
            signed(i64::from(ability.modifier))
        ),
        (Some(ability), _) => format!(
            "{base_raw} → {} ({})",
            ability.score,
            signed(i64::from(ability.modifier))
        ),
        (None, bonus) if bonus > 0 => format!("{base_raw} · +{bonus}"),
        (None, _) => format!("Base {base_raw}"),
    };

    let (dec_action, dec_cost, inc_action, inc_cost) = if is_point_buy {
        point_buy_steppers(view, scores_group, slot, base_num)
    } else if is_standard_array {
        standard_array_steppers(view, scores_group, slot, base_raw)
    } else {
        (None, None, None, None)
    };

    AbilityRow {
        slot: slot.to_owned(),
        short: short_ability(slot).to_owned(),
        name: titled(slot),
        key_for_class: is_key_ability(view, slot),
        focused: is_standard_array && focused,
        focus_action: is_standard_array.then(|| BuildTap::SelectAbility(slot.to_owned()).action()),
        formula,
        base_score: base_raw.to_owned(),
        dec_action,
        dec_cost,
        inc_action,
        inc_cost,
        bonus: bonus_controls_for(view, slot, inc_mode, eligible),
    }
}

fn point_buy_steppers(
    view: &CreationView,
    scores_group: &BuildGroup,
    slot: &str,
    base_num: Option<u8>,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let Some(current) = base_num else {
        return (None, None, None, None);
    };
    let mut allowed: Vec<u8> = scores_group
        .options
        .iter()
        .filter_map(|opt| opt.id.parse::<u8>().ok())
        .collect();
    allowed.sort_unstable();
    let Some(pos) = allowed.iter().position(|val| *val == current) else {
        return (None, None, None, None);
    };

    let cost_of = |score: u8| -> Option<i16> {
        view.point_buy.as_ref().and_then(|pb| {
            pb.costs
                .iter()
                .find_map(|(known, cost)| (*known == score).then_some(i16::from(*cost)))
        })
    };
    let remaining = view.point_buy.as_ref().map(|pb| pb.remaining);

    let (dec_action, dec_cost) = if pos > 0 {
        let lower = allowed[pos - 1];
        let refund = match (cost_of(current), cost_of(lower)) {
            (Some(now), Some(prev)) if now > prev => Some(format!("+{}pt", now - prev)),
            _ => None,
        };
        let tap = BuildTap::Pick {
            set: vec![(slot.to_owned(), lower.to_string())],
            clear: Vec::new(),
        };
        (Some(tap.action()), refund)
    } else {
        (None, None)
    };

    let (inc_action, inc_cost) = if pos + 1 < allowed.len() {
        let higher = allowed[pos + 1];
        let step_cost = match (cost_of(higher), cost_of(current)) {
            (Some(next), Some(now)) => Some(next - now),
            _ => None,
        };
        let affordable = match (step_cost, remaining) {
            (Some(cost), Some(left)) => cost <= left,
            _ => true,
        };
        let cost_label = step_cost.map(|cost| format!("{cost}pt"));
        let action = affordable.then(|| {
            BuildTap::Pick {
                set: vec![(slot.to_owned(), higher.to_string())],
                clear: Vec::new(),
            }
            .action()
        });
        (action, cost_label)
    } else {
        (None, None)
    };

    (dec_action, dec_cost, inc_action, inc_cost)
}

fn standard_array_steppers(
    view: &CreationView,
    scores_group: &BuildGroup,
    slot: &str,
    base_raw: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let mut sorted: Vec<u8> = scores_group
        .options
        .iter()
        .filter_map(|opt| opt.id.parse::<u8>().ok())
        .collect();
    sorted.sort_unstable();
    let Some(current) = base_raw.parse::<u8>().ok() else {
        return (None, None, None, None);
    };
    let Some(pos) = sorted.iter().position(|val| *val == current) else {
        return (None, None, None, None);
    };
    let dec = (pos > 0)
        .then(|| {
            standard_array_swap_tap(view, scores_group, slot, &sorted[pos - 1].to_string())
                .map(|tap| tap.action())
        })
        .flatten();
    let inc = (pos + 1 < sorted.len())
        .then(|| {
            standard_array_swap_tap(view, scores_group, slot, &sorted[pos + 1].to_string())
                .map(|tap| tap.action())
        })
        .flatten();
    (dec, None, inc, None)
}

/// Skills & Tools Allotment: sticky live counter, pickable class skills with live ability +
/// modifier preview, distinct Already-Trained skills (Background / Species), and compact tool rows.
fn skills_blocks(view: &CreationView, ui: &BuildUi, blocks: &mut Vec<Block>) -> Vec<ButtonSpec> {
    let pb = view.sheet.as_ref().map_or(2, |sheet| {
        i8::try_from(sheet.proficiency_bonus).unwrap_or(2)
    });

    for group in view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(BuildPart::Skills))
    {
        let total = group.slots.len();
        let chosen_count = group
            .slots
            .iter()
            .filter(|slot| view.picks.contains_key(*slot))
            .count();
        let percent = chosen_count
            .saturating_mul(100)
            .checked_div(total)
            .and_then(|share| u8::try_from(share).ok())
            .unwrap_or(100);
        let unit = if group.id == CLASS_SKILLS {
            "skills"
        } else if group.id == "instruments" {
            "instruments"
        } else {
            "picks"
        };
        let badge = if chosen_count >= total {
            Mark {
                text: format!("{chosen_count} of {total} {unit} · Ready"),
                tone: PillTone::Good,
            }
        } else {
            Mark {
                text: format!("{chosen_count} of {total} {unit} picked"),
                tone: PillTone::Accent,
            }
        };
        blocks.push(Block::Creator(CreatorBlock::SectionHead {
            title: group.label.clone(),
            badge: Some(badge),
            hint: (total > 1)
                .then(|| "Tap any row to toggle; tap a picked row to swap.".to_owned()),
            sticky: group.id == CLASS_SKILLS,
            progress_percent: Some(percent),
        }));

        if group.id == CLASS_SKILLS {
            let mut pickable = Vec::new();
            let mut granted = Vec::new();
            for option in &group.options {
                let is_class_pick = group
                    .slots
                    .iter()
                    .any(|slot| view.picks.get(slot) == Some(&option.id));
                let sheet_skill = view
                    .sheet
                    .as_ref()
                    .and_then(|sheet| find_sheet_skill(sheet, &option.id));
                let external_source = sheet_skill
                    .and_then(|skill| skill.source.as_deref())
                    .filter(|_| !is_class_pick);

                if let Some(source) = external_source {
                    let source_tag = compact_source_badge(source);
                    granted.push(SkillRow {
                        title: option.label.clone(),
                        ability: sheet_skill.map(|s| short_ability(&s.ability).to_owned()),
                        detail: None,
                        modifier: sheet_skill.map(|s| signed(i64::from(s.bonus))),
                        badge: Some(Mark {
                            text: source_tag,
                            tone: PillTone::Neutral,
                        }),
                        state: SkillRowState::Granted,
                        action: None,
                    });
                    continue;
                }

                let (tap, chosen) = pick_tap(view, group, &option.id);
                let state = if chosen {
                    SkillRowState::Picked
                } else if tap.is_some() {
                    SkillRowState::Available
                } else {
                    SkillRowState::Locked
                };
                let modifier = sheet_skill.map(|skill| match state {
                    SkillRowState::Available => {
                        let preview = i64::from(skill.bonus) + i64::from(pb);
                        format!("{} → {}", signed(i64::from(skill.bonus)), signed(preview))
                    }
                    _ => signed(i64::from(skill.bonus)),
                });
                let badge = match state {
                    SkillRowState::Picked => Some(Mark {
                        text: "✓ Picked".to_owned(),
                        tone: PillTone::Good,
                    }),
                    SkillRowState::Locked => Some(Mark {
                        text: "Full".to_owned(),
                        tone: PillTone::Neutral,
                    }),
                    SkillRowState::Available | SkillRowState::Granted => None,
                };
                pickable.push(SkillRow {
                    title: option.label.clone(),
                    ability: sheet_skill.map(|s| short_ability(&s.ability).to_owned()),
                    detail: None,
                    modifier,
                    badge,
                    state,
                    action: tap.map(|tap| tap.action()),
                });
            }
            blocks.push(Block::Creator(CreatorBlock::SkillList { rows: pickable }));
            if !granted.is_empty() {
                blocks.push(Block::Creator(CreatorBlock::SectionHead {
                    title: "Already trained".to_owned(),
                    badge: Some(Mark {
                        text: format!("{} granted", granted.len()),
                        tone: PillTone::Neutral,
                    }),
                    hint: Some(
                        "Granted by your background or species — no class pick needed.".to_owned(),
                    ),
                    sticky: false,
                    progress_percent: None,
                }));
                blocks.push(Block::Creator(CreatorBlock::SkillList { rows: granted }));
            }
        } else {
            let rows = group
                .options
                .iter()
                .map(|option| {
                    let (tap, chosen) = pick_tap(view, group, &option.id);
                    let state = if chosen {
                        SkillRowState::Picked
                    } else if tap.is_some() {
                        SkillRowState::Available
                    } else {
                        SkillRowState::Locked
                    };
                    let badge = match state {
                        SkillRowState::Picked => Some(Mark {
                            text: "✓ Picked".to_owned(),
                            tone: PillTone::Good,
                        }),
                        SkillRowState::Locked => Some(Mark {
                            text: "Full".to_owned(),
                            tone: PillTone::Neutral,
                        }),
                        SkillRowState::Available | SkillRowState::Granted => None,
                    };
                    SkillRow {
                        title: option.label.clone(),
                        ability: None,
                        detail: option.detail.clone(),
                        modifier: None,
                        badge,
                        state,
                        action: tap.map(|tap| tap.action()),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::SkillList { rows }));
        }
    }

    part_dock_buttons(view, ui, BuildPart::Skills)
}

fn compact_source_badge(source: &str) -> String {
    let lower = source.to_ascii_lowercase();
    if lower.contains("background") {
        "Background".to_owned()
    } else if lower.contains("human")
        || lower.contains("elf")
        || lower.contains("species")
        || lower.contains("skillful")
        || lower.contains("senses")
    {
        "Species".to_owned()
    } else {
        "Granted".to_owned()
    }
}

/// Generic part screens (Background, Equipment, Class features, Species, Languages): clean
/// upright section headers, zero narration bands, zero empty art boxes, and guided bottom dock.
fn part_blocks(
    view: &CreationView,
    ui: &BuildUi,
    part: BuildPart,
    blocks: &mut Vec<Block>,
) -> Vec<ButtonSpec> {
    for group in view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
    {
        let total = group.slots.len();
        let chosen_count = group
            .slots
            .iter()
            .filter(|slot| view.picks.contains_key(*slot))
            .count();
        let badge = if total > 1 {
            Some(if chosen_count >= total {
                Mark {
                    text: format!("{chosen_count} of {total} · Ready"),
                    tone: PillTone::Good,
                }
            } else {
                Mark {
                    text: format!("{chosen_count} of {total} chosen"),
                    tone: PillTone::Accent,
                }
            })
        } else {
            None
        };
        let progress = (total > 1).then(|| u8::try_from((chosen_count * 100) / total).unwrap_or(0));
        blocks.push(Block::Creator(CreatorBlock::SectionHead {
            title: group.label.clone(),
            badge,
            hint: (total > 1).then(|| "Tap any option to toggle or swap.".to_owned()),
            sticky: false,
            progress_percent: progress,
        }));

        if group.id == "background" {
            let cards = group
                .options
                .iter()
                .map(|option| {
                    let selected = view.picks.get(&group.slots[0]) == Some(&option.id);
                    let badge = option
                        .not_in_play
                        .as_ref()
                        .map(|_| Mark {
                            text: "Not in play yet".to_owned(),
                            tone: PillTone::Neutral,
                        })
                        .or_else(|| {
                            selected.then(|| Mark {
                                text: "✓ Chosen".to_owned(),
                                tone: PillTone::Good,
                            })
                        });
                    CreatorOptionCard {
                        title: option.label.clone(),
                        body: option.not_in_play.clone(),
                        tags: option.tags.clone(),
                        badge,
                        selected,
                        action: Some(
                            BuildTap::Pick {
                                set: vec![(group.slots[0].clone(), option.id.clone())],
                                clear: Vec::new(),
                            }
                            .action(),
                        ),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::OptionCards { cards }));
            if let Some(chosen) = selected_option(view, "background")
                && let Some(detail) = &chosen.detail
            {
                blocks.push(Block::Creator(CreatorBlock::BackgroundStory {
                    title: format!("{} story", chosen.label),
                    story: detail.clone(),
                    backstory_action: BuildTap::Open(Some(BuildPart::Backstory)).action(),
                }));
            }
        } else if matches!(
            group.id.as_str(),
            "class-equipment" | "background-equipment"
        ) {
            let cards = group
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| {
                    let selected = view.picks.get(&group.slots[0]) == Some(&option.id);
                    let cleaned = clean_equipment_pick(view, &option.label);
                    let is_gold_only = cleaned.ends_with("GP") && !cleaned.contains(',');
                    let title = if is_gold_only {
                        format!("Starting gold ({cleaned})")
                    } else if index == 0 {
                        "Starting kit".to_owned()
                    } else {
                        format!("Option {}", index + 1)
                    };
                    let body = (!is_gold_only).then_some(cleaned);
                    CreatorOptionCard {
                        title,
                        body,
                        tags: Vec::new(),
                        badge: selected.then(|| Mark {
                            text: "✓ Chosen".to_owned(),
                            tone: PillTone::Good,
                        }),
                        selected,
                        action: Some(
                            BuildTap::Pick {
                                set: vec![(group.slots[0].clone(), option.id.clone())],
                                clear: Vec::new(),
                            }
                            .action(),
                        ),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::OptionCards { cards }));
        } else if is_card_group(group) {
            let cards = group
                .options
                .iter()
                .map(|option| {
                    let selected = view.picks.get(&group.slots[0]) == Some(&option.id);
                    CreatorOptionCard {
                        title: option.label.clone(),
                        body: option.detail.clone().or_else(|| option.not_in_play.clone()),
                        tags: option.tags.clone(),
                        badge: selected.then(|| Mark {
                            text: "✓ Chosen".to_owned(),
                            tone: PillTone::Good,
                        }),
                        selected,
                        action: Some(
                            BuildTap::Pick {
                                set: vec![(group.slots[0].clone(), option.id.clone())],
                                clear: Vec::new(),
                            }
                            .action(),
                        ),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::OptionCards { cards }));
        } else {
            let single_slot = group.slots.len() == 1;
            let rows = group
                .options
                .iter()
                .map(|option| {
                    let (tap, chosen) = pick_tap(view, group, &option.id);
                    let tap = if single_slot && chosen { None } else { tap };
                    let state = if chosen {
                        SkillRowState::Picked
                    } else if tap.is_some() {
                        SkillRowState::Available
                    } else {
                        SkillRowState::Locked
                    };
                    let badge = if chosen {
                        Some(Mark {
                            text: "✓ Chosen".to_owned(),
                            tone: PillTone::Good,
                        })
                    } else if option.not_in_play.is_some() {
                        Some(Mark {
                            text: "Not in play yet".to_owned(),
                            tone: PillTone::Neutral,
                        })
                    } else if state == SkillRowState::Locked {
                        Some(Mark {
                            text: "Full".to_owned(),
                            tone: PillTone::Neutral,
                        })
                    } else {
                        None
                    };
                    SkillRow {
                        title: option.label.clone(),
                        ability: None,
                        detail: option.detail.clone().or_else(|| option.not_in_play.clone()),
                        modifier: None,
                        badge,
                        state,
                        action: tap.map(|tap| tap.action()),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::SkillList { rows }));
        }
    }

    part_dock_buttons(view, ui, part)
}

fn part_dock_buttons(view: &CreationView, ui: &BuildUi, current: BuildPart) -> Vec<ButtonSpec> {
    let next = next_part_after(view, current);
    let primary = match next {
        Some(next_part) => button(
            &format!("Save & Continue: {}", next_part.short_title()),
            ButtonKind::Primary,
            &BuildTap::Open(Some(next_part)),
            !ui.busy,
        ),
        None => button(
            "Save & Continue",
            ButtonKind::Primary,
            &BuildTap::Open(None),
            !ui.busy,
        ),
    };
    vec![
        button(
            "Overview",
            ButtonKind::Secondary,
            &BuildTap::Open(None),
            !ui.busy,
        ),
        primary,
    ]
}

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
    (None, false)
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
                    action: Some(crate::seat::screen::LobbyTap::View(picture.clone()).action()),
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
                "Generate ref sheet & photos",
                ButtonKind::Secondary,
                &BuildTap::GeneratePack,
                !busy,
            )],
        });
    }
}

/// Shows the saved character's revision, account link control, and base-reset action for new
/// campaigns inside the expanded Save & share section.
fn account_and_base_blocks(view: &CreationView, busy: bool, blocks: &mut Vec<Block>) {
    let status = match &view.account_id {
        Some(account) => format!(
            "Saved hero (rev {}) — tied to {account}",
            view.revision.max(1)
        ),
        None if view.revision > 0 => {
            format!(
                "Saved hero (rev {}) — link an account to sync across campaigns.",
                view.revision
            )
        }
        None => "Link your account to keep this hero's photos and base snapshot across campaigns."
            .to_owned(),
    };
    blocks.push(banner(PillTone::Neutral, &status));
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
