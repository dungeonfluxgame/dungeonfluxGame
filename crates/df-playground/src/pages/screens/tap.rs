//! Typed live-page tap actions (`PageTap`) carried as `data-action` attributes.

use super::notes::NotesFilter;
use super::story::StorySegment;

const TAP_PREFIX: &str = "pages:";

/// A tap on a live page, carried by its element as `data-action`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageTap {
    /// Say the line of suggested card `index` of what the table asks now.
    Say(usize),
    /// Speak to the person `id`, or to the room.
    Address(Option<String>),
    /// Send the Talk page's words.
    Send,
    Filter(NotesFilter),
    /// Keep the Notebook's note.
    Write,
    /// Snap the main screen.
    Snap,
    /// Keep the story's line of the id `line`.
    Keep(u64),
    /// A place on the map that cannot be gone to now: `id`.
    Refused(String),
    /// Select a place node on the Living Atlas map to inspect its detail card: `id`.
    SelectPlace(String),
    /// Travel to a reachable place on the Living Atlas map: `id`.
    Travel(String),
    /// Trade with the keeper `id`: Talk opens with them addressed and a line ready.
    Trade(String),
    /// Use one of the item `id`.
    Use(String),
    /// Drop one of the item `id`.
    Drop(String),
    /// Offer one of the item `id` for nothing to the one the player speaks to.
    Give(String),
    /// Offer one of the item `id` for its price to the one the player speaks to.
    Sell(String),
    /// Start or stop a recording of the player's words for the Talk field.
    Mic,
    /// Cancel an active microphone recording or in-flight transcription.
    MicCancel,
    /// Turn the seat's talking by voice on or off.
    Speaking(bool),
    /// Open the clue `id` full screen on this phone.
    Clue(String),
    /// Close the clue open full screen on this phone; the table is not told.
    CloseClue,
    /// Show the clue `id` full screen on the shared screen, in place of any shown.
    ShowClue(String),
    /// Take the clue the shared screen shows off it, whoever put it up.
    TakeClueOff,
    /// Buy `qty` of the item `item` at the shop `shop` (its keeper's id).
    Buy {
        shop: String,
        item: String,
        qty: u32,
    },
    /// Step back one entry on the live phone's bounded in-app navigation history stack.
    NavBack,
    /// Open Talk addressed directly to the person `id` (from the Story Adventure Journal).
    TalkWith(String),
    /// Open the Living Atlas map with place `id` selected (from the Story Adventure Journal).
    OpenPlace(String),
    /// Switch the active Story tab segment (`Now | Journal | Leads`).
    StorySegment(StorySegment),
    /// Cast the spell `spell` (its id) at `level` (0 for a cantrip), as a ritual when `ritual`.
    Cast {
        spell: String,
        level: u8,
        ritual: bool,
        /// The source of the grant the button shows (`class`, `feat`, `species`, `feature`).
        source: String,
    },
}

impl PageTap {
    pub fn action(&self) -> String {
        let word = match self {
            Self::Say(index) => format!("say-{index}"),
            Self::Address(None) => "to-room".to_owned(),
            Self::Address(Some(id)) => format!("to-{id}"),
            Self::Send => "send".to_owned(),
            Self::Filter(filter) => format!("filter-{}", filter.key()),
            Self::Write => "write".to_owned(),
            Self::Snap => "snap".to_owned(),
            Self::Keep(line) => format!("keep-{line}"),
            Self::Refused(id) => format!("refused-{id}"),
            Self::SelectPlace(id) => format!("place-{id}"),
            Self::Travel(id) => format!("travel-{id}"),
            Self::Trade(id) => format!("trade-{id}"),
            Self::Use(id) => format!("use-{id}"),
            Self::Drop(id) => format!("drop-{id}"),
            Self::Give(id) => format!("give-{id}"),
            Self::Sell(id) => format!("sell-{id}"),
            Self::Mic => "mic".to_owned(),
            Self::MicCancel => "mic-cancel".to_owned(),
            Self::Speaking(true) => "speaking-on".to_owned(),
            Self::Speaking(false) => "speaking-off".to_owned(),
            Self::Clue(id) => format!("clue-{id}"),
            Self::CloseClue => "close-clue".to_owned(),
            Self::ShowClue(id) => format!("show-clue-{id}"),
            Self::TakeClueOff => "take-clue-off".to_owned(),
            Self::NavBack => "nav-back".to_owned(),
            Self::TalkWith(id) => format!("talk-with-{id}"),
            Self::OpenPlace(id) => format!("open-place-{id}"),
            Self::StorySegment(segment) => format!("story-seg-{}", segment.key()),
            // Ids are lowercase letters, digits, `_` and `-`: the dot cannot be in one.
            Self::Buy { shop, item, qty } => format!("buy-{qty}-{shop}.{item}"),
            Self::Cast {
                spell,
                level,
                ritual,
                source,
            } => format!(
                "cast-{}{level}-{source}.{spell}",
                if *ritual { "ritual-" } else { "" }
            ),
        };
        format!("{TAP_PREFIX}{word}")
    }

