//! The host's New adventure chooser (`planning/pre-combat-play.md`, 2026-12-06): what the table
//! plays, picked from the host's phone before the lobby opens.
//!
//! An adventure is free roam (the built-in market-road opening) or a story. A story is the
//! predefined sampler (`story_sampler` of the content manifest, installed as it is), one of two
//! rolled plots (a setting, a tone and a trouble drawn from the lists of `story_rolls`, then
//! plotted by the text model) or the host's own plot (their text, plotted the same way). The step
//! the host is on, the rolls and the sampler are kept here, behind one brief lock, and answered in
//! the seat's view (`SeatView::host_step`, `story_offers`, `story_state`). The story's state is the
//! narrative director's (`NarrativeDirector::status`); the lobby shows it (`dress`), and Start
//! waits for it (`require_opening_ready`).
//!
//! Every pick is a host action (`SeatAction::Host`), so another seat's is refused `not_host` before
//! it gets here. Lines: `SEAT adventure seat= kind=free_roam|sampler|rolled|custom` (a custom
//! plot's length as `chars=`, never its text), `SEAT adventure rerolled seat=`, `SEAT adventure
//! refused reason= seat=`, and `SEAT start refused reason=opening_not_ready|no_story seat=`.
//!
//! Start plays what was picked (`scenario::launch`, by `mode`): a story adventure plays the stored
//! story from the phones (`story_scenario`), so Start is refused while none stands
//! (`require_story`).

use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use df_playground::seat::wire::{HostChoice, HostStep, StoryDraft, StoryOffers, StoryState};

use super::lobby::LobbyLook;
use super::request::SeatError;
use crate::blocking::run_blocking;
use crate::io_cause::IoCause;
use crate::narrative::{NPC_ID_RULE, NarrativePlotStatus, StoryBrief};
use crate::state::AppState;

/// The lobby's title for a free-roam adventure.
const FREE_ROAM_TITLE: &str = "Free roam";
/// The lobby's title while a story is being written.
const WRITING_TITLE: &str = "Writing your adventure…";
/// The lobby's title when a story is chosen but none stands (it could not be written).
const CHOOSE_TITLE: &str = "Choose your story";
/// The title of a plot whose answer names none.
const FALLBACK_TITLE: &str = "A New Adventure";

/// What the table plays: free roam is the default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum AdventureMode {
    #[default]
    FreeRoam,
    Story,
    /// Continue a saved story adventure by its save id, with full state and history intact.
    Resume(String),
}

impl AdventureMode {
    /// The mode in a log line.
    pub(crate) fn key(&self) -> &'static str {
        match self {
            Self::FreeRoam => "free_roam",
            Self::Story => "story",
            Self::Resume(_) => "resume",
        }
    }
}

/// One rolled plot: a setting, a tone and a trouble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Roll {
    setting: String,
    tone: String,
    trouble: String,
}

impl Roll {
    /// The roll in one line, as the host's button and the lobby's subtitle say it.
    fn line(&self) -> String {
        format!("{} ({}; {})", self.trouble, self.setting, self.tone)
    }
}

/// The three closed lists the rolls are drawn from (`story_rolls` of the content manifest).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rolls {
    settings: Vec<String>,
    tones: Vec<String>,
    troubles: Vec<String>,
}

impl Rolls {
    /// The lists as the file has them, none empty.
    fn checked(self) -> Result<Self, SeatError> {
        let empty = [&self.settings, &self.tones, &self.troubles]
            .iter()
            .any(|list| list.is_empty());
        if empty {
            return Err(SeatError::Storage {
                cause: IoCause::InvalidData,
            });
        }
        Ok(self)
    }

    /// One roll: an entry of each list, by `pick` (the index of a count).
    fn draw(&self, pick: &mut impl FnMut(usize) -> usize) -> Roll {
        let mut one = |list: &[String]| list[pick(list.len()).min(list.len() - 1)].clone();
        Roll {
            setting: one(&self.settings),
            tone: one(&self.tones),
            trouble: one(&self.troubles),
        }
    }
}

