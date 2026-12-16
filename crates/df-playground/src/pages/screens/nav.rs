//! Page keys, tab classification, bounded navigation history, and table wait badges/banners.

use crate::pages::sheet::{HERO_PAGE, ROLL_PAGE};
use crate::phone_kit::nav::page_action;
use crate::phone_kit::shell::{TabBadge, TabKey};
use crate::seat::wire::SeatView;

/// The live phone's primary Act tab (default landing screen in play).
pub const ACT_PAGE: &str = "act";
/// The live phone's Story tab (Adventure Journal & Current Thread).
pub const STORY_PAGE: &str = "story";
/// The page of what the character carries.
pub const BAG_PAGE: &str = "bag";
pub const TALK_PAGE: &str = "talk";
pub const NOTES_PAGE: &str = "notes";
pub const MAP_PAGE: &str = "map";
/// The clue board, as the shared screen shows it (`app::pages::clues_board`).
pub const CLUES_PAGE: &str = "clues";
pub const LOOK_PAGE: &str = "look";
/// Every painting the character made.
pub const GALLERY_PAGE: &str = "gallery";
/// In-app credits and legal attribution page (SRD 5.2.1 CC-BY-4.0), reached from "More".
pub const CREDITS_PAGE: &str = "credits";

/// Maximum entries kept in the mobile in-app navigation back stack.
pub const NAV_HISTORY_MAX: usize = 20;

/// The page of one item: `item-<id>`.
pub(super) const ITEM_PREFIX: &str = "item-";
/// The page of one painting: `painting-<id>`.
pub(super) const PAINTING_PREFIX: &str = "painting-";
/// The page of one shop here: `shop-<id>`, its keeper's id.
pub(super) const SHOP_PREFIX: &str = "shop-";

/// Whether `page` is a top-level tab or More-grid root (where the header Back pill is hidden so
/// peer tabs keep identical header geometry).
pub fn is_tab_root(page: &str) -> bool {
    matches!(
        page,
        ACT_PAGE
            | STORY_PAGE
            | TALK_PAGE
            | ROLL_PAGE
            | BAG_PAGE
            | CLUES_PAGE
            | MAP_PAGE
            | HERO_PAGE
            | NOTES_PAGE
    )
}

/// The page of the item `id`.
pub fn item_page(id: &str) -> String {
    format!("{ITEM_PREFIX}{id}")
}

/// The page of the painting `id`.
pub fn painting_page(id: &str) -> String {
    format!("{PAINTING_PREFIX}{id}")
}

/// The page of the shop `id`.
pub fn shop_page(id: &str) -> String {
    format!("{SHOP_PREFIX}{id}")
}

/// The panel of the tab bar a live page belongs to; none for a page that is not one of these (the
/// paintings and close looks, reached from "more", which then lights).
pub fn tab_of(page: &str) -> Option<TabKey> {
    match page {
        BAG_PAGE => Some(TabKey::Inventory),
        TALK_PAGE => Some(TabKey::Talk),
        NOTES_PAGE => Some(TabKey::Notebook),
        MAP_PAGE => Some(TabKey::Map),
        CLUES_PAGE => Some(TabKey::Clues),
        _ if page.starts_with(ITEM_PREFIX) => Some(TabKey::Inventory),
        // A shop is reached from Act.
        _ if page.starts_with(SHOP_PREFIX) => Some(TabKey::Act),
        _ => None,
    }
}

/// Bounded in-app mobile navigation history stack for live-play tabs and sub-pages.
///
/// Tracks the active page key, deduplicates consecutive identical states, caps retained back
/// entries at `max_entries` (default [`NAV_HISTORY_MAX`]), and pops cleanly on Back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavHistory {
    current: String,
    back: Vec<String>,
    max_entries: usize,
}

impl Default for NavHistory {
    fn default() -> Self {
        Self::new(ACT_PAGE)
    }
}

impl NavHistory {
    /// Creates a new history stack rooted at `root` with the default cap ([`NAV_HISTORY_MAX`]).
    pub fn new(root: &str) -> Self {
        Self::with_capacity(root, NAV_HISTORY_MAX)
    }

    /// Creates a new history stack rooted at `root` retaining at most `max_entries` back items.
    pub fn with_capacity(root: &str, max_entries: usize) -> Self {
        Self {
            current: root.to_owned(),
            back: Vec::new(),
            max_entries: max_entries.max(1),
        }
    }

