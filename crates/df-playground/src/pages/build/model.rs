//! Core data types, UI state, field IDs, and tap-action grammar for the Character Creator
//! (`pages::build`).

use super::super::creation::CreationView;

const BUILD_PREFIX: &str = "build:";
pub(super) const STANDARD_ARRAY: &str = "standard-array";
pub(super) const POINT_BUY: &str = "point-buy";
pub(super) const ABILITY_METHOD: &str = "ability-method";
pub(super) const ABILITY_SCORES: &str = "ability-scores";
pub(super) const ABILITY_INCREASE: &str = "ability-increase";
pub(super) const TWO_AND_ONE: &str = "two-and-one";
pub(super) const ONE_EACH: &str = "one-each";
pub(super) const INCREASES: &str = "increases";
pub(super) const INCREASE_TWO: &str = "increase-two";
pub(super) const INCREASE_ONE: &str = "increase-one";
pub(super) const CLASS_SKILLS: &str = "class-skills";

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
    pub(super) const FLOW: [Self; 8] = [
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

    pub(super) fn title(self) -> &'static str {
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

    pub(super) fn short_title(self) -> &'static str {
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
    pub(super) fn of(group: &str) -> Option<Self> {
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
