//! The TV lobby while the table gathers (`planning/phone-and-creation.md` P1 "TV lobby" and the
//! look studio's TV bullet): the room code and its QR, and one card per seat of the table, fed
//! from the seat book and creation, drawn on the existing `LobbyScreen`. Nothing private: a seat
//! shows its player's name, then "Making their hero…", then the locked hero's name, class and
//! picture with Ready; a seat gone away (`presence`) says Away.
//!
//! When the lobby opens (boot, and back from a day) and no day runs, the TV goes to the clean
//! fixture (`LOBBY_FIXTURE`, the one a day's runner starts from) through the playground's one
//! change path, without saving it as the owner's choice, so no scene, caption or sample party is
//! behind the lobby. The lobby stands on the adventure's picture, else the lobby hall plate.
//! While the table gathers, every look at the table (a seat view, the room, a phone seen) puts
//! the lobby up again when it changed. Start takes it down (`room::close_lobby`).
//!
//! Lines: `SEAT lobby shown seats= tv=shown|<status>`, `SEAT lobby backdrop tv=`.

use std::sync::Arc;
use std::time::Duration;

use df_playground::lobby::change::{
    JoinEdit, LobbyLine, LobbyPart, PartyEdit, ScreenEdit, SeatEdit,
};
use df_playground::lobby::model::{
    JoinCode, LobbyScreen, LobbySeat, PartySummary, SeatState, SummaryIcon,
};
use df_playground::overlay::Edit;
use df_playground::scene::{ImageSlot, SceneChange};
use df_playground::seat::wire::{TablePlayer, TvScreen};

use super::table;
use crate::dev_http::RouteError;
use crate::engine::limits::DEV_SEAT_COUNT;
use crate::engine::report::EngineError;
use crate::engine::request::AudienceSpec;
use crate::state::AppState;
use crate::tempo::LobbySignal;

/// The fixture the TV shows behind the lobby: the clean one a day's runner starts from (no
/// figures, caption, card, party or title).
pub(crate) const LOBBY_FIXTURE: &str = "painters_day";
/// The fixture of the TV's home screen: the landing the table boots to, and the one the host's
/// Home choice brings back.
pub(crate) const HOME_FIXTURE: &str = "ui_home.json";
/// The lobby's picture when the adventure has none.
pub(crate) const LOBBY_PLATE: &str = "tv-lobby-hall.png";
/// The lobby's tempo music table in the playground assets directory.
const LOBBY_MUSIC_TABLE: &str = "lobby.music.json";
/// What a seat's card says while its player chooses a hero.
const CHOOSING_WORDS: &str = "Choosing a hero";
/// What a seat's card says while its player makes their hero.
const MAKING_WORDS: &str = "Making their hero…";
/// The badge of a seat gone away.
const AWAY_WORD: &str = "Away";
/// The badge of a locked-in hero whose player is not ready yet.
const NOT_READY_WORD: &str = "Not ready";

/// The lobby's look, taken when it opens: the adventure's title and picture, which the clean
/// fixture does not carry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct LobbyLook {
    pub(crate) title: Option<String>,
    pub(crate) subtitle: Option<String>,
    pub(crate) picture: Option<String>,
}

/// Typed summary of the lobby's state used to drive context-relevant tempo music impulses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct LobbyMood {
    seated: usize,
    creating: usize,
    locked: usize,
    ready: usize,
}

impl LobbyMood {
    fn of(seats: &[SeatFacts]) -> Self {
        let mut mood = Self {
            seated: seats.len(),
            ..Self::default()
        };
        for facts in seats {
            if facts.locked && facts.player.hero.is_some() {
                mood.locked += 1;
            } else if facts.player.hero.is_some() {
                mood.creating += 1;
            }
            if facts.player.ready {
                mood.ready += 1;
            }
        }
        mood
    }
}

