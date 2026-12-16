//! Story tab (`Now | Journal | Leads`), Storyteller narration beats, and character portrait lookup.

use super::nav::{LOOK_PAGE, TALK_PAGE};
use super::shared::{blocks, button, chip, heading, hero_portrait_of_pages, mark, speakable_of};
use super::tap::PageTap;
use crate::lobby::model::BubbleTone;
use crate::pages::wire::{MapPlace, SeatPages};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::nav::page_action;
use crate::phone_kit::page::{Block, Chip, Row};
use crate::phone_kit::shell::{ButtonKind, PillTone};
use crate::phone_kit::talk::ThreadLine;
use crate::seat::wire::{SeatView, StoryLine, TableHero};

/// The active segment of the Story tab (`Now | Journal | Leads`), defaulting to `Now` so the
/// Storyteller narration feed leads above the fold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StorySegment {
    #[default]
    Now,
    Journal,
    Leads,
}

impl StorySegment {
    pub const ALL: [Self; 3] = [Self::Now, Self::Journal, Self::Leads];

    pub fn label(self) -> &'static str {
        match self {
            Self::Now => "Now",
            Self::Journal => "Journal",
            Self::Leads => "Leads",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Journal => "journal",
            Self::Leads => "leads",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|seg| seg.key() == key)
    }
}

/// Live data feeding the Story tab's spoiler-free Adventure Journal & Leads Summary.
#[derive(Debug, Clone, Copy)]
pub struct StoryJournalInput<'a> {
    pub view: &'a SeatView,
    pub pages: Option<&'a SeatPages>,
}

/// Filters chronological story lines down to Storyteller narration beats only (never player
/// chatter or NPC dialogue).
pub fn storyteller_beats(lines: &[StoryLine]) -> Vec<&StoryLine> {
    lines
        .iter()
        .filter(|line| line.speaker.is_none() && !line.you && !line.text.trim().is_empty())
        .collect()
}

/// Builds the Story tab for the default `Now` segment (narration beats first).
pub fn story_journal_panels(input: &StoryJournalInput<'_>) -> PhonePanels {
    story_journal_panels_for(input, StorySegment::Now)
}

fn name_matches_needle(id: &str, name: &str, needle: &str, lower_needle: &str) -> bool {
    if id.eq_ignore_ascii_case(needle) || name.eq_ignore_ascii_case(needle) {
        return true;
    }
    let lower_name = name.to_ascii_lowercase();
    if lower_needle.contains(&lower_name) {
        return true;
    }
    if let Some(first) = lower_name.split_whitespace().next()
        && first.len() >= 4
        && lower_needle.contains(first)
    {
        return true;
    }
    false
}

fn hero_media(hero: &TableHero) -> Option<&str> {
    hero.pack
        .headshot
        .picture()
        .or_else(|| hero.pack.portrait.picture())
        .or(hero.portrait.as_deref())
}

/// Resolves a character's display name and portrait media from the live `SeatView` + `SeatPages`
/// by exact id/name or substring match (used by Story, Act prompts, Wait strip, and `"To"` chip).
/// Prefers scene NPCs/keepers before falling back to party heroes so `"How does Rihanna answer
/// Derren Pike?"` resolves to Derren Pike's portrait.
pub fn resolve_character_portrait(
    view: &SeatView,
    pages: Option<&SeatPages>,
    needle: &str,
) -> Option<(String, String)> {
    let lower = needle.to_ascii_lowercase();
    if let Some(pages) = pages {
        for person in speakable_of(pages) {
            if let Some(portrait) = person.portrait.as_deref()
                && name_matches_needle(&person.id, &person.name, needle, &lower)
            {
                return Some((person.name.clone(), portrait.to_owned()));
            }
        }
    }
    for player in &view.players {
        if let Some(hero) = &player.hero
            && let Some(portrait) = hero_media(hero)
            && name_matches_needle(&hero.name, &hero.name, needle, &lower)
        {
            return Some((hero.name.clone(), portrait.to_owned()));
        }
    }
    None
}

