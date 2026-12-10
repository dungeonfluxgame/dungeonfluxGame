//! The table's scenario (`serve --scenario <beats file>`): when a phone starts the game from the
//! lobby, the host starts the day for that seat's hero, with no command typed during play.
//!
//! It runs the dev runner (`development/market-thread.sh`) on the beats file in player mode for
//! the seat (`DF_RUN_PLAYER`), its hero as the roam's character (`DF_RUN_ROAM`, the persona id
//! `hero-<id>`, and `DF_RUN_HERO_*` for the runner to make the hero's persona, kit sheets and
//! starting plate: `DF_RUN_HERO_SHEET` is the reference sheet the look studio answers for the
//! hero, `DF_RUN_HERO_LOOK` the locked design in words), as a child process the host owns: its
//! output goes to a log file, it is stopped with its whole process tree when the host stops
//! (`taskkill /T` on Windows; elsewhere the runner alone is killed), and one runs at a time. It
//! never sets a paid switch (`DF_RUN_TTS`, `DF_RUN_MUSIC`): the runner uses what the toolbar says
//! and logs it (owner, 2026-11-16). The seat is bound to the hero's persona, so its phone plays the
//! day. A runner that exits with `PREPARE_FAILED_STATUS` could not make the hero ready.
//!
//! One runner plays the day for the whole party: every seat at the table, in seat order. Besides
//! the single-seat variables (of the first seat, unchanged for a one-seat day) it gets
//! `DF_RUN_PLAYERS` (`1,2`: the seats, in seat order) and, for each seat `n`, `DF_RUN_HERO_<n>_ID`,
//! `_NAME`,
//! `_SPECIES`, `_CLASS`, `_SHEET`, `_LOOK`, `_LOOK_KEY` and `_PERSONA`, which mean what the
//! single-seat `DF_RUN_HERO_*` variables (and `DF_RUN_ROAM`) mean. Every seat of the party is bound
//! at Start, unbound and told how the day ended at its end.
//!
//! The beats the day is played on follow the adventure picked in the lobby (`adventure`): free
//! roam plays the table's beats file as before; a story plays the beats `story_scenario` writes
//! from the stored story at this Start, with the party's heroes seated as its players. A story
//! that cannot be had does not start the day (`start_failed cause=no_story`); it never falls back
//! to free roam.
//!
//! The runner runs in Git Bash, named by path (`find_shell`): on Windows a bare `bash` is the
//! System32 WSL launcher, which CreateProcess finds before the PATH.
//!
//! Lines: `SCENARIO started seat= seats= hero= persona= adventure=free_roam|story beats= token=
//! log=`, `SCENARIO ended status= seat=
//! seats=`, `SCENARIO start_failed cause= seat= seats=`, `SCENARIO already_running`, `SCENARIO
//! stopped tree=` (`seat` is the party's first seat).
//! How the seat's day ended (`DayEnd`) is in its seat view, so its phone says so.
//!
//! The seat plays the hero's persona only for the day: Start binds it, and the end of the day
//! (and a host start, whose table is back in the lobby) clears it (`SCENARIO unbound seat=
//! persona=`). A seat's play screen shows only while its day runs or after it ended (`playing`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, PoisonError};

use tokio::sync::Mutex;

use df_playground::seat::wire::{CarriedItem, DayEnd, HeroCarryOver, PendingChronicleOffer};

use super::adventure::AdventureMode;
use super::book::{Book, HeroRecord, SeatRecord};
use super::request::SeatError;
use crate::engine::request::ForceRequest;
use crate::io_cause::IoCause;
use crate::look::studio::LookStudio;
use crate::state::AppState;

/// The runner the scenario runs, relative to the checkout the host is started in.
const RUNNER: &str = "development/market-thread.sh";
/// Where a scenario's runner copy and logs go, relative to the checkout.
pub(super) const SCENARIO_DIRECTORY: &str = "artifacts/tmp/scenario";

/// Minimal parent environment variables forwarded to the dev scenario runner subprocess after
/// `env_clear()`, preventing host API keys, payment secrets, and DB URLs from leaking into the
/// bash runner.
const SCENARIO_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "COMSPEC",
    "MSYS2_ARG_CONV_EXCL",
];

fn is_scenario_allowed_env_name(name: &str) -> bool {
    SCENARIO_ENV_ALLOWLIST
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name))
}

fn filtered_scenario_env<I, K, V>(vars: I) -> Vec<(OsString, OsString)>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<OsString>,
    V: Into<OsString>,
{
    vars.into_iter()
        .filter_map(|(k, v)| {
            let key: OsString = k.into();
            let name = key.to_str()?;
            is_scenario_allowed_env_name(name).then(|| (key, v.into()))
        })
        .collect()
}

fn is_non_dev_scenario_profile(df_env: Option<&str>, df_profile: Option<&str>) -> bool {
    let disallowed = |raw: Option<&str>| {
        raw.map(str::trim).is_some_and(|value| {
            !value.is_empty()
                && !value.eq_ignore_ascii_case("dev")
                && !value.eq_ignore_ascii_case("development")
                && !value.eq_ignore_ascii_case("local")
                && !value.eq_ignore_ascii_case("test")
        })
    };
    cfg!(not(feature = "dev-surfaces")) || disallowed(df_env) || disallowed(df_profile)
}

/// The scenario the table plays, and the run of it going now.
#[derive(Debug)]
pub struct Scenario {
    beats: PathBuf,
    /// The bash that runs the runner (`find_shell`).
    shell: PathBuf,
    /// The host's own loopback port, which the runner drives.
    port: u16,
    /// Held for a whole launch, so two Start taps never start two days.
    running: Mutex<Option<Running>>,
    /// How the last day ended; none while it runs.
    ended: std::sync::Mutex<Option<Ended>>,
    /// Per-seat end-of-run chronicle & loot carry-over offers awaiting player decision.
    pending_chronicles: std::sync::Mutex<std::collections::HashMap<u64, PendingChronicleOffer>>,
}

/// The run going now: the task waiting on the runner, the runner's process id, and each seat of
/// the party with the persona it plays, in seat order.
#[derive(Debug)]
struct Running {
    task: tokio::task::JoinHandle<()>,
    pid: Option<u32>,
    party: Vec<(u64, String)>,
    heroes: Vec<super::saves::SavedHero>,
    /// The run's token (`DF_RUN_TOKEN`): the runner sends it with its seat calls.
    #[cfg_attr(
        not(feature = "dev-surfaces"),
        expect(dead_code, reason = "only the dev seat routes check the token")
    )]
    token: String,
}