/// Maps a typed lobby state transition to a [`LobbySignal`] for [`crate::tempo::TempoDirector`].
fn mood_signal(previous: Option<LobbyMood>, current: LobbyMood) -> Option<LobbySignal> {
    match previous {
        None => {
            if current.seated == 0 {
                None
            } else if current.ready == current.seated {
                Some(LobbySignal::PartyReady)
            } else if current.ready > 0 {
                Some(LobbySignal::PlayerReady)
            } else if current.locked > 0 {
                Some(LobbySignal::HeroLocked)
            } else if current.creating > 0 {
                Some(LobbySignal::HeroCreating)
            } else {
                Some(LobbySignal::PlayerJoined)
            }
        }
        Some(prev) if prev == current => None,
        Some(prev) => {
            if current.seated == 0 {
                Some(LobbySignal::TableQuiet)
            } else if current.ready == current.seated
                && !(prev.seated > 0 && prev.ready == prev.seated)
            {
                Some(LobbySignal::PartyReady)
            } else if current.ready > prev.ready {
                Some(LobbySignal::PlayerReady)
            } else if current.ready < prev.ready {
                Some(LobbySignal::PlayerUnready)
            } else if current.locked > prev.locked {
                Some(LobbySignal::HeroLocked)
            } else if current.creating > prev.creating {
                Some(LobbySignal::HeroCreating)
            } else if current.seated > prev.seated {
                Some(LobbySignal::PlayerJoined)
            } else {
                None
            }
        }
    }
}

/// The lobby as last put up, so an unchanged one is not put up again.
#[derive(Debug, Default)]
pub(crate) struct LobbyShown {
    pub(crate) look: LobbyLook,
    last: Option<LobbyScreen>,
    mood: Option<LobbyMood>,
    /// Whether the TV shows the home screen the host chooses from (`show_home`): the lobby is not
    /// put up behind it, and `open` takes it down.
    home_up: bool,
}

impl LobbyShown {
    /// Forgets the lobby put up: the next look puts it up again.
    pub(crate) fn forget(&mut self) {
        self.last = None;
        self.mood = None;
    }
}

/// What a seat's card shows: the player, whether they are here and ready, and their hero once
/// they chose one (with whether its look is locked in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeatFacts {
    pub(crate) seat: u64,
    pub(crate) joined_ms: u64,
    pub(crate) player: TablePlayer,
    pub(crate) locked: bool,
    /// Whether the seat is the host (`SeatDesk::host_seat`): its card wears the crown.
    pub(crate) host: bool,
}