    /// The tap an action names, or `None` for another control's.
    pub fn from_action(action: &str) -> Option<Self> {
        let word = action.strip_prefix(TAP_PREFIX)?;
        let index = |prefix: &str| word.strip_prefix(prefix)?.parse::<usize>().ok();
        let id = |prefix: &str| {
            word.strip_prefix(prefix)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        };
        match word {
            "to-room" => Some(Self::Address(None)),
            "send" => Some(Self::Send),
            "write" => Some(Self::Write),
            "snap" => Some(Self::Snap),
            "mic" => Some(Self::Mic),
            "mic-cancel" => Some(Self::MicCancel),
            "speaking-on" => Some(Self::Speaking(true)),
            "speaking-off" => Some(Self::Speaking(false)),
            "close-clue" => Some(Self::CloseClue),
            "take-clue-off" => Some(Self::TakeClueOff),
            "nav-back" => Some(Self::NavBack),
            _ => index("say-")
                .map(Self::Say)
                .or_else(|| {
                    word.strip_prefix("keep-")
                        .and_then(|line| line.parse::<u64>().ok())
                        .map(Self::Keep)
                })
                .or_else(|| {
                    word.strip_prefix("filter-")
                        .and_then(NotesFilter::from_key)
                        .map(Self::Filter)
                })
                .or_else(|| {
                    word.strip_prefix("story-seg-")
                        .and_then(StorySegment::from_key)
                        .map(Self::StorySegment)
                })
                .or_else(|| id("talk-with-").map(Self::TalkWith))
                .or_else(|| id("open-place-").map(Self::OpenPlace))
                .or_else(|| id("to-").map(|id| Self::Address(Some(id))))
                .or_else(|| id("refused-").map(Self::Refused))
                .or_else(|| id("place-").map(Self::SelectPlace))
                .or_else(|| id("travel-").map(Self::Travel))
                .or_else(|| id("trade-").map(Self::Trade))
                .or_else(|| id("use-").map(Self::Use))
                .or_else(|| id("drop-").map(Self::Drop))
                .or_else(|| id("give-").map(Self::Give))
                .or_else(|| id("sell-").map(Self::Sell))
                .or_else(|| id("show-clue-").map(Self::ShowClue))
                .or_else(|| id("clue-").map(Self::Clue))
                .or_else(|| {
                    let (qty, ware) = word.strip_prefix("buy-")?.split_once('-')?;
                    let (shop, item) = ware.split_once('.')?;
                    let named = |id: &str| Some(id).filter(|id| !id.is_empty()).map(str::to_owned);
                    Some(Self::Buy {
                        shop: named(shop)?,
                        item: named(item)?,
                        qty: qty.parse().ok()?,
                    })
                })
                .or_else(|| {
                    let cast = word.strip_prefix("cast-")?;
                    let (ritual, cast) = match cast.strip_prefix("ritual-") {
                        Some(rest) => (true, rest),
                        None => (false, cast),
                    };
                    let (level, grant) = cast.split_once('-')?;
                    let (source, spell) = grant.split_once('.')?;
                    Some(Self::Cast {
                        spell: Some(spell).filter(|spell| !spell.is_empty())?.to_owned(),
                        level: level.parse().ok()?,
                        ritual,
                        source: Some(source).filter(|source| !source.is_empty())?.to_owned(),
                    })
                }),
        }
    }
}