/// A new run token: 128 cryptographically random bits from the OS CSPRNG as hexadecimal digits.
fn new_run_token() -> String {
    let bytes = df_campaign::secrets::random_bytes::<16>()
        .expect("operating system CSPRNG must be available");
    df_campaign::secrets::hex(&bytes)
}

/// How the last day ended, and for which seats, each with the persona it played (none when it
/// never got one).
#[derive(Debug, Clone)]
struct Ended {
    end: DayEnd,
    party: Vec<(u64, Option<String>)>,
    /// Why the day did not start, as its cause key, when it did not.
    cause: Option<String>,
}

impl Ended {
    /// Whether `seat` played the day (the outer `Option`), and the persona it played.
    fn persona_of(&self, seat: u64) -> Option<Option<String>> {
        self.party
            .iter()
            .find(|(played, _)| *played == seat)
            .map(|(_, persona)| persona.clone())
    }
}

/// `seats` as a log line and the runner write them: `1,2`.
pub(crate) fn seats_text(seats: impl IntoIterator<Item = u64>) -> String {
    seats
        .into_iter()
        .map(|seat| seat.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Where Git for Windows installs, when `git` does not say.
#[cfg(windows)]
const GIT_BASH: &str = r"C:\Program Files\Git\bin\bash.exe";
/// The variable that names the scenario's shell when `--scenario-shell` does not.
pub const SHELL_VARIABLE: &str = "DF_SCENARIO_SHELL";

/// No bash to run the scenario's runner was found: the paths tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellMissing {
    pub tried: Vec<PathBuf>,
}

impl std::fmt::Display for ShellMissing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tried: Vec<String> = self
            .tried
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        write!(
            formatter,
            "the scenario needs Git Bash to run its runner and found none (tried: {}); install \
             Git for Windows, or name the shell with --scenario-shell <path> or {SHELL_VARIABLE}",
            tried.join(", ")
        )
    }
}

impl std::error::Error for ShellMissing {}

/// The bash that runs the runner: the one named (`--scenario-shell`, else `DF_SCENARIO_SHELL`),
/// which must exist, else Git Bash of the Git install (`git --exec-path`, then its usual place).
pub async fn find_shell(named: Option<&Path>) -> Result<PathBuf, ShellMissing> {
    let named = named
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os(SHELL_VARIABLE).map(PathBuf::from));
    let candidates = match named {
        Some(path) => vec![path],
        None => installed_shells().await,
    };
    for candidate in &candidates {
        if tokio::fs::metadata(candidate)
            .await
            .is_ok_and(|found| found.is_file())
        {
            return Ok(candidate.clone());
        }
    }
    Err(ShellMissing { tried: candidates })
}

/// Git Bash beside the Git on the PATH (`<git>/mingw64/libexec/git-core` → `<git>/bin/bash.exe`),
/// then where Git for Windows installs.
#[cfg(windows)]
async fn installed_shells() -> Vec<PathBuf> {
    let mut shells = Vec::new();
    let exec_path = tokio::process::Command::new("git")
        .arg("--exec-path")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    if let Some(output) = exec_path.ok().filter(|output| output.status.success()) {
        let exec_path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        if let Some(git) = exec_path.ancestors().nth(3) {
            shells.push(git.join("bin").join("bash.exe"));
        }
    }
    shells.push(PathBuf::from(GIT_BASH));
    shells
}

/// Elsewhere bash is where the system keeps it.
#[cfg(not(windows))]
async fn installed_shells() -> Vec<PathBuf> {
    vec![PathBuf::from("/bin/bash"), PathBuf::from("/usr/bin/bash")]
}

/// The start of a run token, as a line writes it: enough to tell runs apart.
pub(crate) fn token_prefix(token: &str) -> &str {
    token.get(..8).unwrap_or(token)
}

/// What the id of a hero's day persona starts with, before the hero's number.
const HERO_PERSONA_PREFIX: &str = "hero-";

/// The persona id a hero plays the scenario as.
pub(crate) fn persona_of(hero: u64) -> String {
    format!("{HERO_PERSONA_PREFIX}{hero}")
}

/// The hero whose day persona `persona` is (`persona_of`), when it is one: a player's hero, never
/// one of the world's people.
pub(crate) fn hero_of_persona(persona: &str) -> Option<u64> {
    let hero = persona.strip_prefix(HERO_PERSONA_PREFIX)?;
    let number: u64 = hero.parse().ok()?;
    (persona_of(number) == persona).then_some(number)
}

impl Scenario {
    pub fn new(beats: PathBuf, shell: PathBuf, port: u16) -> Self {
        Self {
            beats,
            shell,
            port,
            running: Mutex::new(None),
            ended: std::sync::Mutex::new(None),
            pending_chronicles: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Pending end-of-run chronicle & loot carry-over offer for `seat`, if any.
    pub(crate) fn pending_chronicle(&self, seat: u64) -> Option<PendingChronicleOffer> {
        self.pending_chronicles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&seat)
            .cloned()
    }

    /// Records a pending end-of-run chronicle offer for `seat`.
    pub(crate) fn set_pending_chronicle(&self, seat: u64, offer: PendingChronicleOffer) {
        self.pending_chronicles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(seat, offer);
    }

    /// Consumes and returns the pending chronicle offer for `seat`, if any.
    pub(crate) fn take_pending_chronicle(&self, seat: u64) -> Option<PendingChronicleOffer> {
        self.pending_chronicles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&seat)
    }

    /// Clears all pending chronicle offers when a new run begins.
    fn clear_pending_chronicles(&self) {
        self.pending_chronicles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// How `seat`'s day ended, when it ended.
    pub(crate) fn day_end(&self, seat: u64) -> Option<DayEnd> {
        self.ended_of(seat).map(|ended| ended.end)
    }

    /// Why `seat`'s day did not start, in the player's words, when it did not.
    pub(crate) fn start_problem(&self, seat: u64) -> Option<String> {
        let cause = self.ended_of(seat)?.cause?;
        Some(format!("The game couldn't start: {}.", cause_words(&cause)))
    }

    fn ended_of(&self, seat: u64) -> Option<Ended> {
        self.ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|ended| ended.persona_of(seat).is_some())
    }

    fn set_ended(&self, ended: Option<Ended>) {
        *self.ended.lock().unwrap_or_else(PoisonError::into_inner) = ended;
    }

