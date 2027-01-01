//! The phone's identity and seat machine (`planning/phone-and-creation.md`, "State machines",
//! phone machine 2): `room` > `who_are_you` > `guest` | `friend` > `awaiting_approval` |
//! `signing_in` > `choose_hero` > `seated`, ended by `refused`, `room_ended` or `room_not_open`.
//!
//! It owns presentation only. Every move that matters follows a host answer (`wire`): the host
//! decides the seat and the kind from the phone's key, the approval or the sign-in, and the phone
//! never picks either. A player's own taps only move between the screens of one step (Guest,
//! Friend, Sign in, Back, which hero). An event a state does not take is ignored and reported
//! `false`, never a panic. It is plain data; the page draws it (`view::seat`) and asks the host
//! what `poll` names.

pub mod play;
#[cfg(debug_assertions)]
pub mod samples;
pub mod screen;
pub mod wire;

use self::wire::{
    FriendCard, HelloReply, HeroCard, JoinStatus, RoomReply, RoomState, SeatAction, SeatCard,
    SeatErrorKind, SeatIntentReply, SeatView,
};

/// The phone could not keep a spending action's id where a reload finds it, so it was not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotKept;

/// The seat actions sent whose fate is not known yet: on their way, or sent again until the host
/// answers (a phone whose link is down keeps them). The same action tapped again goes with the
/// `said` id it already has, so the host does it once (its answer to a repeat is the first one's).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unsettled {
    actions: Vec<SeatAction>,
}

impl Unsettled {
    /// The action to send for `action`: an equal one still unsettled keeps its `said` id; a new
    /// one takes `fresh`. It stays unsettled until `settle`.
    pub fn take_up(&mut self, action: &SeatAction, fresh: u64) -> SeatAction {
        let blank = action.with_said(0);
        if let Some(waiting) = self
            .actions
            .iter()
            .find(|waiting| waiting.with_said(0) == blank)
        {
            return waiting.clone();
        }
        let sent = action.with_said(fresh);
        self.actions.push(sent.clone());
        sent
    }

    /// [`Unsettled::take_up`] for an action that spends something: it is sent only when `keep`
    /// (which writes the unsettled actions, as JSON, where a reload finds them) says they are kept.
    /// When they cannot be, nothing is sent and nothing is left waiting, so a purchase never goes
    /// out with no record of it that survives a lost answer.
    pub fn take_up_kept(
        &mut self,
        action: &SeatAction,
        fresh: u64,
        keep: impl FnOnce(&str) -> bool,
    ) -> Result<SeatAction, NotKept> {
        if !action.spends() {
            return Ok(self.take_up(action, fresh));
        }
        let before = self.clone();
        let sent = self.take_up(action, fresh);
        if keep(&self.to_json()) {
            Ok(sent)
        } else {
            *self = before;
            Err(NotKept)
        }
    }

    /// The unsettled actions as the phone keeps them in its session storage, so a reload sends the
    /// same `said` again and the host answers from its receipt instead of doing the action twice.
    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.actions).unwrap_or_else(|_| "[]".to_owned())
    }

    /// The unsettled actions kept by [`Unsettled::to_json`]; what cannot be read is none (the
    /// next tap then sends a new action).
    pub fn from_json(text: &str) -> Self {
        Self {
            actions: serde_json::from_str(text).unwrap_or_default(),
        }
    }

    /// The host answered the action with the id `said` (done or refused): it is settled.
    pub fn settle(&mut self, said: u64) {
        self.actions.retain(|waiting| waiting.said() != said);
    }
}

/// Why a phone cannot take a seat now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusedReason {
    /// The host said no to the friend's request.
    ByHost,
    TableFull,
    GameStarted,
}

/// Which sub-panel is currently open inside the `Your hero` picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeroPickerPanel {
    /// Browsing saved heroes.
    #[default]
    Browse,
    /// Managing one saved hero by id (rename, export, link account, delete).
    Manage(u64),
    /// Importing a hero from a `DFHERO1:...` passport code.
    Import,
}