/// Formats a lowercase slug like `"fighter"` or `"wild-magic"` for display on the TV lobby card.
fn title_label(id: &str) -> String {
    id.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = first.to_uppercase().to_string();
                    out.push_str(chars.as_str());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The card of one held seat.
fn seat_card(facts: &SeatFacts) -> LobbySeat {
    let player = &facts.player;
    let hero = player.hero.as_ref().filter(|_| facts.locked);
    let mut card = LobbySeat {
        state: SeatState::Creating,
        name: Some(player.name.clone()),
        class: None,
        glyph: None,
        level: None,
        portrait: None,
        host: facts.host,
        progress_percent: None,
        step: None,
        stage: None,
        badge: None,
        controller: false,
    };
    match hero {
        Some(hero) => {
            card.state = SeatState::LockedIn;
            card.name = Some(hero.name.clone());
            card.class = Some(title_label(&hero.class));
            card.portrait = hero
                .pack
                .headshot
                .picture()
                .map(str::to_owned)
                .or_else(|| hero.portrait.clone());
            card.badge = (!player.ready).then(|| NOT_READY_WORD.to_owned());
        }
        None if player.hero.is_some() => card.stage = Some(MAKING_WORDS.to_owned()),
        None => card.stage = Some(CHOOSING_WORDS.to_owned()),
    }
    if !player.present {
        card.badge = Some(AWAY_WORD.to_owned());
    }
    card
}

/// The lobby of `seats` (the held seats, compacted and ordered by join order) with the look `look`
/// and the join panel `join`: the title, occupied cards first in FIFO join order followed by open
/// slots up to table capacity, the join panel and how many are here and ready. No begin button: the
/// phones start the game.
pub(crate) fn lobby_screen(look: &LobbyLook, join: JoinCode, seats: &[SeatFacts]) -> LobbyScreen {
    let capacity = usize::try_from(DEV_SEAT_COUNT).unwrap_or(usize::MAX);
    let mut ordered: Vec<&SeatFacts> = seats.iter().collect();
    ordered.sort_by_key(|facts| (facts.joined_ms, facts.seat));
    let mut cards: Vec<LobbySeat> = ordered.into_iter().take(capacity).map(seat_card).collect();
    while cards.len() < capacity {
        cards.push(open_seat());
    }
    let here = seats.iter().filter(|facts| facts.player.present).count();
    let ready = seats
        .iter()
        .filter(|facts| facts.player.present && facts.player.ready)
        .count();
    let count = |value: usize| u8::try_from(value).unwrap_or(u8::MAX);
    LobbyScreen {
        eyebrow: None,
        title: look.title.clone().unwrap_or_default(),
        subtitle: look.subtitle.clone(),
        seats: cards,
        join: Some(join),
        party: Some(PartySummary {
            joined: count(here),
            capacity: count(usize::try_from(DEV_SEAT_COUNT).unwrap_or(usize::MAX)),
            word: Some("Here".to_owned()),
            detail: Some(format!("{ready} ready")),
            icon: SummaryIcon::People,
        }),
        begin: None,
        focus: None,
    }
}

fn open_seat() -> LobbySeat {
    LobbySeat {
        state: SeatState::Open,
        name: None,
        class: None,
        glyph: None,
        level: None,
        portrait: None,
        host: false,
        progress_percent: None,
        step: None,
        stage: None,
        badge: None,
        controller: false,
    }
}

/// The live changes that put `screen` up whole, from a cleared lobby.
fn screen_edits(screen: &LobbyScreen) -> Vec<SceneChange> {
    let mut edits = vec![ScreenEdit::LobbyClear {}];
    if !screen.title.trim().is_empty() {
        edits.push(ScreenEdit::LobbyLine {
            field: LobbyLine::Title,
            text: screen.title.clone(),
        });
    }
    if let Some(subtitle) = screen
        .subtitle
        .as_ref()
        .filter(|line| !line.trim().is_empty())
    {
        edits.push(ScreenEdit::LobbyLine {
            field: LobbyLine::Subtitle,
            text: subtitle.clone(),
        });
    }
    edits.push(ScreenEdit::LobbySeats {
        count: screen.seats.len(),
    });
    for (index, seat) in screen.seats.iter().enumerate() {
        if seat.state == SeatState::Open {
            continue;
        }
        edits.push(ScreenEdit::LobbySeat {
            number: index + 1,
            seat: SeatEdit {
                state: Some(seat.state),
                name: seat.name.clone(),
                class: seat.class.clone(),
                portrait: seat.portrait.clone(),
                host: Some(seat.host),
                stage: seat.stage.clone(),
                badge: seat.badge.clone(),
                ..SeatEdit::default()
            },
        });
    }
    if let Some(join) = &screen.join {
        edits.push(ScreenEdit::LobbyJoin {
            join: JoinEdit {
                hint: join.hint.clone(),
                join_link: join.join_link.clone(),
                game_code: join.game_code.clone(),
                qr: join.qr.clone(),
            },
        });
    }
    if let Some(party) = &screen.party {
        edits.push(ScreenEdit::LobbyParty {
            party: PartyEdit {
                joined: Some(party.joined),
                capacity: Some(party.capacity),
                word: party.word.clone(),
                detail: party.detail.clone(),
                icon: Some(party.icon),
            },
        });
    }
    edits.push(ScreenEdit::LobbyRemove {
        part: LobbyPart::Begin,
    });
    let mut changes = vec![SceneChange::Home {
        edit: df_playground::home::change::HomeEdit::Clear {},
    }];
    changes.extend(edits.into_iter().map(|edit| SceneChange::Screen { edit }));
    changes
}

/// Whether the table gathers now (the lobby, no day started).
pub(crate) async fn gathering(state: &AppState) -> bool {
    match state.engine() {
        Ok(engine) => engine
            .intent_view(AudienceSpec::Tv)
            .await
            .is_ok_and(|view| table::is_gathering(&view)),
        Err(_) => false,
    }
}

/// The held seats as their cards need them, by seat.
async fn seat_facts(state: &AppState) -> Option<Vec<SeatFacts>> {
    let records = state.seats().open().await.ok()?.books().records().to_vec();
    let players = super::routes::table_players(state, &records, None)
        .await
        .ok()?;
    let host = state.seats().host_seat();
    let mut open = state.seats().open().await.ok()?;
    let books = open.books();
    Some(
        records
            .iter()
            .zip(players)
            .map(|(record, player)| SeatFacts {
                seat: record.seat,
                joined_ms: record.joined_ms,
                locked: books.card_of(record).hero_locked,
                host: host == Some(record.seat),
                player,
            })
            .collect(),
    )
}

/// How long the lobby's opening at boot waits for the table's engine, which the server starts as
/// it begins to serve.
const ENGINE_WAIT: Duration = Duration::from_secs(10);
/// How often the opening looks for the engine while it waits.
const ENGINE_LOOK: Duration = Duration::from_millis(50);

/// Whether the table's engine runs, waiting up to `ENGINE_WAIT` for it while it is not set yet
/// (the boot: the server starts it as it begins to serve). An engine that failed to start is not
/// waited for.
pub(crate) async fn engine_started(state: &AppState) -> bool {
    let deadline = tokio::time::Instant::now() + ENGINE_WAIT;
    loop {
        match state.engine() {
            Ok(_) => return true,
            Err(EngineError::Stopped) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(ENGINE_LOOK).await;
            }
            Err(_) => return false,
        }
    }
}