/// The predefined story: its title and hook for the host's button, and the story as installed.
#[derive(Debug, Clone)]
struct Sampler {
    title: String,
    hook: String,
    story: Value,
}

/// The host's chooser state: what is picked, the step the host's phone is on, and what the Story
/// step offers.
#[derive(Debug, Default)]
pub(crate) struct Adventure {
    mode: AdventureMode,
    step: HostStep,
    lists: Option<Rolls>,
    sampler: Option<Sampler>,
    rolls: Vec<Roll>,
    /// The line the lobby's subtitle gives while the story is written: the roll or the host's text.
    writing: String,
    /// The saved adventure staged for resume, for dressing the lobby title and subtitle.
    resuming: Option<df_playground::seat::wire::SavedAdventureSummary>,
}

// TODO(DEV-12): tests owed: a rolled or custom plot that the text model answers (the Ready path:
// the lobby's title and hook, then Start narrating the hook), a pick while a plot runs from the
// failed screen, and the phone's host screens in a browser.

/// What a pick is.
enum Pick {
    FreeRoam,
    Sampler,
    Rolled(usize),
    Custom(String),
}

impl Pick {
    fn key(&self) -> &'static str {
        match self {
            Self::FreeRoam => "free_roam",
            Self::Sampler => "sampler",
            Self::Rolled(_) => "rolled",
            Self::Custom(_) => "custom",
        }
    }
}

/// Whether the adventure picked is a story (fresh or resumed).
pub(crate) fn is_story(state: &AppState) -> bool {
    matches!(
        state.seats().adventure().mode,
        AdventureMode::Story | AdventureMode::Resume(_)
    )
}

/// Whether the adventure picked is resuming a saved story.
pub(crate) fn is_resume(state: &AppState) -> bool {
    matches!(state.seats().adventure().mode, AdventureMode::Resume(_))
}

/// The adventure picked.
pub(crate) fn mode(state: &AppState) -> AdventureMode {
    state.seats().adventure().mode.clone()
}

/// Whether what was picked can be started: free roam, a resumed save, or a story that was written.
pub(crate) fn story_stands(state: &AppState) -> bool {
    match state.seats().adventure().mode {
        AdventureMode::FreeRoam | AdventureMode::Resume(_) => true,
        AdventureMode::Story => matches!(
            state.narrative().status(),
            NarrativePlotStatus::Ready { .. }
        ),
    }
}

/// Start of a story adventure needs its story: refused `not_ready` when none was written (the
/// plot failed, or none was picked) or the stored one cannot be read or has no place. It never
/// starts free roam instead. One `SEAT start refused reason=no_story seat=` line.
pub(crate) async fn require_story(state: &AppState, seat: u64) -> Result<(), SeatError> {
    match mode(state) {
        AdventureMode::FreeRoam => return Ok(()),
        AdventureMode::Resume(save_id) => {
            let dir = super::saves::saves_directory(state);
            let exists = run_blocking(
                move || Ok::<_, ()>(super::saves::read_save(&dir, &save_id).is_ok()),
                (),
            )
            .await
            .unwrap_or(false);
            if exists {
                return Ok(());
            }
            state.record_line(format!(
                "SEAT start refused reason={} seat={seat}",
                super::story_scenario::NO_STORY
            ));
            return Err(not_ready());
        }
        AdventureMode::Story => {}
    }
    let path = crate::persona::story::story_path(state);
    let playable = story_stands(state)
        && run_blocking(
            move || {
                crate::persona::story::read_story(&path)
                    .map(|story| !story.scenes.is_empty())
                    .map_err(|_| ())
            },
            (),
        )
        .await
        .unwrap_or(false);
    if playable {
        return Ok(());
    }
    state.record_line(format!(
        "SEAT start refused reason={} seat={seat}",
        super::story_scenario::NO_STORY
    ));
    Err(not_ready())
}

