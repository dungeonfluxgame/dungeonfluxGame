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

mod launch;
mod prepare;
mod process;

use std::path::PathBuf;
use std::sync::PoisonError;

use tokio::sync::Mutex;

use df_playground::seat::wire::{DayEnd, PendingChronicleOffer};

pub(crate) use self::launch::{clear_bindings, launch, not_started, pause_save};
pub(crate) use self::prepare::{HeroLaunch, kit_for_day};
use self::process::kill_tree;
pub use self::process::{SHELL_VARIABLE, ShellMissing, find_shell};
use crate::state::AppState;

/// Where a scenario's runner copy and logs go, relative to the checkout.
pub(super) const SCENARIO_DIRECTORY: &str = "artifacts/tmp/scenario";
/// What the id of a hero's day persona starts with, before the hero's number.
const HERO_PERSONA_PREFIX: &str = "hero-";
/// The runner's exit status when the hero's setup failed (`roam_prepare_hero`): the day did not
/// start.
pub const PREPARE_FAILED_STATUS: i32 = 3;
/// The start cause of a story day whose runner could not make it ready
/// ([`PREPARE_FAILED_STATUS`]): every seat of the party is told in words (`start_problem`).
const STORY_NOT_READY: &str = "story_not_ready";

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

/// The start of a run token, as a line writes it: enough to tell runs apart.
pub(crate) fn token_prefix(token: &str) -> &str {
    token.get(..8).unwrap_or(token)
}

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

#[cfg(all(test, feature = "dev-surfaces"))]
mod hero_reference_tests {
    use super::prepare::hero_looks;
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
    use super::process::{filtered_scenario_env, is_non_dev_scenario_profile};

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