fn seat_hero_portrait(view: &SeatView, pages: Option<&SeatPages>) -> Option<String> {
    pages.and_then(hero_portrait_of_pages).or_else(|| {
        view.players
            .iter()
            .find(|p| p.you)
            .and_then(|p| p.hero.as_ref())
            .and_then(|hero| hero_media(hero).map(str::to_owned))
    })
}

fn story_feed_line(
    view: &SeatView,
    pages: Option<&SeatPages>,
    hero_name: &str,
    line: &StoryLine,
) -> ThreadLine {
    if line.you {
        return ThreadLine {
            speaker: hero_name.to_owned(),
            voice: BubbleTone::Hero,
            text: line.text.clone(),
            portrait: seat_hero_portrait(view, pages),
            crop: None,
        };
    }
    if let Some(raw) = line.speaker.as_deref() {
        let resolved = resolve_character_portrait(view, pages, raw);
        let name = resolved
            .as_ref()
            .map(|(n, _)| n.clone())
            .or_else(|| {
                pages.and_then(|p| {
                    speakable_of(p)
                        .into_iter()
                        .find(|person| person.id == raw || person.name.eq_ignore_ascii_case(raw))
                        .map(|person| person.name.clone())
                })
            })
            .unwrap_or_else(|| raw.to_owned());
        let voice = if view.players.iter().any(|p| {
            p.hero
                .as_ref()
                .is_some_and(|h| h.name.eq_ignore_ascii_case(&name))
        }) {
            BubbleTone::Ally
        } else {
            BubbleTone::Npc
        };
        return ThreadLine {
            speaker: name,
            voice,
            text: line.text.clone(),
            portrait: resolved.map(|(_, media)| media),
            crop: None,
        };
    }
    ThreadLine {
        speaker: "Storyteller".to_owned(),
        voice: BubbleTone::Narrator,
        text: line.text.clone(),
        portrait: None,
        crop: None,
    }
}

fn now_blocks(
    view: &SeatView,
    pages: Option<&SeatPages>,
    location_title: &str,
    page: &mut Vec<Block>,
) {
    let story = view.story.as_deref();
    let hero_name = story.map_or("Hero", |s| s.hero.as_str());
    let lines = story.map_or(&[][..], |story| story.lines.as_slice());
    let beats = storyteller_beats(lines);
    page.push(heading(location_title, Some("Newest first".to_owned())));
    let feed: Vec<ThreadLine> = beats
        .into_iter()
        .rev()
        .map(|line| story_feed_line(view, pages, hero_name, line))
        .collect();
    if !feed.is_empty() {
        page.push(Block::Feed { lines: feed });
    } else if let Some(end) = view.day_end {
        let (said, next) = end.player_words();
        page.push(Block::Rows {
            rows: vec![Row {
                label: "Session complete".to_owned(),
                value: Some(said.to_owned()),
                because: Some(next.to_owned()),
                change: None,
                mark: None,
                picture: None,
                action: None,
            }],
        });
    } else {
        page.push(Block::Paragraph {
            text: "The adventure is just beginning. Storyteller beats will appear here as \
                   scenes unfold."
                .to_owned(),
        });
    }
    page.push(Block::Buttons {
        buttons: vec![button(
            "Open conversation in Talk",
            ButtonKind::Secondary,
            page_action(TALK_PAGE),
        )],
    });
}