/// Whether a story is being written now.
pub(crate) fn plotting(state: &AppState) -> bool {
    matches!(state.narrative().status(), NarrativePlotStatus::Plotting)
}

/// Start waits for the story: refused `opening_not_ready` while it is written. One `SEAT start
/// refused reason=opening_not_ready seat=` line.
pub(crate) fn require_opening_ready(state: &AppState, seat: u64) -> Result<(), SeatError> {
    if plotting(state) {
        state.record_line(format!(
            "SEAT start refused reason=opening_not_ready seat={seat}"
        ));
        return Err(SeatError::OpeningNotReady);
    }
    Ok(())
}

/// Whether the host is currently reviewing a generated custom story before accepting it.
pub(crate) fn reviewing(state: &AppState) -> bool {
    state.seats().adventure().step == HostStep::Review
}

/// The host's chooser as the seat's view carries it: the step, the Story step's offers (also after
/// a story could not be written, for the host to pick again), how the story stands, and the
/// generated draft while the host reviews it before accepting. Only the host has them.
pub(crate) fn view_of(
    state: &AppState,
    is_host: bool,
) -> (
    HostStep,
    Option<Box<StoryOffers>>,
    StoryState,
    Option<Box<StoryDraft>>,
) {
    if !is_host {
        return (HostStep::Menu, None, StoryState::Idle, None);
    }
    let adventure = state.seats().adventure();
    let story_state = if adventure.mode == AdventureMode::Story {
        match state.narrative().status() {
            NarrativePlotStatus::Idle => StoryState::Idle,
            NarrativePlotStatus::Plotting => StoryState::Plotting,
            NarrativePlotStatus::Ready { .. } => StoryState::Ready,
            NarrativePlotStatus::Failed { .. } => StoryState::Failed,
        }
    } else {
        StoryState::Idle
    };
    let offered = adventure.step == HostStep::Story
        || (adventure.step == HostStep::Menu && story_state == StoryState::Failed);
    let offers = adventure
        .sampler
        .as_ref()
        .filter(|_| offered)
        .map(|sampler| {
            Box::new(StoryOffers {
                sampler_title: sampler.title.clone(),
                sampler_hook: sampler.hook.clone(),
                rolls: adventure.rolls.iter().map(Roll::line).collect(),
            })
        });
    let draft = if adventure.step == HostStep::Review {
        let prompt = adventure.writing.clone();
        match state.narrative().draft() {
            Some(mut draft) => {
                if !prompt.is_empty() {
                    draft.prompt = prompt;
                }
                Some(Box::new(draft))
            }
            None => Some(Box::new(StoryDraft {
                prompt,
                title: String::new(),
                hook: String::new(),
                scenes: Vec::new(),
                plot_points: Vec::new(),
                cast: Vec::new(),
            })),
        }
    } else {
        None
    };
    (adventure.step, offers, story_state, draft)
}

/// The lobby's title and subtitle for the adventure picked, from the story's state.
pub(crate) fn dress(state: &AppState, look: &mut LobbyLook) {
    let writing = {
        let adventure = state.seats().adventure();
        match &adventure.mode {
            AdventureMode::FreeRoam => {
                look.title = Some(FREE_ROAM_TITLE.to_owned());
                look.subtitle = None;
                return;
            }
            AdventureMode::Resume(_) => {
                if let Some(summary) = &adventure.resuming {
                    look.title = Some(format!("Continue: {}", summary.title));
                    let clue_word = if summary.clues_found == 1 {
                        "clue"
                    } else {
                        "clues"
                    };
                    look.subtitle = Some(format!(
                        "Scene {} of {} · {} {clue_word}",
                        summary.scene_index, summary.scene_count, summary.clues_found
                    ));
                } else {
                    look.title = Some("Continue adventure".to_owned());
                    look.subtitle = None;
                }
                return;
            }
            AdventureMode::Story => adventure.writing.clone(),
        }
    };
    let (title, subtitle) = match state.narrative().status() {
        NarrativePlotStatus::Plotting => (WRITING_TITLE.to_owned(), Some(writing)),
        NarrativePlotStatus::Ready { title, hook, .. } => (title, Some(hook)),
        NarrativePlotStatus::Idle | NarrativePlotStatus::Failed { .. } => {
            (CHOOSE_TITLE.to_owned(), None)
        }
    };
    look.title = Some(title);
    look.subtitle = subtitle.filter(|line| !line.trim().is_empty());
}