    /// The currently active page key.
    pub fn current(&self) -> &str {
        &self.current
    }

    /// Whether there is at least one earlier page to pop back to.
    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Number of retained entries in the back stack.
    pub fn depth(&self) -> usize {
        self.back.len()
    }

    /// Records a forward transition to `page`. Ignores empty or identical consecutive states.
    pub fn visit(&mut self, page: &str) -> bool {
        if page.is_empty() || page == self.current {
            return false;
        }
        let previous = std::mem::replace(&mut self.current, page.to_owned());
        if self.back.last().map(String::as_str) != Some(previous.as_str()) {
            self.back.push(previous);
            while self.back.len() > self.max_entries {
                self.back.remove(0);
            }
        }
        true
    }

    /// Pops the most recent earlier page and makes it current; returns `None` at the root.
    pub fn pop(&mut self) -> Option<String> {
        let previous = self.back.pop()?;
        self.current = previous.clone();
        Some(previous)
    }

    /// Resets the active page to `root` and clears the back stack.
    pub fn reset(&mut self, root: &str) {
        self.current = root.to_owned();
        self.back.clear();
    }
}

/// What the table waits on from this seat now: its open question (the prompt) and the roll it
/// called (its title). The phone marks the tab each waits on and puts a line on every other page,
/// and never moves the player off the page they are reading.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableWaits {
    pub ask: Option<String>,
    pub roll: Option<String>,
}

/// The line on a page that says the table waits, and the tap that goes to where it is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitBanner {
    pub text: String,
    pub action: String,
}

impl TableWaits {
    /// What the seat's view says the table waits on.
    pub fn of(view: &SeatView) -> Self {
        Self {
            ask: view.ask.as_ref().map(|ask| ask.prompt.clone()),
            roll: view.pending_roll.as_ref().map(|roll| roll.title.clone()),
        }
    }

    /// A pulsing dot on Act while a question is open, and on Roll while a roll is called.
    pub fn badges(&self) -> Vec<TabBadge> {
        [
            (TabKey::Act, self.ask.is_some()),
            (TabKey::Roll, self.roll.is_some()),
        ]
        .into_iter()
        .filter(|(_, waits)| *waits)
        .map(|(tab, _)| TabBadge {
            tab,
            count: 0,
            waiting: true,
        })
        .collect()
    }

    /// The slim single-line status strip on `page`: the open question on any page but Act, else
    /// the called roll on any page but Act and Roll. Strips the leading `"How does <Hero> "` /
    /// `"What does <Hero> "` framing so the action and target NPC name stay intact even on 360px
    /// screens.
    pub fn banner(&self, page: &str) -> Option<WaitBanner> {
        let act = TabKey::Act.page_key();
        if let Some(prompt) = self.ask.as_ref().filter(|_| page != act) {
            let trimmed = prompt.trim().trim_end_matches('?').trim();
            let concise = concise_ask_clause(trimmed);
            let text = if concise.is_empty() {
                "Your turn — tap to act".to_owned()
            } else {
                format!("Your turn — {concise}")
            };
            return Some(WaitBanner {
                text,
                action: page_action(act),
            });
        }
        let roll = ROLL_PAGE;
        self.roll
            .as_ref()
            .filter(|_| page != act && page != roll)
            .map(|title| WaitBanner {
                text: format!("Roll called: {title}"),
                action: page_action(roll),
            })
    }
}

/// Extracts the action + target clause from a table prompt (e.g. `"How does Rihanna answer Derren
/// Pike"` -> `"answer Derren Pike"`) so the wait strip stays single-line without ever dropping the
/// person being addressed.
fn concise_ask_clause(trimmed: &str) -> &str {
    for prefix in ["How does ", "What does ", "Does "] {
        if let Some(rest) = trimmed.strip_prefix(prefix)
            && let Some((_, clause)) = rest.split_once(' ')
        {
            let clause = clause.trim();
            if !clause.is_empty() {
                return clause;
            }
        }
    }
    for prefix in ["How do you ", "What do you "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let rest = rest.trim();
            if !rest.is_empty() {
                return rest;
            }
        }
    }
    trimmed
}