/// The lobby opens: unless a day runs, the TV goes to the clean fixture (not saved as the owner's
/// choice), the lobby stands on the adventure's picture (else the hall plate) and is put up. The
/// TV's answer, for the caller's line.
pub(crate) async fn open(state: &Arc<AppState>) -> String {
    if !engine_started(state).await {
        return "no_engine".to_owned();
    }
    let running = match state.seats().scenario() {
        Some(scenario) => !scenario.party().await.is_empty(),
        None => false,
    };
    if running || !gathering(state).await {
        return "playing".to_owned();
    }
    state.seats().lobby().home_up = false;
    // No seat plays a day left from before: a binding to a hero's day persona goes (a closed tab's
    // half-made hero never reaches a run).
    super::scenario::clear_bindings(state).await;
    // The adventure's title and picture are the landing page's: taken before the clean fixture
    // clears the live scene.
    let look = match state.playground().snapshot().scene.home {
        Edit::Set(home) => home
            .adventure
            .map_or_else(LobbyLook::default, |adventure| LobbyLook {
                title: Some(adventure.title).filter(|title| !title.trim().is_empty()),
                subtitle: None,
                picture: adventure.picture,
            }),
        Edit::Keep | Edit::Clear => LobbyLook::default(),
    };
    if let Err(error) =
        crate::playground::go_fixture(state, &state.playground().files().lobby_fixture()).await
    {
        state.record_line(format!(
            "SEAT lobby fixture_refused status={}",
            error.status().as_u16()
        ));
    }
    {
        let mut shown = state.seats().lobby();
        shown.look = look.clone();
        shown.forget();
    }
    let backdrop = SceneChange::Image {
        slot: ImageSlot::TvBackdrop,
        media: look.picture.unwrap_or_else(|| LOBBY_PLATE.to_owned()),
        caption: None,
        rotation_degrees: 0,
        slide: None,
        layout: None,
        plate: df_playground::fixture::PlateKind::default(),
    };
    let clear_home = SceneChange::Home {
        edit: df_playground::home::change::HomeEdit::Clear {},
    };
    // Clear any Home Configure overlay and paint the lobby backdrop; a picture the media library
    // lacks leaves the lobby on the plain stage, never off the TV.
    let painted = crate::playground::apply_scene_changes(state, vec![clear_home, backdrop])
        .await
        .map_or_else(
            |error| error.status.as_u16().to_string(),
            |_| "shown".to_owned(),
        );
    state.record_line(format!("SEAT lobby backdrop tv={painted}"));
    start_lobby_music(state).await;
    show(state).await
}