/// The host pressed New adventure: where a story is compiled in, the host's phone shows Free roam
/// or Story; where it is not, the adventure is free roam at once.
pub(crate) async fn new_adventure(
    state: &Arc<AppState>,
    seat: u64,
    on_home: bool,
) -> Result<(), SeatError> {
    if cfg!(feature = "dev-surfaces") {
        state.seats().adventure().step = HostStep::Kind;
        return Ok(());
    }
    pick(state, seat, Pick::FreeRoam, on_home).await
}

/// The host pressed Continue: opens the saved-adventures chooser when at least one save exists,
/// else refuses `nothing_to_continue`.
pub(crate) async fn open_continue(state: &Arc<AppState>) -> Result<(), SeatError> {
    let dir = super::saves::saves_directory(state);
    let saves = run_blocking(move || Ok::<_, ()>(super::saves::list_summaries(&dir)), ())
        .await
        .unwrap_or_default();
    if saves.is_empty() {
        return Err(SeatError::NothingToContinue);
    }
    state.seats().adventure().step = HostStep::Continue;
    Ok(())
}

/// The host picked a saved adventure to resume: stages `AdventureMode::Resume(id)` and opens the
/// lobby showing the saved progress.
pub(crate) async fn choose_resume(
    state: &Arc<AppState>,
    seat: u64,
    save_id: Option<String>,
    on_home: bool,
) -> Result<(), SeatError> {
    let id = save_id.unwrap_or_default().trim().to_owned();
    if id.is_empty() {
        return Err(SeatError::NothingToContinue);
    }
    let dir = super::saves::saves_directory(state);
    let lookup = id.clone();
    let save = run_blocking(
        move || super::saves::read_save(&dir, &lookup),
        SeatError::Storage {
            cause: IoCause::Other,
        },
    )
    .await?;
    let summary = save.summary();
    {
        let mut adventure = state.seats().adventure();
        adventure.mode = AdventureMode::Resume(id.clone());
        adventure.step = HostStep::Menu;
        adventure.resuming = Some(summary);
    }
    state.record_line(format!("SEAT adventure seat={seat} kind=resume save={id}"));
    if on_home {
        super::room::open_lobby(state).await;
    } else {
        let _ = super::lobby::show(state).await;
    }
    Ok(())
}

/// The host deleted a saved adventure from the Continue chooser.
pub(crate) async fn delete_saved(
    state: &Arc<AppState>,
    seat: u64,
    save_id: Option<String>,
) -> Result<(), SeatError> {
    let id = save_id.unwrap_or_default().trim().to_owned();
    if id.is_empty() {
        return Err(SeatError::NothingToContinue);
    }
    let dir = super::saves::saves_directory(state);
    let target = id.clone();
    let removed = run_blocking(
        move || super::saves::delete_save(&dir, &target),
        SeatError::Storage {
            cause: IoCause::Other,
        },
    )
    .await?;
    if !removed {
        return Err(SeatError::NothingToContinue);
    }
    state.record_line(format!("SEAT adventure_deleted seat={seat} id={id}"));
    let remaining_dir = super::saves::saves_directory(state);
    let remaining = run_blocking(
        move || Ok::<_, ()>(super::saves::list_summaries(&remaining_dir)),
        (),
    )
    .await
    .unwrap_or_default();
    let mut adventure = state.seats().adventure();
    if matches!(&adventure.mode, AdventureMode::Resume(staged) if staged == &id) {
        adventure.mode = AdventureMode::FreeRoam;
        adventure.resuming = None;
    }
    if remaining.is_empty() && adventure.step == HostStep::Continue {
        adventure.step = HostStep::Menu;
    }
    Ok(())
}