/// Where the phone stands on its way to a seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeatState {
    /// Loading the room and asking who this phone is.
    Room,
    /// "Who are you?": Continue as (when the key holds a seat), Guest, Friend, Sign in.
    WhoAreYou,
    /// A guest types their name.
    Guest,
    /// A friend picks their profile.
    Friend,
    /// Signing in; the dev host answers that it comes later (`answer`).
    SigningIn {
        answer: Option<String>,
    },
    /// The host has not answered the friend's request numbered `request` yet.
    AwaitingApproval {
        request: u64,
    },
    /// Seated; the player picks a hero or makes a new one (`heroes` is `None` until loaded).
    ChooseHero {
        seat: SeatCard,
        heroes: Option<Vec<HeroCard>>,
    },
    /// "Make a new hero": creation comes next (P2, P3).
    Creation {
        seat: SeatCard,
    },
    /// At the table, in the lobby; `view` is the seat's latest view.
    Seated {
        seat: SeatCard,
        view: Option<Box<SeatView>>,
    },
    Refused(RefusedReason),
    /// The table ended while the phone was at it (the host answered `TableClosed`).
    RoomEnded,
    /// The table has not been opened: the room's answer is `closed` before any game ran.
    RoomNotOpen,
}

impl SeatState {
    /// The state's name, as the plan and the page's log say it.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Room => "room",
            Self::WhoAreYou => "who_are_you",
            Self::Guest => "guest",
            Self::Friend => "friend",
            Self::SigningIn { .. } => "signing_in",
            Self::AwaitingApproval { .. } => "awaiting_approval",
            Self::ChooseHero { .. } => "choose_hero",
            Self::Creation { .. } => "creation",
            Self::Seated { .. } => "seated",
            Self::Refused(_) => "refused",
            Self::RoomEnded => "room_ended",
            Self::RoomNotOpen => "room_not_open",
        }
    }
}

/// What happened: a host answer, or one of the player's taps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeatEvent {
    RoomLoaded(RoomReply),
    HelloAnswered(HelloReply),
    ChoseGuest,
    ChoseFriend,
    ChoseSignIn,
    Back,
    /// The host's answer to a join or to a status poll.
    JoinAnswered(JoinStatus),
    /// The host refused a join, a hello or a seat call: the kind it words, and its sentence.
    Refused {
        kind: Option<SeatErrorKind>,
        message: String,
    },
    HeroesLoaded(Vec<HeroCard>),
    /// The host recorded the hero the player chose for their seat.
    HeroChosen(SeatCard),
    /// Return from the seated lobby to the hero picker without leaving the table.
    SwitchHero,
    MakeHero,
    ViewLoaded(Box<SeatView>),
    IntentAnswered(SeatIntentReply),
    /// The host's Settings choice was taken: its settings show on the host menu, or hide again.
    ShowSettings(bool),
    /// Open the management panel for one saved hero inside `ChooseHero`.
    OpenHeroManage(u64),
    /// Open the hero passport import panel inside `ChooseHero`.
    OpenHeroImport,
    /// Return from the hero management or import panel to browsing saved heroes.
    CloseHeroPanel,
    /// Open the public hero profile inspector for a seated party hero while waiting in the lobby.
    InspectHero(u64),
    /// Close the lobby hero profile inspector and return to the waiting table view.
    CloseHeroInspect,
    /// Open a confirmation sheet in the seated lobby before leaving or authorizing session compute.
    AskConfirm(crate::phone_kit::nav::MoreConfirm),
    /// Dismiss any open lobby confirmation sheet without acting.
    CancelConfirm,
}

/// What the page asks the host for in the current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatPoll {
    /// The room, then hello.
    Room,
    JoinStatus,
    Heroes,
    SeatView,
}