/// Activates the lobby's music table through the single shared [`crate::tempo::TempoDirector`].
async fn start_lobby_music(state: &AppState) {
    let Some(tempo) = state.tempo() else {
        return;
    };
    match tempo.activate_context(LOBBY_MUSIC_TABLE, true).await {
        Ok(_) => state.record_line("SEAT lobby music=started".to_owned()),
        Err(error) => state.record_line(format!("SEAT lobby music=skipped reason={}", error.key())),
    }
}

/// Posts a typed [`LobbySignal`] through [`crate::tempo::TempoDirector`] when the lobby's mood
/// changes.
async fn update_lobby_music(state: &AppState, seats: &[SeatFacts]) {
    let Some(tempo) = state.tempo() else {
        return;
    };
    let current = LobbyMood::of(seats);
    let signal = {
        let mut shown = state.seats().lobby();
        let previous = shown.mood;
        shown.mood = Some(current);
        mood_signal(previous, current)
    };
    if let Some(signal) = signal
        && let Err(error) = tempo.signal(signal).await
    {
        state.record_line(format!(
            "SEAT lobby music_impulse_skipped kind={} error={}",
            signal.kind(),
            error.key()
        ));
    }
}

/// Shows the home screen on the TV (`HOME_FIXTURE`), at boot and when the host goes back to it, and
/// keeps the lobby off it until the host opens the lobby (`open`).
pub(crate) async fn show_home(
    state: &Arc<AppState>,
) -> Result<df_playground::controls::ControlsReply, crate::playground::PlaygroundChangeError> {
    let shown = crate::playground::go_fixture(state, HOME_FIXTURE).await?;
    let mut lobby = state.seats().lobby();
    lobby.forget();
    lobby.home_up = true;
    Ok(shown)
}

/// Which screen the TV shows: play once the table is not gathering, else the home screen while it
/// is up (`show_home`), else the lobby. `gathering` is the table's state as the caller read it.
pub(crate) fn tv_screen_of(state: &AppState, gathering: bool) -> TvScreen {
    if !gathering {
        TvScreen::Play
    } else if state.seats().lobby().home_up {
        TvScreen::Home
    } else {
        TvScreen::Lobby
    }
}