/// One choice of the New adventure steps: Free roam, Story, the sampler, a roll, Create, Reroll or
/// Back. `text` is the host's own plot, for Create; `on_home` whether the TV is on the home screen
/// (a pick opens the lobby then).
pub(crate) async fn choose(
    state: &Arc<AppState>,
    seat: u64,
    choice: HostChoice,
    text: Option<String>,
    on_home: bool,
) -> Result<(), SeatError> {
    match choice {
        HostChoice::FreeRoam => pick(state, seat, Pick::FreeRoam, on_home).await,
        HostChoice::Story => open_story_step(state).await,
        HostChoice::Sampler => pick(state, seat, Pick::Sampler, on_home).await,
        HostChoice::RollA => pick(state, seat, Pick::Rolled(0), on_home).await,
        HostChoice::RollB => pick(state, seat, Pick::Rolled(1), on_home).await,
        HostChoice::Custom => {
            let text = text.unwrap_or_default();
            if text.trim().is_empty() {
                return Err(SeatError::EmptyLine);
            }
            pick(state, seat, Pick::Custom(text.trim().to_owned()), on_home).await
        }
        HostChoice::AcceptStory => accept_story(state, seat, on_home).await,
        HostChoice::RewriteStory => rewrite_story(state, seat).await,
        HostChoice::Reroll => {
            reroll(state).await?;
            state.record_line(format!("SEAT adventure rerolled seat={seat}"));
            Ok(())
        }
        HostChoice::Back => back(state).await,
        HostChoice::Continue
        | HostChoice::NewAdventure
        | HostChoice::JoinSession
        | HostChoice::Characters
        | HostChoice::Settings
        | HostChoice::Home
        | HostChoice::PauseSave
        | HostChoice::ResumeSave
        | HostChoice::DeleteSave => Ok(()),
    }
}

/// Back: from the Story step to Free roam or Story, from that or Continue to the host menu; on
/// the lobby after a story could not be written, to free roam.
async fn back(state: &Arc<AppState>) -> Result<(), SeatError> {
    let failed = {
        let mut adventure = state.seats().adventure();
        match adventure.step {
            HostStep::Review => {
                adventure.step = HostStep::Story;
                return Ok(());
            }
            HostStep::Story => {
                adventure.step = HostStep::Kind;
                return Ok(());
            }
            HostStep::Kind | HostStep::Continue => {
                adventure.step = HostStep::Menu;
                return Ok(());
            }
            HostStep::Menu => {
                adventure.mode = AdventureMode::FreeRoam;
                adventure.resuming = None;
                true
            }
        }
    };
    if failed && !plotting(state) {
        state.narrative().set_status(NarrativePlotStatus::Idle);
        let _ = super::lobby::show(state).await;
    }
    Ok(())
}

/// The Story step opens: the sampler and the lists are read once, and two rolls drawn.
async fn open_story_step(state: &Arc<AppState>) -> Result<(), SeatError> {
    load_offers(state).await?;
    {
        let mut adventure = state.seats().adventure();
        adventure.step = HostStep::Story;
        if adventure.rolls.is_empty() {
            draw_rolls(&mut adventure);
        }
    }
    Ok(())
}

/// Two new rolls.
async fn reroll(state: &Arc<AppState>) -> Result<(), SeatError> {
    load_offers(state).await?;
    draw_rolls(&mut state.seats().adventure());
    Ok(())
}