/// The machine: its state and what the host has said so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatMachine {
    state: SeatState,
    room: Option<RoomReply>,
    /// The seat the key holds, offered as "Continue as <name>".
    returning: Option<SeatCard>,
    friends: Vec<FriendCard>,
    /// The host's sentence for the last refusal of the screen shown (a name it refused, say).
    problem: Option<String>,
    /// The seat's view while the seat is at the table but has no hero to play yet (choosing one):
    /// the host's menu is drawn from it.
    table: Option<Box<SeatView>>,
    /// Whether the host menu shows the host's settings.
    settings: bool,
    /// Whether this phone holds the host seat, remembered across live play when `table` clears.
    is_host: bool,
    /// Player intentionally navigated back to the hero picker while keeping their seat, so lobby
    /// polls carrying the previous hero do not bounce them out of `ChooseHero`.
    switching_hero: bool,
    /// Active sub-panel inside `ChooseHero` (browse list, single-hero manage, or passport import).
    hero_panel: HeroPickerPanel,
    /// Hero id currently open in the lobby waiting screen's public profile inspector.
    inspecting_hero: Option<u64>,
    /// High-stakes lobby action awaiting explicit confirmation (Leave or Compute Auth).
    confirm: Option<crate::phone_kit::nav::MoreConfirm>,
}

impl Default for SeatMachine {
    /// A phone that has just loaded: in the room.
    fn default() -> Self {
        Self {
            state: SeatState::Room,
            room: None,
            returning: None,
            friends: Vec::new(),
            problem: None,
            table: None,
            settings: false,
            is_host: false,
            switching_hero: false,
            hero_panel: HeroPickerPanel::Browse,
            inspecting_hero: None,
            confirm: None,
        }
    }
}

impl SeatMachine {
    pub fn state(&self) -> &SeatState {
        &self.state
    }

    pub fn room(&self) -> Option<&RoomReply> {
        self.room.as_ref()
    }

    pub fn returning(&self) -> Option<&SeatCard> {
        self.returning.as_ref()
    }