    /// The persona `seat` plays in the day running now or the day that ended: its play screen
    /// shows only then.
    pub(crate) async fn playing(&self, seat: u64) -> Option<String> {
        let running = self
            .running
            .lock()
            .await
            .as_ref()
            .filter(|running| !running.task.is_finished())
            .and_then(|running| {
                running
                    .party
                    .iter()
                    .find(|(played, _)| *played == seat)
                    .map(|(_, persona)| persona.clone())
            });
        running.or_else(|| {
            self.ended_of(seat)
                .and_then(|ended| ended.persona_of(seat).flatten())
        })
    }

    /// The token of the day running now, with its seats; none when no day runs.
    pub(crate) async fn run(&self) -> Option<(String, Vec<u64>)> {
        self.running
            .lock()
            .await
            .as_ref()
            .filter(|running| !running.task.is_finished())
            .map(|running| {
                let seats = running.party.iter().map(|(seat, _)| *seat).collect();
                (running.token.clone(), seats)
            })
    }

    /// A day running for `party` with `token`, with no runner: for the tests of the token check.
    #[cfg(all(test, feature = "dev-surfaces"))]
    pub(crate) async fn run_for_test(&self, party: Vec<(u64, String)>, token: &str) {
        *self.running.lock().await = Some(Running {
            task: tokio::spawn(std::future::pending()),
            pid: None,
            party,
            heroes: Vec::new(),
            token: token.to_owned(),
        });
    }

    /// The seats of the day running now, in seat order; none when no day runs.
    pub(crate) async fn party(&self) -> Vec<u64> {
        self.running
            .lock()
            .await
            .as_ref()
            .filter(|running| !running.task.is_finished())
            .map(|running| running.party.iter().map(|(seat, _)| *seat).collect())
            .unwrap_or_default()
    }

    /// The heroes playing in the running day, for saving the adventure.
    pub(crate) async fn running_heroes(&self) -> Vec<super::saves::SavedHero> {
        self.running
            .lock()
            .await
            .as_ref()
            .filter(|running| !running.task.is_finished())
            .map(|running| running.heroes.clone())
            .unwrap_or_default()
    }

    /// Stops the run going now, if any, with the processes it started.
    pub async fn stop(&self, app: &AppState) {
        let running = self.running.lock().await.take();
        if let Some(running) = running.filter(|running| !running.task.is_finished()) {
            let tree = match running.pid {
                Some(pid) => kill_tree(pid).await,
                None => "unknown",
            };
            // The runner itself is killed when its task is dropped (`kill_on_drop`).
            running.task.abort();
            app.record_line(format!("SCENARIO stopped tree={tree}"));
        }
    }
}

/// Pauses the running story adventure, saves its full state and history to disk, stops the runner
/// cleanly, unbinds the party and returns the table to the lobby with `DayEnd::Paused`.
pub(crate) async fn pause_save(
    app: &Arc<AppState>,
    scenario: &Scenario,
) -> Result<super::saves::SavedAdventure, SeatError> {
    let heroes = scenario.running_heroes().await;
    let active_id = app.seats().active_save_id().unwrap_or_else(|| {
        super::saves::new_save_id(df_table::ports::Clock::now_ms(&crate::observe::WallClock))
    });
    let runner_state = app.seats().runner_state().unwrap_or_default();
    let save = super::saves::capture_live(app, active_id, heroes, runner_state, true).await?;
    let stopped = scenario.running.lock().await.take();
    let party = match stopped {
        Some(running) if !running.task.is_finished() => {
            let tree = match running.pid {
                Some(pid) => kill_tree(pid).await,
                None => "unknown",
            };
            running.task.abort();
            app.record_line_and_echo(format!("SCENARIO paused save={} tree={tree}", save.id));
            running.party
        }
        _ => Vec::new(),
    };
    app.seats().set_active_save_id(None);
    app.seats().set_runner_state(None);
    if !party.is_empty() {
        scenario.set_ended(Some(Ended {
            end: DayEnd::Paused,
            cause: None,
            party: party
                .iter()
                .map(|(seat, persona)| (*seat, Some(persona.clone())))
                .collect(),
        }));
        for (seat, persona) in &party {
            unbind(app, *seat, persona).await;
            let _ = app.seats().talk().drop_talk(*seat);
        }
        clear_paused_screen(app).await;
        if let Some((first, _)) = party.first() {
            back_to_lobby(app, *first).await;
        }
    }
    Ok(save)
}

/// Clears live-story chrome (story mark, clue tray, inventory, turn/updating title, party strip)
/// when pausing back to the lobby.
async fn clear_paused_screen(app: &AppState) {
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![
            df_playground::scene::SceneChange::ClearStory {},
            df_playground::scene::SceneChange::ClearClues {},
            df_playground::scene::SceneChange::ClearInventory {},
        ],
    )
    .await;
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![df_playground::scene::SceneChange::Screen {
            edit: df_playground::lobby::change::ScreenEdit::RoleplaySet {
                roleplay: df_playground::lobby::change::RoleplayEdit {
                    title_remove: true,
                    ..df_playground::lobby::change::RoleplayEdit::default()
                },
            },
        }],
    )
    .await;
    let _ = crate::playground::apply_scene_changes(
        app,
        vec![df_playground::scene::SceneChange::PartyClear {}],
    )
    .await;
}

/// Kills the runner's process tree (its curl and CLI children too); how it went.
#[cfg(windows)]
async fn kill_tree(pid: u32) -> &'static str {
    let killed = tokio::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    match killed {
        Ok(status) if status.success() => "killed",
        Ok(_) => "kill_refused",
        Err(_) => "kill_failed",
    }
}

/// Elsewhere only the runner is killed, when its task is dropped.
#[cfg(not(windows))]
async fn kill_tree(_pid: u32) -> &'static str {
    "runner_only"
}

/// Records that the day did not start for the seats of `party`, whose seat views say so, and
/// clears each seat's binding to the day's persona.
pub(crate) async fn not_started(app: &Arc<AppState>, party: &[(u64, Option<String>)], cause: &str) {
    let Some(first) = party.first().map(|(seat, _)| *seat) else {
        return;
    };
    app.record_line_and_echo(format!(
        "SCENARIO start_failed cause={cause} seat={first} seats={}",
        seats_text(party.iter().map(|(seat, _)| *seat))
    ));
    if let Some(scenario) = app.seats().scenario() {
        scenario.set_ended(Some(Ended {
            end: DayEnd::NotStarted,
            party: party.to_vec(),
            cause: Some(cause.to_owned()),
        }));
    }
    for (seat, persona) in party {
        if let Some(persona) = persona {
            unbind(app, *seat, persona).await;
        }
    }
    back_to_lobby(app, first).await;
}