/// Puts the lobby up while the table gathers, when it changed since it was last put up. The TV's
/// answer, for the caller's line; `unchanged` or `playing` when nothing was put up.
pub(crate) async fn show(state: &AppState) -> String {
    if state.battle_session().status().active {
        return "battle".to_owned();
    }
    if matches!(
        state.playground().snapshot().scene.home,
        df_playground::overlay::Edit::Set(_)
    ) {
        return "configuring".to_owned();
    }
    if !gathering(state).await {
        return "playing".to_owned();
    }
    if state.seats().lobby().home_up {
        return "home".to_owned();
    }
    let Some(seats) = seat_facts(state).await else {
        return "unreadable".to_owned();
    };
    let code = state.seats().room_code();
    let join = super::room::join_code(state, &code);
    let screen = {
        let mut look = state.seats().lobby().look.clone();
        super::adventure::dress(state, &mut look);
        let shown = state.seats().lobby();
        let screen = lobby_screen(&look, join, &seats);
        if shown.last.as_ref() == Some(&screen) {
            return "unchanged".to_owned();
        }
        screen
    };
    let shown = crate::playground::apply_scene_changes(state, screen_edits(&screen))
        .await
        .map_or_else(
            |error| error.status.as_u16().to_string(),
            |_| "shown".to_owned(),
        );
    state.record_line(format!("SEAT lobby shown seats={} tv={shown}", seats.len()));
    if shown == "shown" {
        state.seats().lobby().last = Some(screen);
        update_lobby_music(state, &seats).await;
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::{LOBBY_MUSIC_TABLE, LobbyMood, LobbySignal, mood_signal};

    #[test]
    fn mood_signal_tracks_lobby_progression_and_unready() {
        let empty = LobbyMood::default();
        let joined = LobbyMood {
            seated: 1,
            creating: 0,
            locked: 0,
            ready: 0,
        };
        let creating = LobbyMood {
            seated: 1,
            creating: 1,
            locked: 0,
            ready: 0,
        };
        let locked = LobbyMood {
            seated: 1,
            creating: 0,
            locked: 1,
            ready: 0,
        };
        let ready = LobbyMood {
            seated: 1,
            creating: 0,
            locked: 1,
            ready: 1,
        };
        assert_eq!(mood_signal(None, empty), None);
        assert_eq!(
            mood_signal(Some(empty), joined),
            Some(LobbySignal::PlayerJoined)
        );
        assert_eq!(
            mood_signal(Some(joined), creating),
            Some(LobbySignal::HeroCreating)
        );
        assert_eq!(
            mood_signal(Some(creating), locked),
            Some(LobbySignal::HeroLocked)
        );
        assert_eq!(
            mood_signal(Some(locked), ready),
            Some(LobbySignal::PartyReady)
        );
        assert_eq!(mood_signal(Some(ready), ready), None);
        assert_eq!(
            mood_signal(Some(ready), locked),
            Some(LobbySignal::PlayerUnready)
        );
        assert_eq!(
            mood_signal(Some(locked), empty),
            Some(LobbySignal::TableQuiet)
        );
    }

    #[test]
    fn lobby_music_table_asset_parses_cleanly_and_covers_all_lobby_signals() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/playground")
            .join(LOBBY_MUSIC_TABLE);
        let bytes = std::fs::read(&path).expect("lobby.music.json exists");
        let table = crate::tempo::table::MusicTable::from_json(&bytes)
            .expect("lobby.music.json is a valid tempo music table");
        assert_eq!(table.base, "gathering");
        assert_eq!(table.profiles.len(), 3);
        for signal in [
            LobbySignal::LobbyOpen,
            LobbySignal::PlayerJoined,
            LobbySignal::HeroCreating,
            LobbySignal::HeroLocked,
            LobbySignal::PlayerReady,
            LobbySignal::PartyReady,
            LobbySignal::PlayerUnready,
            LobbySignal::TableQuiet,
        ] {
            assert!(
                table.impulse(signal.kind()).is_some(),
                "lobby.music.json is missing impulse for {signal:?}"
            );
        }
    }

    #[test]
    fn lobby_screen_compacts_seats_by_join_order_without_leading_gap() {
        use df_playground::lobby::model::{JoinCode, SeatState};
        use df_playground::seat::wire::TablePlayer;

        use super::{LobbyLook, SeatFacts, lobby_screen};

        let seat3 = SeatFacts {
            seat: 3,
            joined_ms: 100,
            locked: false,
            host: true,
            player: TablePlayer {
                seat: 3,
                name: "Cara".to_owned(),
                present: true,
                ready: false,
                you: false,
                hero: None,
            },
        };
        let seat2 = SeatFacts {
            seat: 2,
            joined_ms: 200,
            locked: false,
            host: false,
            player: TablePlayer {
                seat: 2,
                name: "Bob".to_owned(),
                present: true,
                ready: false,
                you: false,
                hero: None,
            },
        };
        let join = JoinCode {
            hint: None,
            join_link: None,
            game_code: Some("ABCDEF".to_owned()),
            qr: None,
        };
        // Seat 1 is absent; seat 3 joined before seat 2.
        let screen = lobby_screen(&LobbyLook::default(), join, &[seat2, seat3]);
        assert_eq!(screen.seats.len(), 6);
        assert_eq!(screen.seats[0].state, SeatState::Creating);
        assert_eq!(screen.seats[0].name.as_deref(), Some("Cara"));
        assert!(screen.seats[0].host);
        assert_eq!(screen.seats[1].state, SeatState::Creating);
        assert_eq!(screen.seats[1].name.as_deref(), Some("Bob"));
        assert!(!screen.seats[1].host);
        for slot in &screen.seats[2..] {
            assert_eq!(slot.state, SeatState::Open);
            assert!(slot.name.is_none());
        }
    }
}