    pub fn friends(&self) -> &[FriendCard] {
        &self.friends
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// The seat's view while it chooses a hero (`SeatPoll::SeatView`).
    pub fn table(&self) -> Option<&SeatView> {
        self.table.as_deref()
    }

    /// The latest seat view, whether choosing a hero or already seated.
    pub fn view(&self) -> Option<&SeatView> {
        match &self.state {
            SeatState::Seated {
                view: Some(view), ..
            } => Some(view),
            _ => self.table.as_deref(),
        }
    }

    /// Whether this phone holds the host seat.
    pub fn is_host(&self) -> bool {
        self.is_host
    }

    /// Whether the host menu shows the host's settings.
    pub fn settings(&self) -> bool {
        self.settings
    }

    /// Pending high-stakes confirmation sheet open in the lobby, if any.
    pub fn confirm(&self) -> Option<crate::phone_kit::nav::MoreConfirm> {
        self.confirm
    }

    /// The active sub-panel inside the `Your hero` picker.
    pub fn hero_panel(&self) -> HeroPickerPanel {
        self.hero_panel
    }

    /// The hero id currently open in the lobby waiting screen's profile inspector, if any.
    pub fn inspecting_hero(&self) -> Option<u64> {
        self.inspecting_hero
    }

    /// Whether the active lobby screen is a host chooser sub-step (New Adventure / Story /
    /// Review / Continue) whose Back action sends `HostChoice::Back` to the host.
    pub fn back_uses_host_choice(&self) -> bool {
        if self.inspecting_hero.is_some() {
            return false;
        }
        matches!(
            self.state,
            SeatState::ChooseHero { .. } | SeatState::Seated { .. }
        ) && self.view().is_some_and(|view| {
            view.is_host
                && view.stage != wire::TableStage::Playing
                && view.story.is_none()
                && view.host_step != wire::HostStep::Menu
        })
    }

    /// Whether the current lobby/setup state is a sub-view with an in-app Back target.
    pub fn can_go_back(&self) -> bool {
        if self.back_uses_host_choice() {
            return true;
        }
        match &self.state {
            SeatState::Guest
            | SeatState::Friend
            | SeatState::SigningIn { .. }
            | SeatState::Creation { .. } => true,
            SeatState::ChooseHero { seat, .. } => {
                self.hero_panel != HeroPickerPanel::Browse
                    || (seat.hero.is_some() && (seat.hero_locked || seat.plays.is_some()))
            }
            SeatState::Seated {
                view: Some(view), ..
            } => {
                view.stage != wire::TableStage::Playing
                    && view.story.is_none()
                    && self.inspecting_hero.is_some()
            }
            _ => false,
        }
    }

    /// What the page asks the host for now, if anything.
    pub fn poll(&self) -> Option<SeatPoll> {
        match self.state() {
            SeatState::Room => Some(SeatPoll::Room),
            SeatState::AwaitingApproval { .. } => Some(SeatPoll::JoinStatus),
            SeatState::ChooseHero { heroes: None, .. } => Some(SeatPoll::Heroes),
            SeatState::ChooseHero { .. } => Some(SeatPoll::SeatView),
            SeatState::Seated { .. } => Some(SeatPoll::SeatView),
            _ => None,
        }
    }

    fn go(&mut self, state: SeatState) -> bool {
        self.problem = None;
        self.table = None;
        if !matches!(state, SeatState::ChooseHero { .. }) {
            self.hero_panel = HeroPickerPanel::Browse;
        }
        if !matches!(state, SeatState::Seated { .. }) {
            self.inspecting_hero = None;
        }
        self.state = state;
        true
    }

    /// Applies `event`; `false` when the current state does not take it or nothing changed.
    pub fn apply(&mut self, event: SeatEvent) -> bool {
        let state = std::mem::replace(&mut self.state, SeatState::Room);
        match (state, event) {
            (SeatState::Room, SeatEvent::RoomLoaded(room)) => {
                let closed = room.state == RoomState::Closed;
                self.room = Some(room);
                if closed {
                    return self.go(SeatState::RoomNotOpen);
                }
                true
            }
            (state, SeatEvent::RoomLoaded(room)) => {
                self.state = state;
                self.room = Some(room);
                true
            }
            (SeatState::Room, SeatEvent::HelloAnswered(hello)) => self.hello(hello),
            (SeatState::WhoAreYou, SeatEvent::ChoseGuest) => self.go(SeatState::Guest),
            (SeatState::WhoAreYou, SeatEvent::ChoseFriend) => self.go(SeatState::Friend),
            (SeatState::WhoAreYou, SeatEvent::ChoseSignIn) => {
                self.go(SeatState::SigningIn { answer: None })
            }
            (
                SeatState::Guest | SeatState::Friend | SeatState::SigningIn { .. },
                SeatEvent::Back,
            ) => self.go(SeatState::WhoAreYou),
            (SeatState::Creation { seat }, SeatEvent::Back) => {
                self.switching_hero = true;
                self.go(SeatState::ChooseHero { seat, heroes: None })
            }
            (state @ SeatState::ChooseHero { .. }, SeatEvent::Back)
                if self.hero_panel != HeroPickerPanel::Browse =>
            {
                self.state = state;
                self.problem = None;
                self.hero_panel = HeroPickerPanel::Browse;
                true
            }
            (SeatState::ChooseHero { seat, .. }, SeatEvent::Back)
                if seat.hero.is_some() && (seat.hero_locked || seat.plays.is_some()) =>
            {
                self.switching_hero = false;
                let view = self.table.take();
                self.go(SeatState::Seated { seat, view })
            }
            (
                SeatState::ChooseHero {
                    seat,
                    heroes: Some(heroes),
                },
                SeatEvent::OpenHeroManage(hero_id),
            ) if heroes.iter().any(|hero| hero.id == hero_id) => {
                self.state = SeatState::ChooseHero {
                    seat,
                    heroes: Some(heroes),
                };
                self.problem = None;
                self.hero_panel = HeroPickerPanel::Manage(hero_id);
                true
            }
            (state @ SeatState::ChooseHero { .. }, SeatEvent::OpenHeroImport) => {
                self.state = state;
                self.problem = None;
                self.hero_panel = HeroPickerPanel::Import;
                true
            }
            (state @ SeatState::ChooseHero { .. }, SeatEvent::CloseHeroPanel)
                if self.hero_panel != HeroPickerPanel::Browse =>
            {
                self.state = state;
                self.problem = None;
                self.hero_panel = HeroPickerPanel::Browse;
                true
            }
            (SeatState::Seated { seat, view }, SeatEvent::SwitchHero)
                if view.as_deref().is_none_or(|view| {
                    view.stage != wire::TableStage::Playing && view.story.is_none()
                }) =>
            {
                self.switching_hero = true;
                self.go(SeatState::ChooseHero { seat, heroes: None })
            }
            (state, SeatEvent::JoinAnswered(status)) => self.joined(state, status),
            (state, SeatEvent::Refused { kind, message }) => self.refused(state, kind, message),
            (SeatState::ChooseHero { seat, .. }, SeatEvent::HeroesLoaded(heroes)) => {
                if let HeroPickerPanel::Manage(hero_id) = self.hero_panel
                    && !heroes.iter().any(|hero| hero.id == hero_id)
                {
                    self.hero_panel = HeroPickerPanel::Browse;
                }
                self.go(SeatState::ChooseHero {
                    seat,
                    heroes: Some(heroes),
                })
            }
            (state @ SeatState::ChooseHero { .. }, SeatEvent::HeroChosen(seat)) => {
                if seat.hero.is_none() {
                    self.state = state;
                    return false;
                }
                self.switching_hero = false;
                self.seated(seat)
            }
            (SeatState::ChooseHero { seat, .. }, SeatEvent::MakeHero) => {
                self.go(SeatState::Creation { seat })
            }
            (SeatState::Seated { mut seat, .. }, SeatEvent::MakeHero) => {
                seat.hero_locked = false;
                self.go(SeatState::Creation { seat })
            }
            (SeatState::ChooseHero { mut seat, heroes }, SeatEvent::ViewLoaded(view)) => {
                self.is_host = view.is_host;
                let own_hero = view
                    .players
                    .iter()
                    .find(|player| player.you)
                    .and_then(|player| player.hero.as_ref());
                let started = view.story.is_some() || view.stage == wire::TableStage::Playing;
                if started || (!self.switching_hero && own_hero.is_some()) {
                    self.switching_hero = false;
                    self.hero_panel = HeroPickerPanel::Browse;
                    seat.hero_locked = true;
                    self.returning = Some(seat.clone());
                    self.table = None;
                    self.state = SeatState::Seated {
                        seat,
                        view: Some(view),
                    };
                    true
                } else {
                    let unchanged = self.table.as_deref() == Some(view.as_ref());
                    self.state = SeatState::ChooseHero { seat, heroes };
                    if unchanged {
                        return false;
                    }
                    self.table = Some(view);
                    true
                }
            }
            (state, SeatEvent::ShowSettings(shown)) => {
                self.state = state;
                self.settings = shown;
                true
            }
            (
                SeatState::Seated {
                    seat,
                    view: Some(view),
                },
                SeatEvent::InspectHero(hero_id),
            ) if view.stage != wire::TableStage::Playing
                && view.story.is_none()
                && view
                    .party_profiles
                    .iter()
                    .any(|profile| profile.hero_id == hero_id) =>
            {
                self.state = SeatState::Seated {
                    seat,
                    view: Some(view),
                };
                self.inspecting_hero = Some(hero_id);
                true
            }
            (
                state @ (SeatState::Seated { .. }
                | SeatState::ChooseHero { .. }
                | SeatState::Creation { .. }),
                SeatEvent::AskConfirm(kind),
            ) => {
                self.state = state;
                self.confirm = Some(kind);
                true
            }
            (
                state @ (SeatState::Seated { .. }
                | SeatState::ChooseHero { .. }
                | SeatState::Creation { .. }),
                SeatEvent::CancelConfirm | SeatEvent::Back,
            ) if self.confirm.is_some() => {
                self.state = state;
                self.confirm = None;
                true
            }
            (state @ SeatState::Seated { .. }, SeatEvent::CloseHeroInspect | SeatEvent::Back)
                if self.inspecting_hero.is_some() =>
            {
                self.state = state;
                self.inspecting_hero = None;
                true
            }
            (
                SeatState::Seated {
                    seat,
                    view: existing,
                },
                SeatEvent::ViewLoaded(view),
            ) => {
                if existing.as_deref() == Some(view.as_ref()) {
                    self.state = SeatState::Seated {
                        seat,
                        view: existing,
                    };
                    return false;
                }
                self.is_host = view.is_host;
                let playing = view.stage == wire::TableStage::Playing || view.story.is_some();
                if playing {
                    self.inspecting_hero = None;
                    self.confirm = None;
                } else if let Some(hero_id) = self.inspecting_hero
                    && !view
                        .party_profiles
                        .iter()
                        .any(|profile| profile.hero_id == hero_id)
                {
                    self.inspecting_hero = None;
                }
                self.state = SeatState::Seated {
                    seat,
                    view: Some(view),
                };
                true
            }
            (
                state @ (SeatState::Seated { .. }
                | SeatState::ChooseHero { .. }
                | SeatState::Creation { .. }),
                SeatEvent::IntentAnswered(reply),
            ) => match reply {
                SeatIntentReply::Left => {
                    self.returning = None;
                    self.switching_hero = false;
                    self.confirm = None;
                    self.go(SeatState::WhoAreYou)
                }
                SeatIntentReply::Declined { reason } => {
                    self.state = state;
                    self.problem = Some(reason);
                    true
                }
                SeatIntentReply::Applied => {
                    self.state = state;
                    self.problem = None;
                    true
                }
            },
            (state, _) => {
                self.state = state;
                false
            }
        }
    }

    fn hello(&mut self, hello: HelloReply) -> bool {
        self.switching_hero = false;
        match hello {
            HelloReply::Seated { seat } => self.seated(seat),
            HelloReply::Returning { seat, friends } => {
                self.returning = Some(seat);
                self.friends = friends;
                self.go(SeatState::WhoAreYou)
            }
            HelloReply::Unknown { friends } => {
                self.returning = None;
                self.friends = friends;
                self.go(SeatState::WhoAreYou)
            }
        }
    }

    /// A seat the host gave: a seat the host bound to a character, or whose hero's look is locked
    /// in, goes to the table, waiting for its first view; a hero chosen but not locked in goes
    /// back to the look studio (`creation`, owner 2026-11-16: nothing leaves the creator by
    /// itself); no hero yet chooses (or makes) one first.
    fn seated(&mut self, seat: SeatCard) -> bool {
        self.returning = Some(seat.clone());
        if seat.plays.is_some() || seat.hero_locked {
            return self.go(SeatState::Seated { seat, view: None });
        }
        if seat.hero.is_some() {
            return self.go(SeatState::Creation { seat });
        }
        self.go(SeatState::ChooseHero { seat, heroes: None })
    }

    fn joined(&mut self, from: SeatState, status: JoinStatus) -> bool {
        let asking = matches!(
            from,
            SeatState::WhoAreYou
                | SeatState::Guest
                | SeatState::Friend
                | SeatState::SigningIn { .. }
        );
        let waiting = matches!(from, SeatState::AwaitingApproval { .. });
        match status {
            JoinStatus::Seated { seat } if asking || waiting => self.seated(seat),
            JoinStatus::AwaitingApproval { request } if from == SeatState::Friend || waiting => {
                self.go(SeatState::AwaitingApproval { request })
            }
            JoinStatus::Refused if waiting => self.go(SeatState::Refused(RefusedReason::ByHost)),
            JoinStatus::NotAsked if waiting => self.go(SeatState::WhoAreYou),
            _ => {
                self.state = from;
                false
            }
        }
    }

    fn refused(&mut self, from: SeatState, kind: Option<SeatErrorKind>, message: String) -> bool {
        match kind {
            Some(SeatErrorKind::TableClosed) => self.go(SeatState::RoomEnded),
            Some(SeatErrorKind::TableFull) => self.go(SeatState::Refused(RefusedReason::TableFull)),
            Some(SeatErrorKind::GameStarted) => {
                self.go(SeatState::Refused(RefusedReason::GameStarted))
            }
            Some(SeatErrorKind::AccountsNotAvailable)
                if matches!(from, SeatState::SigningIn { .. }) =>
            {
                self.state = SeatState::SigningIn {
                    answer: Some(message),
                };
                true
            }
            Some(SeatErrorKind::UnknownKey)
                if matches!(
                    from,
                    SeatState::Seated { .. }
                        | SeatState::ChooseHero { .. }
                        | SeatState::Creation { .. }
                ) =>
            {
                self.returning = None;
                self.switching_hero = false;
                self.go(SeatState::WhoAreYou)
            }
            _ => {
                self.state = from;
                self.problem = Some(message);
                true
            }
        }
    }
}
