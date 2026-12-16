//! The page's copy of the state: the loaded fixture, the controls, the live canvas, what is shown
//! and what was drawn, and the typed reasons something could not be read.
//!
//! The host owns the controls, so the dev CLI and this page change the same thing; this is only
//! the page's copy of what the host last said, and it never decides wording, timing or geometry.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use wasm_bindgen::JsValue;

use super::page::Page;
use super::voice::Voice;
use crate::continuity::ReplyGate;
use crate::controls::{Controls, Transition};
use crate::dom::BrowserError;
use crate::draw_plan::Snapshot;
use crate::fixture::{ElementSource, ElementView, Fixture, FixtureError, FixtureTitle};
use crate::frame::FrameCanvas;
use crate::net::NetError;
use crate::page_log;
use crate::role::PageRole;
use crate::scene::SceneOverlay;
use crate::seat::play::SeatPlay;
use crate::seat::screen::HeroHeader;
use crate::timeline::ErrorSource;
#[cfg(feature = "studio")]
use crate::timeline::FixtureLoadCause;

pub const ROOT_ID: &str = "playground";
pub const THEME_ID: &str = "playground-theme";

/// Why the page cannot show what the host says: the host cannot be reached, or it answered with
/// something the page cannot read.
#[derive(Debug)]
pub enum PageError {
    Net(NetError),
    /// An answer that is not what the address promises.
    NotRead {
        address: &'static str,
        wanted: &'static str,
        cause: serde_json::Error,
    },
    /// The host refused a change the page sent; `message` is its sentence.
    #[cfg_attr(
        not(feature = "studio"),
        expect(dead_code, reason = "only the studio sends changes to the host")
    )]
    Rejected {
        address: &'static str,
        message: String,
    },
    /// The page could not be drawn or changed.
    Dom(BrowserError),
}

impl PageError {
    /// The error for an answer from `address` that does not read as `wanted`.
    pub fn not_read(
        address: &'static str,
        wanted: &'static str,
    ) -> impl FnOnce(serde_json::Error) -> Self {
        move |cause| Self::NotRead {
            address,
            wanted,
            cause,
        }
    }
}

impl fmt::Display for PageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(error) => write!(formatter, "{error}"),
            Self::NotRead {
                address,
                wanted,
                cause,
            } => write!(formatter, "{address} is not {wanted}: {cause}"),
            Self::Rejected { address, message } => {
                write!(formatter, "{address} refused the change: {message}")
            }
            Self::Dom(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for PageError {}

impl From<NetError> for PageError {
    fn from(error: NetError) -> Self {
        Self::Net(error)
    }
}

impl From<JsValue> for PageError {
    fn from(thrown: JsValue) -> Self {
        Self::Dom(BrowserError::from(thrown))
    }
}

/// Why a fixture could not be loaded.
#[derive(Debug, Clone, PartialEq)]
pub enum FixtureLoadError {
    Fetch(NetError),
    /// The file was read and is not a valid scenario.
    Invalid {
        name: String,
        error: FixtureError,
    },
}

impl fmt::Display for FixtureLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fetch(error) => write!(formatter, "{error}"),
            Self::Invalid { name, error } => write!(formatter, "{name}, {error}"),
        }
    }
}

impl std::error::Error for FixtureLoadError {}

impl FixtureLoadError {
    /// The closed cause the report carries.
    #[cfg(feature = "studio")]
    pub fn cause(&self) -> FixtureLoadCause {
        match self {
            Self::Fetch(_) => FixtureLoadCause::FetchFailed,
            Self::Invalid { .. } => FixtureLoadCause::Invalid,
        }
    }
}