/// A day's start cause (a closed key of this host: a look's, a party's or a file's) in the player's
/// words.
fn cause_words(cause: &str) -> &'static str {
    match cause {
        "no_portrait" => "a hero's portrait must be made before starting",
        "no_reference" => "a hero's reference sheet must be made before starting",
        "no_look" => "a hero's look is not locked in",
        "no_hero" => "a seat has no hero to play",
        "no_party" => "nobody at the table is ready to play",
        "no_bag" => "a hero's bag could not be made",
        STORY_NOT_READY => {
            "the story could not be made ready to play (its party or its people); press Start to \
             try again"
        }
        super::story_scenario::NO_STORY => "there is no story to play; pick the adventure again",
        _ => "the table could not prepare the day",
    }
}

/// The party of `launches`, each seat with the persona its hero plays the day as.
fn party_of(launches: &[HeroLaunch]) -> Vec<(u64, Option<String>)> {
    launches
        .iter()
        .map(|launch| (launch.seat, Some(persona_of(launch.hero.id))))
        .collect()
}

/// The lobby's gathering state (`df_table::lobby`), named as the engine's force takes it.
const LOBBY_GATHERING: &str = "gathering";

/// Puts the table back in the lobby, gathering with nobody ready, once a seat's day ended: the
/// scene's machine stops and the lobby takes the focus (`engine force` with `clear_scene`; the
/// seats stay seated), so the players can change hero, get ready and start another day without a
/// host restart. Creation opens for the next start as the lobby gathers again. One `SCENARIO
/// lobby seat= result=gathering|already|<error>` line.
async fn back_to_lobby(app: &Arc<AppState>, seat: u64) {
    let result = async {
        let engine = app.engine()?;
        let view = super::table::quiet_view(engine, seat).await?;
        if super::table::is_gathering(&view) {
            return Ok(false);
        }
        engine
            .force(ForceRequest {
                machine: df_table::lobby::MACHINE_ID.to_owned(),
                state: LOBBY_GATHERING.to_owned(),
                payload: None,
                clear_scene: true,
            })
            .await?;
        Ok::<_, SeatError>(true)
    }
    .await;
    let reopened = matches!(result, Ok(true));
    let result = match &result {
        Ok(true) => "gathering",
        Ok(false) => "already",
        Err(error) => error.key(),
    };
    app.record_line_and_echo(format!("SCENARIO lobby seat={seat} result={result}"));
    // The lobby opens again: release any creation start claim so players can edit or re-ready,
    // and issue a new room code for phones still to come.
    if reopened {
        let _ = crate::creation::release_start(app).await;
        app.seats().renew_code();
        super::room::open_lobby(app).await;
    }
}

/// Clears `seat`'s binding to the day's `persona`: Start binds it again.
async fn unbind(app: &AppState, seat: u64, persona: &str) {
    let unbound = async {
        let mut open = app.seats().open().await?;
        let bound = open
            .books()
            .record_at(seat)
            .is_some_and(|record| record.persona.as_deref() == Some(persona));
        if bound {
            open.books().bind_persona(seat, None)?;
            open.save(Book::Seats).await?;
        }
        Ok::<_, SeatError>(bound)
    }
    .await;
    match unbound {
        Ok(true) => app.record_line(format!("SCENARIO unbound seat={seat} persona={persona}")),
        Ok(false) => {}
        Err(error) => app.record_line(format!(
            "SCENARIO unbind_failed seat={seat} persona={persona} cause={}",
            error.key()
        )),
    }
}

/// At a host start the table is back in the lobby and no day runs: every seat bound to its
/// hero's day persona is unbound.
pub(crate) async fn clear_bindings(app: &AppState) {
    let bound: Vec<(u64, String)> = match app.seats().open().await {
        Ok(mut open) => open
            .books()
            .records()
            .iter()
            .filter_map(|record| {
                let persona = persona_of(record.hero?);
                (record.persona.as_deref() == Some(persona.as_str()))
                    .then_some((record.seat, persona))
            })
            .collect(),
        Err(error) => {
            app.record_line(format!("SCENARIO unbind_failed cause={}", error.key()));
            return;
        }
    };
    for (seat, persona) in bound {
        unbind(app, seat, &persona).await;
    }
}

/// The runner's exit status when the hero's setup failed (`roam_prepare_hero`): the day did not
/// start.
pub const PREPARE_FAILED_STATUS: i32 = 3;

/// The start cause of a story day whose runner could not make it ready
/// ([`PREPARE_FAILED_STATUS`]): every seat of the party is told in words (`start_problem`).
const STORY_NOT_READY: &str = "story_not_ready";
/// The start cause of a free-roam day whose runner could not make it ready.
const DAY_NOT_READY: &str = "day_not_ready";

/// What the runner needs of the hero: whose seat and who they are.
pub(crate) struct HeroLaunch {
    pub(crate) seat: u64,
    pub(crate) hero: HeroRecord,
}

impl HeroLaunch {
    /// The launch of `record`'s hero, when it chose one that the library holds.
    pub(crate) fn of(record: &SeatRecord, hero: Option<&HeroRecord>) -> Option<Self> {
        Some(Self {
            seat: record.seat,
            hero: hero?.clone(),
        })
    }
}

/// A short key of the hero's locked look (its words and its sheet): the runner keys what it makes
/// once and reuses (the opening plate) to it, so a hero locked again in a new look opens on it.
pub(super) fn look_key(sheet: &str, look: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{sheet}\n{look}").as_bytes());
    df_playground::seat::wire::hex_digits(&digest[..4])
}