/// Replaces the rolls with two drawn from the lists.
fn draw_rolls(adventure: &mut Adventure) {
    let Some(lists) = adventure.lists.clone() else {
        return;
    };
    let mut pick = crate::creation::picker();
    adventure.rolls = (0..2).map(|_| lists.draw(&mut pick)).collect();
}

/// Reads the sampler story and the roll lists the content manifest names, once.
async fn load_offers(state: &Arc<AppState>) -> Result<(), SeatError> {
    let loaded = {
        let adventure = state.seats().adventure();
        adventure.lists.is_some() && adventure.sampler.is_some()
    };
    if loaded {
        return Ok(());
    }
    let files = state.playground().files().clone();
    let (sampler, lists) = run_blocking(
        move || {
            let missing = || std::io::ErrorKind::NotFound;
            let sampler_path = files.story_sampler()?.ok_or_else(missing)?;
            let lists_path = files.story_rolls()?.ok_or_else(missing)?;
            Ok((read_sampler(sampler_path)?, read_lists(lists_path)?))
        },
        std::io::ErrorKind::Other,
    )
    .await
    .map_err(|kind| SeatError::Storage {
        cause: IoCause::from_kind(kind),
    })?;
    let lists = lists.checked()?;
    let mut adventure = state.seats().adventure();
    adventure.sampler = Some(sampler);
    adventure.lists = Some(lists);
    Ok(())
}

fn read_sampler(path: PathBuf) -> Result<Sampler, std::io::ErrorKind> {
    let text = std::fs::read_to_string(path).map_err(|error| error.kind())?;
    let story: Value = serde_json::from_str(&text).map_err(|_| std::io::ErrorKind::InvalidData)?;
    let field = |name: &str| {
        story
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(std::io::ErrorKind::InvalidData)
    };
    Ok(Sampler {
        title: field("title")?,
        hook: field("hook")?,
        story,
    })
}

fn read_lists(path: PathBuf) -> Result<Rolls, std::io::ErrorKind> {
    let text = std::fs::read_to_string(path).map_err(|error| error.kind())?;
    serde_json::from_str(&text).map_err(|_| std::io::ErrorKind::InvalidData)
}

/// A pick: it is refused while a story is being written; the story it names is kept or its plot
/// started; the lobby opens (when the TV is on the home screen) or is put up again; the host's
/// phone goes to the lobby's own screen. One `SEAT adventure seat= kind=` line.
async fn pick(
    state: &Arc<AppState>,
    seat: u64,
    pick: Pick,
    on_home: bool,
) -> Result<(), SeatError> {
    let refuse = |error: SeatError| {
        state.record_line(format!(
            "SEAT adventure refused reason={} seat={seat}",
            error.key()
        ));
        error
    };
    if plotting(state) {
        return Err(refuse(SeatError::OpeningNotReady));
    }
    let kind = pick.key();
    let mut chars = None;
    match pick {
        Pick::FreeRoam => {
            state.narrative().set_status(NarrativePlotStatus::Idle);
            let mut adventure = state.seats().adventure();
            adventure.mode = AdventureMode::FreeRoam;
            adventure.writing.clear();
        }
        Pick::Sampler => {
            load_offers(state).await.map_err(refuse)?;
            let story = state
                .seats()
                .adventure()
                .sampler
                .as_ref()
                .map(|sampler| sampler.story.clone());
            let (Some(story), Some(text)) = (story, state.text()) else {
                return Err(refuse(not_ready()));
            };
            match crate::persona::story::install_story(Arc::clone(state), text, story).await {
                Ok(installed) => {
                    state.narrative().set_status(NarrativePlotStatus::Ready {
                        title: installed.title.clone(),
                        hook: installed.hook.clone(),
                        scenes: installed.scenes.len(),
                        characters: installed.characters.len(),
                    });
                    let mut adventure = state.seats().adventure();
                    adventure.mode = AdventureMode::Story;
                    adventure.writing.clear();
                }
                Err(reason) => {
                    state.record_line(format!("NARRATIVE install_failed reason={reason}"));
                    return Err(refuse(not_ready()));
                }
            }
        }
        Pick::Rolled(index) => {
            let roll = state.seats().adventure().rolls.get(index).cloned();
            let Some(roll) = roll else {
                return Err(refuse(not_ready()));
            };
            let direction = NPC_ID_RULE.to_owned();
            plot(state, &roll.setting, &roll.tone, &roll.trouble, &direction);
            let mut adventure = state.seats().adventure();
            adventure.mode = AdventureMode::Story;
            adventure.writing = roll.line();
        }
        Pick::Custom(text) => {
            chars = Some(text.chars().count());
            let direction = format!("{text} {NPC_ID_RULE}");
            let storyteller = "Left to the storyteller";
            plot(state, storyteller, storyteller, &text, &direction);
            let mut adventure = state.seats().adventure();
            adventure.mode = AdventureMode::Story;
            adventure.writing = text;
            adventure.step = HostStep::Review;
            drop(adventure);
            state.record_line(format!(
                "SEAT adventure seat={seat} kind={kind} chars={} review=true",
                chars.unwrap_or(0)
            ));
            return Ok(());
        }
    }
    state.seats().adventure().step = HostStep::Menu;
    if on_home {
        super::room::open_lobby(state).await;
    } else {
        let _ = super::lobby::show(state).await;
    }
    match chars {
        Some(chars) => {
            state.record_line(format!(
                "SEAT adventure seat={seat} kind={kind} chars={chars}"
            ));
        }
        None => state.record_line(format!("SEAT adventure seat={seat} kind={kind}")),
    }
    Ok(())
}