#[derive(Default)]
pub struct App {
    /// The fixture files and the titles of the scenarios in them, for the scenario menu.
    pub fixtures: Vec<FixtureTitle>,
    /// The name of the fixture in `fixture`, so a change of choice is noticed.
    pub loaded_name: Option<String>,
    /// Set when the scene has just changed and the next draw should leave the old one with a
    /// transition.
    pub pending_transition: Option<Transition>,
    /// The loaded fixture, or why it could not be read.
    pub fixture: Option<Result<Fixture, FixtureLoadError>>,
    /// The loaded fixture with the scene's live changes drawn on it, made when either changes and
    /// shared with what was drawn, so a frame does not copy a fixture.
    pub shown: Option<Rc<Result<Fixture, String>>>,
    pub live: Option<FrameCanvas>,
    /// The run of the host `live` came from.
    pub live_boot: String,
    /// The count of the newest frame drawn, which the next frame request names.
    pub frame: Option<u64>,
    /// This page's name for itself in reports to the host.
    pub client_id: String,
    /// What the page is for, read from its address when it starts.
    pub role: PageRole,
    /// The text of the last report sent, so an unchanged report is not sent again.
    #[cfg(feature = "studio")]
    pub last_report: Option<String>,
    /// Whether the host has the `/dev/` routes the page may call (`path::CAPABILITIES`), once the
    /// host has said; asked again when the host restarts.
    pub dev_host: Option<bool>,
    /// Whether the listener the page came from serves the speech status and the personas, once the
    /// host has said (`HostCapabilities::dev_speech`).
    pub dev_speech: Option<bool>,
    /// The table's active room code (fetched from `/dev/players` on dev hosts for TV/Playground
    /// display when not already shown by a lobby screen).
    pub room_code: Option<String>,
    pub polls_since_report: u32,
    /// How many times in a row the host could not be reached, for the retry wait.
    pub failures: u32,
    pub asset_revision: String,
    pub controls: Controls,
    /// Live changes to the scene, drawn on top of the loaded fixture.
    pub scene: SceneOverlay,
    /// Decides which answers of the host are taken: it knows the run and the count of changes of
    /// the answer `controls` came from.
    pub gate: ReplyGate,
    /// Set while the server cannot be reached.
    pub connection_problem: Option<PageError>,
    /// True once TV frame polling has failed at least twice in a row; cleared on the next
    /// successful frame so a server disconnect is visually distinct from a slow Storyteller turn.
    pub tv_disconnected: bool,
    /// What the page is made from as drawn, to tell what a change touches.
    pub drawn: Option<Snapshot>,
    /// The pieces of the page, once it has been drawn.
    pub page: Option<Page>,
    /// The phone's composer: its box, the microphone and the question.
    pub voice: Voice,
    /// A real phone whose seat plays a character: the live story and asks, which take the place
    /// of the fixture's phone (`seat::play`).
    pub seat_play: Option<SeatPlay>,
    /// A seated phone's header: its player's own hero (`seat::screen::hero_header`), in place of
    /// the fixture's.
    pub seat_header: Option<HeroHeader>,
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(App::default());
}

pub fn with_app<R>(read: impl FnOnce(&App) -> R) -> R {
    APP.with(|app| read(&app.borrow()))
}

pub fn with_app_mut<R>(change: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|app| change(&mut app.borrow_mut()))
}

/// Like `with_app`, or `None` when the state is in use (a panic in the middle of a change leaves
/// it so), for the paths that must not panic again.
pub fn try_with_app<R>(read: impl FnOnce(&App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow().ok().map(|app| read(&app)))
}

/// Writes an error to the console and notes it for the report, with where it came from. Returns
/// whether it should be reported at once.
pub fn log_error(source: ErrorSource, message: &str) -> bool {
    web_sys::console::error_1(&JsValue::from_str(message));
    page_log::note_error(source, message)
}

/// Shows a problem in the notes until the next good answer.
pub fn set_problem(error: impl Into<PageError>) {
    let error = error.into();
    with_app_mut(|app| app.connection_problem = Some(error));
}

impl App {
    /// Makes `shown` from the loaded fixture and the scene's changes. Call it whenever either
    /// changes.
    pub fn reshow(&mut self) {
        self.shown = self.fixture.as_ref().map(|loaded| {
            Rc::new(match loaded {
                Ok(fixture) => {
                    let mut fixture = fixture.clone();
                    self.scene.apply_to(&mut fixture);
                    if let Some(play) = &self.seat_play {
                        fixture.phone = play.phone.clone();
                    }
                    Ok(fixture)
                }
                Err(problem) => Err(problem.to_string()),
            })
        });
    }

    /// What the page is made from now.
    pub fn snapshot(&self, audio_unlocked: bool) -> Snapshot {
        Snapshot {
            names: self.fixtures.clone(),
            controls: self.controls.clone(),
            loaded_name: self.loaded_name.clone(),
            shown: self.shown.clone(),
            connection_problem: self.connection_problem.as_ref().map(ToString::to_string),
            live_changes: !self.scene.is_empty(),
            audio_unlocked,
        }
    }

    /// The elements the shared screen draws now: the scenario's own, or the live canvas's. `None`
    /// when the scenario wants the live canvas and none has arrived.
    pub fn stage_elements(&self) -> Option<&[ElementView]> {
        stage_elements_of(self.shown.as_deref(), self.live.as_ref())
    }
}

/// The elements the shared screen of `shown` draws: the scenario's own, or the live canvas's.
pub fn stage_elements_of<'a>(
    shown: Option<&'a Result<Fixture, String>>,
    live: Option<&'a FrameCanvas>,
) -> Option<&'a [ElementView]> {
    match shown {
        Some(Ok(fixture)) => match &fixture.tv.elements {
            ElementSource::Inline(inline) => Some(inline),
            ElementSource::Live(_) => live.map(|live| live.elements.as_slice()),
        },
        _ => None,
    }
}