/// What the runner is told of the hero's looks: the reference sheet the pictures of `persona`
/// follow (the look studio's one reference lookup, which answers the hero's pack sheet for the
/// seat bound to it) and the locked design in words. Every hero MUST have both a portrait and a
/// reference sheet on disk before a game starts (`no_portrait` / `no_reference` otherwise).
async fn hero_looks(
    app: &AppState,
    persona: &str,
    hero: &HeroRecord,
) -> Result<(String, String), &'static str> {
    let media = crate::media_library::media_directory(app.playground().files());
    let portrait = hero
        .portrait
        .as_deref()
        .or_else(|| hero.pack.headshot.picture())
        .or_else(|| hero.pack.portrait.picture())
        .map(str::to_owned);
    let Some(portrait) = portrait else {
        return Err("no_portrait");
    };
    let sheet = LookStudio::reference_of(app, persona)
        .await
        .map_err(|error| error.key())?
        .or_else(|| hero.pack.sheet.picture().map(str::to_owned))
        .ok_or("no_reference")?;
    let (portrait_ok, sheet_ok) = {
        let portrait_path = media.join(&portrait);
        let sheet_path = media.join(&sheet);
        crate::blocking::run_blocking(
            move || Ok((portrait_path.is_file(), sheet_path.is_file())),
            "no_reference",
        )
        .await?
    };
    if !portrait_ok {
        return Err("no_portrait");
    }
    if !sheet_ok {
        return Err("no_reference");
    }
    let look = LookStudio::locked_look(app, hero)
        .await
        .map_err(|error| error.key())?
        .unwrap_or_else(|| format!("{}, a {} {}", hero.name, hero.species, hero.class));
    Ok((sheet, look))
}

/// Copies the runner beside its logs (bash reads a script as it goes, so an edit mid-run would
/// garble the one being run) and opens the log. Blocking.
fn prepare(stamp: u128) -> std::io::Result<(PathBuf, std::fs::File, PathBuf)> {
    let directory = Path::new(SCENARIO_DIRECTORY);
    std::fs::create_dir_all(directory)?;
    let runner = directory.join("runner.sh");
    std::fs::copy(RUNNER, &runner)?;
    let log_path = directory.join(format!("play-{stamp}.log"));
    let log = std::fs::File::create(&log_path)?;
    Ok((runner, log, log_path))
}

/// Gives hero `hero` its bag for the day, a fresh journey (`planning/town-to-tomb.md` part C):
/// its starting kit and coins through creation's one hand-out, given again (which empties the bag
/// first, through the inventory's one reset). Starting twice gives the same bag. One `SCENARIO kit
/// hero= given|waits` line (`waits` with its reason); `Err` with the cause key `no_bag` when either
/// step fails.
pub(crate) async fn kit_for_day(app: &Arc<AppState>, hero: u64) -> Result<(), &'static str> {
    use crate::creation::KitOutcome;
    let given = crate::creation::give_kit_again(app, hero)
        .await
        .map_err(|error| {
            app.record_line(format!(
                "SCENARIO kit hero={hero} failed=kit cause={}",
                error.key()
            ));
            "no_bag"
        })?;
    app.record_line(match given {
        KitOutcome::Given | KitOutcome::AlreadyGiven => format!("SCENARIO kit hero={hero} given"),
        KitOutcome::Waits(reason) => {
            // Waiting is not success: a day never starts on a hero with no bag.
            app.record_line(format!("SCENARIO kit hero={hero} waits reason={reason}"));
            return Err("no_bag");
        }
    });
    apply_hero_carry_over(app, hero).await;
    Ok(())
}

/// Applies any saved cross-campaign carried gold and items from `HeroRecord::carry_over` into
/// `hero`'s live `WorldBook` inventory at the start of a new adventure.
pub(crate) async fn apply_hero_carry_over(app: &Arc<AppState>, hero: u64) {
    let carry_over = {
        let Ok(mut open) = app.seats().open().await else {
            return;
        };
        open.books()
            .hero(hero)
            .map(|record| record.carry_over.clone())
            .unwrap_or_default()
    };
    if carry_over.is_empty() {
        return;
    }
    let owner = persona_of(hero);
    let gp = carry_over.gold_cp / 100;
    let cp = carry_over.gold_cp % 100;
    if gp > 0 {
        let _ = crate::world::inventory::gain_starting_coins(
            app,
            &owner,
            df_rules::coins::Denomination::Gp,
            gp,
            "carried from a prior adventure",
        )
        .await;
    }
    if cp > 0 {
        let _ = crate::world::inventory::gain_starting_coins(
            app,
            &owner,
            df_rules::coins::Denomination::Cp,
            cp,
            "carried from a prior adventure",
        )
        .await;
    }
    let mut granted_items = 0_usize;
    for item in &carry_over.items {
        if item.qty == 0 || item.item_id.trim().is_empty() {
            continue;
        }
        if crate::world::inventory::receive(
            app,
            &owner,
            &item.item_id,
            u64::from(item.qty),
            "carried from a prior adventure",
        )
        .await
        .is_ok()
        {
            granted_items += 1;
        }
    }
    app.record_line(format!(
        "SCENARIO carry_over hero={hero} gold_cp={} xp={} items={granted_items}",
        carry_over.gold_cp, carry_over.xp
    ));
}

/// Snapshots a hero's live `WorldBook` inventory into a `HeroCarryOver` at run completion.
pub(crate) fn snapshot_carry_over(app: &Arc<AppState>, persona: &str) -> HeroCarryOver {
    let world = app.world_book().snapshot();
    let Some(inventory) = world.inventories.get(persona) else {
        return HeroCarryOver::default();
    };
    let mut gold_cp = 0_u64;
    let mut items = Vec::new();
    for entry in &inventory.items {
        if entry.count == 0 {
            continue;
        }
        if let Some(coin) = entry.coin {
            let unit_cp = match coin {
                df_rules::coins::Denomination::Cp => 1,
                df_rules::coins::Denomination::Sp => 10,
                df_rules::coins::Denomination::Ep => 50,
                df_rules::coins::Denomination::Gp => 100,
                df_rules::coins::Denomination::Pp => 1_000,
            };
            gold_cp = gold_cp.saturating_add(entry.count.saturating_mul(unit_cp));
        } else if items.len() < super::passport::MAX_CARRIED_ITEMS {
            items.push(CarriedItem {
                item_id: entry.id.clone(),
                name: entry.name.clone(),
                qty: u32::try_from(entry.count).unwrap_or(u32::MAX),
            });
        }
    }
    HeroCarryOver {
        gold_cp,
        xp: 0,
        items,
    }
}

/// What the runner is told of one hero of the party: who they are and their looks.
struct Prepared {
    launch: HeroLaunch,
    persona: String,
    sheet: String,
    look: String,
}