/// Accepts the generated custom story on the Review screen and opens the lobby so players can
/// ready up and start.
async fn accept_story(state: &Arc<AppState>, seat: u64, on_home: bool) -> Result<(), SeatError> {
    if plotting(state) {
        return Err(SeatError::OpeningNotReady);
    }
    if !story_stands(state) {
        return Err(not_ready());
    }
    state.seats().adventure().step = HostStep::Menu;
    if on_home {
        super::room::open_lobby(state).await;
    } else {
        let _ = super::lobby::show(state).await;
    }
    state.record_line(format!("SEAT adventure_accepted seat={seat}"));
    Ok(())
}

/// Regenerates the custom story from the host's saved plot points while staying on the Review
/// screen.
async fn rewrite_story(state: &Arc<AppState>, seat: u64) -> Result<(), SeatError> {
    if plotting(state) {
        return Err(SeatError::OpeningNotReady);
    }
    let text = state.seats().adventure().writing.clone();
    if text.trim().is_empty() {
        return Err(SeatError::EmptyLine);
    }
    let direction = format!("{text} {NPC_ID_RULE}");
    let storyteller = "Left to the storyteller";
    plot(state, storyteller, storyteller, &text, &direction);
    {
        let mut adventure = state.seats().adventure();
        adventure.mode = AdventureMode::Story;
        adventure.step = HostStep::Review;
    }
    state.record_line(format!(
        "SEAT adventure_rewritten seat={seat} chars={}",
        text.chars().count()
    ));
    Ok(())
}

/// A story the table cannot get now: its content or its text model is not there.
fn not_ready() -> SeatError {
    SeatError::NotReady {
        action: "story".to_owned(),
    }
}

/// Starts the plot of a rolled or custom story: the premise from the three lines and the direction.
fn plot(state: &Arc<AppState>, setting: &str, tone: &str, trouble: &str, direction: &str) {
    let premise = state.narrative().build_premise(StoryBrief {
        setting,
        tone,
        story_focus: trouble,
        narration_style: "Cinematic",
        narrative_freedom: 80,
        exploration_depth: 75,
        story_direction: direction,
    });
    state
        .narrative()
        .plot_in_background(state, premise, FALLBACK_TITLE.to_owned());
}
