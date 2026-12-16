//! The phone's hero build after Lock in (`planning/phone-and-creation.md` P3): the quick hero
//! review hub and focused editors for abilities, skills, backstory, background, class features,
//! equipment, species, and languages.
//!
//! Decided here from the host's `CreationView`, so native tests cover what each screen shows and
//! what each tap sends; the browser only draws it (`phone_kit::draw::creator`). Every derived
//! score, modifier, skill bonus, key ability, and point-buy cost comes from the host.

mod abilities;
mod backstory;
mod blocks;
mod model;
mod parts;
mod review;
mod shared;
mod skills;

pub use blocks::{
    AbilityBadge, AbilityBarMode, AbilityBonusControls, AbilityRow, BackstoryDiffView,
    BackstoryStudioView, CreatorBlock, CreatorChip, CreatorOptionCard, ReviewItem, SkillRow,
    SkillRowState, VitalCell,
};
pub use model::{
    ACCOUNT_FIELD_ID, BACKSTORY_DETAILS_FIELD_ID, BACKSTORY_PROMPT_FIELD_ID,
    BACKSTORY_QUICK_FIELD_ID, BackstoryCue, BackstoryDraft, BuildBusyAction, BuildInput, BuildPart,
    BuildTap, BuildUi, CreatorDrawer,
};
pub(crate) use review::pack_gallery_blocks;

use abilities::abilities_blocks;
use backstory::backstory_blocks;
use parts::part_blocks;
use review::review;
use shared::{banner, titled};
use skills::skills_blocks;

use crate::phone_kit::PhonePanels;
use crate::phone_kit::page::Block;
use crate::phone_kit::shell::{LoadingState, PhoneHeader, PillTone};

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