impl Prepared {
    /// The variables of this hero, numbered by its seat: `DF_RUN_HERO_<seat>_*`.
    fn numbered(&self) -> Vec<(String, String)> {
        let hero = &self.launch.hero;
        let prefix = format!("DF_RUN_HERO_{}", self.launch.seat);
        let chronicle_text = hero
            .chronicle
            .iter()
            .map(|entry| format!("{}: {}", entry.title, entry.summary))
            .collect::<Vec<_>>()
            .join(" | ");
        let fears_text = hero.fears_and_scars.join("; ");
        [
            ("ID", hero.id.to_string()),
            ("NAME", hero.name.clone()),
            ("SPECIES", hero.species.clone()),
            ("CLASS", hero.class.clone()),
            ("SHEET", self.sheet.clone()),
            ("LOOK", self.look.clone()),
            ("LOOK_KEY", look_key(&self.sheet, &self.look)),
            ("PERSONA", self.persona.clone()),
            ("CHRONICLE", chronicle_text),
            ("FEARS", fears_text),
        ]
        .into_iter()
        .map(|(name, value)| (format!("{prefix}_{name}"), value))
        .collect()
    }
}

/// Starts the day for the party of `launches` (in seat order), unless a run is going already:
/// on the table's beats for free roam, on the stored story's (`story_scenario`) for a story.
pub(crate) async fn launch(
    app: &Arc<AppState>,
    scenario: &Scenario,
    launches: Vec<HeroLaunch>,
    adventure: AdventureMode,
) -> bool {
    let mut running = scenario.running.lock().await;
    if running
        .as_ref()
        .is_some_and(|running| !running.task.is_finished())
    {
        app.record_line("SCENARIO already_running".to_owned());
        return true;
    }
    scenario.set_ended(None);
    scenario.clear_pending_chronicles();
    let party = party_of(&launches);
    let mut prepared = Vec::with_capacity(launches.len());
    for mut launch in launches {
        let persona = persona_of(launch.hero.id);
        if let Some(look) = app.look() {
            if let Err(error) = look.ensure_reference_pack(app, launch.hero.id).await {
                app.record_line_and_echo(format!(
                    "SCENARIO hero_reference_failed hero={} cause={}",
                    launch.hero.id,
                    error.key()
                ));
            } else if let Ok(mut open) = app.seats().open().await
                && let Some(updated) = open.books().hero(launch.hero.id).cloned()
            {
                launch.hero = updated;
            }
        }
        match hero_looks(app, &persona, &launch.hero).await {
            Ok((sheet, look)) => prepared.push(Prepared {
                launch,
                persona,
                sheet,
                look,
            }),
            Err(cause) => {
                not_started(app, &party, cause).await;
                return false;
            }
        }
    }
    let resuming = matches!(adventure, AdventureMode::Resume(_));
    if !resuming {
        // A fresh Start is a fresh journey: the scenario's quests start unoffered, and each hero
        // carries its starting kit and coins alone before the runner reads its bag.
        crate::world::clear_quests(app).await;
        for hero in &prepared {
            if let Err(cause) = kit_for_day(app, hero.launch.hero.id).await {
                not_started(app, &party, cause).await;
                return false;
            }
        }
    }
    let Some(first) = prepared.first() else {
        return false;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let mut resume_file: Option<PathBuf> = None;
    let mut save_id_for_run: Option<String> = None;
    let beats = match &adventure {
        AdventureMode::FreeRoam => {
            app.seats().set_active_save_id(None);
            app.seats().set_runner_state(None);
            scenario.beats.clone()
        }
        AdventureMode::Story => {
            let new_id = super::saves::new_save_id(u64::try_from(stamp).unwrap_or(0));
            app.seats().set_active_save_id(Some(new_id.clone()));
            app.seats().set_runner_state(None);
            save_id_for_run = Some(new_id);
            let heroes = prepared
                .iter()
                .map(|hero| super::story_scenario::StoryHero {
                    persona: hero.persona.clone(),
                    name: hero.launch.hero.name.clone(),
                    look_key: look_key(&hero.sheet, &hero.look),
                })
                .collect();
            match super::story_scenario::write(app, heroes, stamp).await {
                Ok(beats) => beats,
                Err(cause) => {
                    not_started(app, &party, cause).await;
                    return false;
                }
            }
        }
        AdventureMode::Resume(save_id) => {
            let dir = super::saves::saves_directory(app);
            let lookup = save_id.clone();
            let loaded = crate::blocking::run_blocking(
                move || super::saves::read_save(&dir, &lookup),
                SeatError::Storage {
                    cause: IoCause::Other,
                },
            )
            .await;
            let mut save = match loaded {
                Ok(save) => save,
                Err(_) => {
                    not_started(app, &party, super::story_scenario::NO_STORY).await;
                    return false;
                }
            };
            let players: Vec<(String, String)> = prepared
                .iter()
                .map(|hero| (hero.persona.clone(), hero.launch.hero.name.clone()))
                .collect();
            let removed = match crate::persona::story::replace_story_players(
                &mut save.story,
                &players,
                |id| hero_of_persona(id).is_some(),
            ) {
                Ok(removed) => removed,
                Err(_) => {
                    not_started(app, &party, super::story_scenario::NO_STORY).await;
                    return false;
                }
            };
            if !removed.is_empty() {
                if let Some(after) = &save.runner.after
                    && removed.contains(after)
                {
                    save.runner.after = None;
                }
                for ids in save.runner.place_presence.values_mut() {
                    ids.retain(|id| !removed.contains(id));
                }
                app.record_line(format!(
                    "SCENARIO story_resume_players_replaced count={} ids={}",
                    removed.len(),
                    removed.join(",")
                ));
            }
            let seats: Vec<u64> = prepared.iter().map(|hero| hero.launch.seat).collect();
            if super::saves::restore_live(app, &save, &seats)
                .await
                .is_err()
            {
                not_started(app, &party, super::story_scenario::NO_STORY).await;
                return false;
            }
            // Any hero joining a resumed adventure without an inventory in the saved world
            // receives its starting kit now so bag, shop, and kit-sheet lookups work cleanly.
            for hero in &prepared {
                if !save.world.inventories.contains_key(&hero.persona)
                    && let Err(cause) = kit_for_day(app, hero.launch.hero.id).await
                {
                    not_started(app, &party, cause).await;
                    return false;
                }
            }
            app.seats().set_active_save_id(Some(save.id.clone()));
            app.seats().set_runner_state(Some(save.runner.clone()));
            save_id_for_run = Some(save.id.clone());
            let heroes = prepared
                .iter()
                .map(|hero| super::story_scenario::StoryHero {
                    persona: hero.persona.clone(),
                    name: hero.launch.hero.name.clone(),
                    look_key: look_key(&hero.sheet, &hero.look),
                })
                .collect();
            match super::story_scenario::write_resume(app, &save, heroes, stamp).await {
                Ok((beats, resume_json)) => {
                    resume_file = Some(resume_json);
                    beats
                }
                Err(cause) => {
                    not_started(app, &party, cause).await;
                    return false;
                }
            }
        }
    };
    let files =
        crate::blocking::run_blocking(move || prepare(stamp), std::io::ErrorKind::Other.into())
            .await;
    let (runner, log, log_path) = match files {
        Ok(files) => files,
        Err(error) => {
            let cause = IoCause::from_kind(error.kind()).key();
            not_started(app, &party, cause).await;
            return false;
        }
    };
    if is_non_dev_scenario_profile(
        crate::environment::text("DF_ENV").as_deref(),
        crate::environment::text("DF_PROFILE").as_deref(),
    ) {
        app.record_line_and_echo("SCENARIO refused reason=non_dev_profile".to_owned());
        not_started(app, &party, "non_dev_profile").await;
        return false;
    }
    let token = new_run_token();
    let mut command = tokio::process::Command::new(&scenario.shell);
    command
        .env_clear()
        .envs(filtered_scenario_env(std::env::vars_os()))
        .arg(&runner)
        .arg(&beats)
        .env(super::key::RUN_TOKEN_VARIABLE, &token)
        .env("DF_HOST_PID", std::process::id().to_string())
        .env("DF_RUN_PLAYER", first.launch.seat.to_string())
        .env("DF_RUN_ROAM", &first.persona)
        .env("DF_RUN_HERO_ID", first.launch.hero.id.to_string())
        .env("DF_RUN_HERO_NAME", &first.launch.hero.name)
        .env("DF_RUN_HERO_SPECIES", &first.launch.hero.species)
        .env("DF_RUN_HERO_CLASS", &first.launch.hero.class)
        .env("DF_RUN_HERO_SHEET", &first.sheet)
        .env("DF_RUN_HERO_LOOK", &first.look)
        .env("DF_RUN_HERO_LOOK_KEY", look_key(&first.sheet, &first.look))
        .env(
            "DF_RUN_PLAYERS",
            seats_text(party.iter().map(|(seat, _)| *seat)),
        )
        .envs(prepared.iter().flat_map(Prepared::numbered))
        .env("DF_TABLE_PORT", scenario.port.to_string())
        .env(
            "FRAMES_LOG",
            Path::new(SCENARIO_DIRECTORY).join(format!("frames-{stamp}.log")),
        )
        .env_remove("DF_RUN_TTS")
        .env_remove("DF_RUN_MUSIC")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Ok(root) = std::env::current_dir() {
        command.env("DF_RUN_ROOT", root);
    }
    if let Ok(exe) = std::env::current_exe() {
        command.env("DF_TABLE_EXE", exe);
    }
    if let Some(save_id) = &save_id_for_run {
        command.env("DF_RUN_SAVE_ID", save_id);
    } else {
        command.env_remove("DF_RUN_SAVE_ID");
    }
    if let Some(resume) = &resume_file {
        command.env("DF_RUN_RESUME", resume);
    } else {
        command.env_remove("DF_RUN_RESUME");
    }
    let started = log.try_clone().and_then(|errors| {
        command.stdout(log).stderr(errors);
        command.spawn()
    });
    let mut child = match started {
        Ok(child) => child,
        Err(error) => {
            let cause = IoCause::from_kind(error.kind()).key();
            not_started(app, &party, cause).await;
            return false;
        }
    };
    let pid = child.id();
    app.record_line_and_echo(format!(
        "SCENARIO started seat={} seats={} hero={} persona={} adventure={} beats={} token={} \
         log={}",
        first.launch.seat,
        seats_text(party.iter().map(|(seat, _)| *seat)),
        first.launch.hero.id,
        first.persona,
        adventure.key(),
        beats.display(),
        token_prefix(&token),
        log_path.display()
    ));
    let watcher = Arc::clone(app);
    let played: Vec<(u64, String)> = prepared
        .iter()
        .map(|hero| (hero.launch.seat, hero.persona.clone()))
        .collect();
    let saved_heroes: Vec<super::saves::SavedHero> = prepared
        .iter()
        .map(|hero| super::saves::SavedHero {
            hero_id: hero.launch.hero.id,
            persona: hero.persona.clone(),
            name: hero.launch.hero.name.clone(),
            species: hero.launch.hero.species.clone(),
            class: hero.launch.hero.class.clone(),
            look_key: look_key(&hero.sheet, &hero.look),
            portrait: hero.launch.hero.portrait.clone(),
            reference_sheet: (!hero.sheet.is_empty()).then(|| hero.sheet.clone()),
            vitals: None,
            backstory: hero.launch.hero.backstory.clone(),
            base_backstory: hero.launch.hero.base_backstory.clone(),
            base_picks: hero.launch.hero.base_picks.clone(),
            hero_revision: hero.launch.hero.revision,
        })
        .collect();
    let ending = played.clone();
    let task = tokio::spawn(async move {
        // The child is killed when this task is aborted (`kill_on_drop`).
        let status = child.wait().await;
        let end = match status.as_ref().map(std::process::ExitStatus::code) {
            Ok(Some(0)) => DayEnd::Finished,
            Ok(Some(PREPARE_FAILED_STATUS)) => DayEnd::NotStarted,
            _ => DayEnd::Failed,
        };
        let status = status.map_or_else(
            |_| "unknown".to_owned(),
            |status| {
                status
                    .code()
                    .map_or_else(|| "killed".to_owned(), |code| code.to_string())
            },
        );
        let Some(first) = ending.first().map(|(seat, _)| *seat) else {
            return;
        };
        watcher.record_line_and_echo(format!(
            "SCENARIO ended status={status} seat={first} seats={}",
            seats_text(ending.iter().map(|(seat, _)| *seat))
        ));
        if end == DayEnd::Finished {
            // Snapshot per-seat end-of-run chronicle & loot offers before unbinding so each
            // player can choose "Keep in my backstory" or "It never happened".
            if let Some(scenario) = watcher.seats().scenario() {
                let story_file = crate::persona::story::story_path(&watcher);
                let (adv_id, adv_title, clues_found) =
                    match crate::persona::story::read_story(&story_file) {
                        Ok(story) => (
                            story.title.to_ascii_lowercase().replace(' ', "-"),
                            story.title.clone(),
                            story.findings.seen.len(),
                        ),
                        Err(_) => ("adventure".to_owned(), "Tonight's adventure".to_owned(), 0),
                    };
                for (seat, persona) in &ending {
                    if let Some(hero_id) = hero_of_persona(persona) {
                        let earned_carry_over = snapshot_carry_over(&watcher, persona);
                        let summary = if clues_found > 0 {
                            format!(
                                "Completed {adv_title}, uncovering {clues_found} key clues \
                                 along the way."
                            )
                        } else {
                            format!("Completed {adv_title} and lived to tell the tale.")
                        };
                        scenario.set_pending_chronicle(
                            *seat,
                            PendingChronicleOffer {
                                hero_id,
                                adventure_id: adv_id.clone(),
                                title: adv_title.clone(),
                                summary,
                                earned_carry_over,
                                fears_and_scars: Vec::new(),
                            },
                        );
                    }
                }
            }
            // A finished story removes its in-progress save so Continue lists only unfinished runs.
            if let Some(save_id) = watcher.seats().active_save_id() {
                let dir = super::saves::saves_directory(&watcher);
                let _ = crate::blocking::run_blocking(
                    move || super::saves::delete_save(&dir, &save_id),
                    SeatError::Storage {
                        cause: IoCause::Other,
                    },
                )
                .await;
            }
            watcher.seats().set_active_save_id(None);
            watcher.seats().set_runner_state(None);
        }
        if let Some(scenario) = watcher.seats().scenario() {
            // A day that did not start says why on every seat of the party, in words.
            let cause = (end == DayEnd::NotStarted).then(|| match adventure {
                AdventureMode::Story | AdventureMode::Resume(_) => STORY_NOT_READY.to_owned(),
                AdventureMode::FreeRoam => DAY_NOT_READY.to_owned(),
            });
            if let Some(cause) = &cause {
                watcher.record_line_and_echo(format!(
                    "SCENARIO start_failed cause={cause} seat={first} seats={}",
                    seats_text(ending.iter().map(|(seat, _)| *seat))
                ));
            }
            scenario.set_ended(Some(Ended {
                end,
                cause,
                party: ending
                    .iter()
                    .map(|(seat, persona)| (*seat, Some(persona.clone())))
                    .collect(),
            }));
        }
        for (seat, persona) in &ending {
            unbind(&watcher, *seat, persona).await;
            // Talk the day never took is dropped with it, and the phone is told by its view.
            let dropped = watcher.seats().talk().drop_talk(*seat);
            if dropped > 0 {
                watcher.record_line(format!("SCENARIO talk_dropped seat={seat} count={dropped}"));
            }
        }
        back_to_lobby(&watcher, first).await;
    });
    *running = Some(Running {
        task,
        pid,
        party: played,
        heroes: saved_heroes,
        token,
    });
    true
}

#[cfg(all(test, feature = "dev-surfaces"))]
mod hero_reference_tests {
    use super::hero_looks;
    use crate::seat::book::{HeroOwner, HeroRecord};
    use crate::test_support::{STARTER_FILES, start};

    #[tokio::test]
    async fn a_hero_without_portrait_and_reference_is_refused_before_start() {
        let running = start(&STARTER_FILES).await;
        let mut hero = HeroRecord {
            id: 9,
            owner: HeroOwner::Friend { profile: 1 },
            name: "Pip".to_owned(),
            species: "elf".to_owned(),
            class: "wizard".to_owned(),
            portrait: None,
            pack: Default::default(),
            locked: true,
            look: None,
            legacy_sheet: None,
            legacy_ready: None,
            last_played_ms: None,
            account_id: None,
            chronicle: Vec::new(),
            carry_over: Default::default(),
            fears_and_scars: Vec::new(),
            backstory: Default::default(),
            base_backstory: Default::default(),
            base_picks: Default::default(),
            revision: 0,
        };
        let err = hero_looks(&running.state, "hero-9", &hero)
            .await
            .expect_err("a hero without a portrait cannot start");
        assert_eq!(err, "no_portrait");

        hero.portrait = Some("portrait-9.png".to_owned());
        let err = hero_looks(&running.state, "hero-9", &hero)
            .await
            .expect_err("a hero without a reference sheet cannot start");
        assert_eq!(err, "no_reference");
    }
}

#[cfg(test)]
mod env_isolation_tests {
    use super::{filtered_scenario_env, is_non_dev_scenario_profile};

    #[test]
    fn scenario_env_allowlist_strips_host_secrets_and_preserves_minimal_shell_vars() {
        let parent = vec![
            ("PATH", "/usr/bin"),
            ("HOME", "/home/dev"),
            ("USERPROFILE", r"C:\Users\dev"),
            ("SystemRoot", r"C:\Windows"),
            ("MSYS2_ARG_CONV_EXCL", "*"),
            ("STRIPE_SECRET_KEY", "sk_live_secret"),
            ("OPENAI_API_KEY", "sk-secret"),
            ("DATABASE_URL", "postgres://user:pass@localhost/db"),
            ("DF_BATTLE_SEAT_SECRET", "battle-hmac-secret"),
            ("DF_ELEVENLABS_API_KEY", "xi-secret"),
        ];
        let kept: Vec<String> = filtered_scenario_env(parent)
            .into_iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for allowed in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "SystemRoot",
            "MSYS2_ARG_CONV_EXCL",
        ] {
            assert!(
                kept.iter().any(|k| k == allowed),
                "expected {allowed} to remain in scenario env"
            );
        }
        for secret in [
            "STRIPE_SECRET_KEY",
            "OPENAI_API_KEY",
            "DATABASE_URL",
            "DF_BATTLE_SEAT_SECRET",
            "DF_ELEVENLABS_API_KEY",
        ] {
            assert!(
                !kept.iter().any(|k| k == secret),
                "secret {secret} must be stripped from scenario child env"
            );
        }
    }

    #[test]
    fn scenario_blocks_production_and_staging_profiles() {
        assert!(is_non_dev_scenario_profile(Some("production"), None));
        assert!(is_non_dev_scenario_profile(Some("staging"), None));
        assert!(is_non_dev_scenario_profile(None, Some("production")));
        assert!(is_non_dev_scenario_profile(None, Some("staging")));
        #[cfg(feature = "dev-surfaces")]
        {
            assert!(!is_non_dev_scenario_profile(None, None));
            assert!(!is_non_dev_scenario_profile(Some("development"), None));
            assert!(!is_non_dev_scenario_profile(None, Some("dev")));
        }
        #[cfg(not(feature = "dev-surfaces"))]
        {
            assert!(is_non_dev_scenario_profile(None, None));
            assert!(is_non_dev_scenario_profile(Some("development"), None));
        }
    }
}
