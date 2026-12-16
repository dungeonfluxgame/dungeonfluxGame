//! Typed mobile presentation blocks for the Character Creator (`pages::build`).

use serde::{Deserialize, Serialize};

use crate::phone_kit::page::Mark;
use crate::phone_kit::shell::{ButtonSpec, PillTone};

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