fn journal_blocks(
    pages: Option<&SeatPages>,
    active_place: Option<&MapPlace>,
    location_title: &str,
    page: &mut Vec<Block>,
) {
    page.push(heading("Scene & people", Some(location_title.to_owned())));
    if let Some(place) = active_place
        && let Some(summary) = place.summary.as_deref().filter(|s| !s.trim().is_empty())
    {
        page.push(Block::Rows {
            rows: vec![Row {
                label: place.name.clone(),
                value: Some(summary.to_owned()),
                because: None,
                change: Some("Map".to_owned()),
                mark: Some(mark("Here", PillTone::Accent)),
                picture: place.plate.clone(),
                action: Some(PageTap::OpenPlace(place.id.clone()).action()),
            }],
        });
    }
    let Some(pages) = pages else {
        return;
    };
    let people = speakable_of(pages);
    if !people.is_empty() {
        page.push(heading("People here", None));
        let people_rows: Vec<Row> = people
            .into_iter()
            .map(|person| Row {
                label: person.name.clone(),
                value: None,
                because: person.about.clone(),
                change: Some(String::new()),
                mark: None,
                picture: person.portrait.clone(),
                action: Some(PageTap::TalkWith(person.id.clone()).action()),
            })
            .collect();
        page.push(Block::Rows { rows: people_rows });
    } else if let Some(place) = active_place
        && !place.npcs.is_empty()
    {
        let people_chips: Vec<Chip> = place
            .npcs
            .iter()
            .map(|name| chip(name.clone(), false, page_action(TALK_PAGE)))
            .collect();
        page.push(Block::Chips {
            label: "People here".to_owned(),
            chips: people_chips,
        });
    }
    if !pages.things.is_empty() {
        let sight_chips: Vec<Chip> = pages
            .things
            .iter()
            .map(|thing| chip(thing.name.clone(), false, page_action(LOOK_PAGE)))
            .collect();
        page.push(Block::Chips {
            label: "In sight".to_owned(),
            chips: sight_chips,
        });
    }
    if !pages.places.is_empty() {
        let place_rows: Vec<Row> = pages
            .places
            .iter()
            .map(|place| Row {
                label: place.name.clone(),
                value: None,
                because: None,
                change: Some(String::new()),
                mark: place.here.then(|| mark("Here", PillTone::Accent)),
                picture: None,
                action: Some(PageTap::OpenPlace(place.id.clone()).action()),
            })
            .collect();
        page.push(heading("Discovered places", None));
        page.push(Block::Rows { rows: place_rows });
    }
}

fn leads_blocks(pages: Option<&SeatPages>, page: &mut Vec<Block>) {
    page.push(heading("Current leads", None));
    let lead_rows: Vec<Row> = pages
        .map(|pages| {
            pages
                .places
                .iter()
                .filter(|place| !place.open_hooks.is_empty())
                .map(|place| Row {
                    label: place.name.clone(),
                    value: Some(place.open_hooks.join("\n")),
                    because: place.here.then(|| "Current location".to_owned()),
                    change: Some("Map".to_owned()),
                    mark: Some(mark("Lead", PillTone::Accent)),
                    picture: None,
                    action: Some(PageTap::OpenPlace(place.id.clone()).action()),
                })
                .collect()
        })
        .unwrap_or_default();
    if !lead_rows.is_empty() {
        page.push(Block::Rows { rows: lead_rows });
    } else {
        page.push(Block::Paragraph {
            text: "No open leads logged yet. Explore and talk to uncover new threads.".to_owned(),
        });
    }
}

/// Builds the spoiler-free Story tab with a top segmented control (`Now | Journal | Leads`):
/// - `Now` (default): full newest-first portrait-attributed story feed immediately above the fold.
/// - `Journal`: scene summary, people with portraits, visible and discovered places.
/// - `Leads`: open leads from visited/discovered atlas nodes (redacted server-side until visited).
pub fn story_journal_panels_for(
    input: &StoryJournalInput<'_>,
    segment: StorySegment,
) -> PhonePanels {
    let view = input.view;
    let pages = input.pages;
    let story = view.story.as_deref();
    let active_place = pages.and_then(|pages| pages.places.iter().find(|place| place.here));
    let location = story
        .and_then(|story| story.place.as_deref())
        .or_else(|| pages.and_then(|pages| pages.place.as_deref()))
        .or_else(|| active_place.map(|place| place.name.as_str()));

    let mut page: Vec<Block> = vec![Block::Chips {
        label: String::new(),
        chips: StorySegment::ALL
            .into_iter()
            .map(|choice| {
                chip(
                    choice.label(),
                    choice == segment,
                    PageTap::StorySegment(choice).action(),
                )
            })
            .collect(),
    }];

    let location_title = location.unwrap_or("Story");
    match segment {
        StorySegment::Now => now_blocks(view, pages, location_title, &mut page),
        StorySegment::Journal => journal_blocks(pages, active_place, location_title, &mut page),
        StorySegment::Leads => leads_blocks(pages, &mut page),
    }

    blocks(page)
}
