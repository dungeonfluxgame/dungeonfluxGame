//! The battle runtime's handle. The Lua VM and the ECS world live on one owner thread (the VM is
//! not `Send`); each method sends a call there and blocks until it is answered, so an async host
//! calls them from a blocking task. Between calls the thread reloads saved files.
use std::{
    fmt,
    path::PathBuf,
    sync::Arc,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError},
    thread::JoinHandle,
    time::Instant,
};

use serde_json::json;

use crate::{
    battle::Battle,
    checkpoint::BattleCheckpoint,
    grid::BattleGrid,
    limits::{COMMAND_QUEUE_CAPACITY, RELOAD_POLL},
    motion::BattleMotions,
    snapshot::{BattleSnapshot, CONFIG_RESOURCE, PARTY_RESOURCE},
    sync::{HeroBattleState, extract_hero_states},
    trace::{DiceRoll, TickTrace},
};

/// What a battle runs on.
pub struct BattleConfig {
    /// The battle assets folder (`assets/battle/`), holding `rules/`, `data/`, `scripts/` and
    /// `scenes/`.
    pub assets_root: PathBuf,
    /// Seeds `host.roll` and `host.request_draw`: the same seed gives the same fight.
    pub seed: u64,
    pub grid: Arc<dyn BattleGrid>,
    /// Written to the `battle.config` resource with the seed.
    pub level_id: String,
    pub scene_id: String,
    /// The encounter preset the scripts build the monsters from (`battle.config.preset`); `None`
    /// leaves the script's own default.
    pub preset: Option<String>,
    /// The game's hero sheets as the table host writes them, put unchanged into the `battle.party`
    /// resource (a list) before `turns.start` and again after every reset. Empty for a battle
    /// without the game's heroes.
    pub party: Vec<serde_json::Value>,
}

/// Why a battle call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BattleError {
    /// `assets_root` is not a directory.
    InvalidAssetsRoot { path: PathBuf },
    /// The owner thread or the Lua VM could not be created.
    Start { message: String },
    /// A script raised an error; Lua's message starts with the file and line.
    Script { message: String },
    /// `step` ticked this many times and the active combatant never changed.
    TurnDidNotEnd { ticks: u32 },
    /// Too many calls are waiting for the owner thread.
    Busy,
    /// The owner thread has stopped.
    Stopped,
    /// A checkpoint could not be restored; the battle is as it was.
    Checkpoint { message: String },
}

impl fmt::Display for BattleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BattleError::InvalidAssetsRoot { path } => {
                write!(
                    formatter,
                    "the battle assets root {} is not a directory",
                    path.display()
                )
            }
            BattleError::Start { message } => {
                write!(formatter, "the battle runtime could not start: {message}")
            }
            BattleError::Script { message } => {
                write!(formatter, "a battle script failed: {message}")
            }
            BattleError::TurnDidNotEnd { ticks } => {
                write!(formatter, "the turn did not end after {ticks} ticks")
            }
            BattleError::Busy => write!(formatter, "the battle runtime is busy"),
            BattleError::Stopped => write!(formatter, "the battle runtime has stopped"),
            BattleError::Checkpoint { message } => {
                write!(formatter, "the checkpoint could not be restored: {message}")
            }
        }
    }
}

impl std::error::Error for BattleError {}

type Reply<T> = Sender<T>;

enum Command {
    Tick(Reply<Result<(), BattleError>>),
    Step(Reply<Result<(), BattleError>>),
    Reset(Reply<Result<(), BattleError>>),
    Snapshot(Reply<BattleSnapshot>),
    TracedTick(Vec<DiceRoll>, Reply<TickTrace>),
    Checkpoint(Reply<BattleCheckpoint>),
    Restore(Box<BattleCheckpoint>, Reply<Result<(), BattleError>>),
    Resource(String, Reply<Option<serde_json::Value>>),
    SetResource(String, serde_json::Value, Reply<()>),
    ScriptRevision(Reply<String>),
    Query(
        String,
        serde_json::Value,
        Reply<Result<serde_json::Value, BattleError>>,
    ),
    AddCombatant(
        serde_json::Value,
        String,
        Reply<Result<serde_json::Value, BattleError>>,
    ),
    RemoveCombatant(String, Reply<Result<serde_json::Value, BattleError>>),
    SyncHeroStates(Vec<HeroBattleState>, Reply<Result<usize, BattleError>>),
}

impl Command {
    /// Whether the command runs the scripts or names their revision, so it must see every file
    /// saved before it. A read (a snapshot, a resource, a checkpoint) sees saves within one
    /// [`RELOAD_POLL`]: looking at every watched file costs about a millisecond (measured
    /// 2026-12-08), and the TV and each phone read several times a second.
    fn sees_every_save(&self) -> bool {
        match self {
            Command::Tick(_)
            | Command::Step(_)
            | Command::Reset(_)
            | Command::TracedTick(..)
            | Command::Restore(..)
            | Command::SetResource(..)
            | Command::ScriptRevision(_)
            | Command::Query(..)
            | Command::AddCombatant(..)
            | Command::RemoveCombatant(..)
            | Command::SyncHeroStates(..) => true,
            Command::Snapshot(_) | Command::Checkpoint(_) | Command::Resource(..) => false,
        }
    }
}

/// A running battle: its ECS world, its Lua scripts and their live reload.
pub struct BattleRuntime {
    commands: Option<SyncSender<Command>>,
    owner: Option<JoinHandle<()>>,
}

impl BattleRuntime {
    /// Loads `scripts/turns.lua` and `scripts/encounter.lua` and starts the battle. A script that
    /// fails does not stop the runtime: its error is in the snapshot and the next tick tries again.
    /// The battle has no motion database: `host.motion.play` answers `nil, "no_database"`.
    pub fn new(config: BattleConfig) -> Result<Self, BattleError> {
        Self::start(config, None)
    }

    /// [`BattleRuntime::new`] with the motion database and weapons data `host.motion` answers
    /// from, so the scripts' motion cues reach the feed.
    pub fn with_motions(config: BattleConfig, motions: BattleMotions) -> Result<Self, BattleError> {
        Self::start(config, Some(motions))
    }

    fn start(config: BattleConfig, motions: Option<BattleMotions>) -> Result<Self, BattleError> {
        if !config.assets_root.is_dir() {
            return Err(BattleError::InvalidAssetsRoot {
                path: config.assets_root,
            });
        }
        let (commands, receiver) = mpsc::sync_channel(COMMAND_QUEUE_CAPACITY);
        let (started, started_receiver) = mpsc::channel();
        let owner = std::thread::Builder::new()
            .name("df-battle-script".to_owned())
            .spawn(move || run_owner(config, motions, receiver, started))
            .map_err(|error| BattleError::Start {
                message: error.to_string(),
            })?;
        let runtime = Self {
            commands: Some(commands),
            owner: Some(owner),
        };
        started_receiver
            .recv()
            .map_err(|_| BattleError::Stopped)??;
        Ok(runtime)
    }

    /// One `turns.tick()`: what the paced loop calls. Nothing once `battle.state.phase` is "ended".
    pub fn tick(&self) -> Result<(), BattleError> {
        self.ask(Command::Tick)?
    }

    /// Ticks until the active combatant changes or the battle ends: one whole turn.
    pub fn step(&self) -> Result<(), BattleError> {
        self.ask(Command::Step)?
    }

    /// Starts the same encounter again from an empty world with the seed's dice.
    pub fn reset(&self) -> Result<(), BattleError> {
        self.ask(Command::Reset)?
    }

    pub fn snapshot(&self) -> Result<BattleSnapshot, BattleError> {
        self.ask(Command::Snapshot)
    }

    /// One `turns.tick()` traced for a replay: its dice, `tactics.choose` decisions and events.
    /// `recorded` dice are handed out in order while each asks for the same dice as the script
    /// does (a re-simulation); empty for live play. A script error is in the trace; `Err` is only
    /// a runtime that cannot answer.
    pub fn traced_tick(&self, recorded: Vec<DiceRoll>) -> Result<TickTrace, BattleError> {
        self.ask(|reply| Command::TracedTick(recorded, reply))
    }

    /// The battle's whole state now, to come back to with [`BattleRuntime::restore`].
    pub fn checkpoint(&self) -> Result<BattleCheckpoint, BattleError> {
        self.ask(Command::Checkpoint)
    }

    /// Puts the battle back to `checkpoint` (from this runtime or another one on the same
    /// scripts). Loaded modules and live reload carry on.
    pub fn restore(&self, checkpoint: &BattleCheckpoint) -> Result<(), BattleError> {
        let checkpoint = Box::new(checkpoint.clone());
        self.ask(|reply| Command::Restore(checkpoint, reply))?
    }

    /// The ECS resource `name` as the scripts last wrote it, or `None` when it is not set.
    pub fn resource(&self, name: &str) -> Result<Option<serde_json::Value>, BattleError> {
        let name = name.to_owned();
        self.ask(|reply| Command::Resource(name, reply))
    }

    /// Writes the ECS resource `name` between ticks: input the scripts read on their next tick (a
    /// phone's choice, `scripts/hand.lua`). A replay must record it to play the same ticks again.
    pub fn set_resource(&self, name: &str, value: serde_json::Value) -> Result<(), BattleError> {
        let name = name.to_owned();
        self.ask(|reply| Command::SetResource(name, value, reply))
    }

    /// The revision of the battle scripts and data the runtime runs: an FNV-1a 64 hash of every
    /// watched `.lua` and `.json` file's path and bytes, in path order, as 16 hex digits. Two roots
    /// with the same files have the same revision; a replay records it to tell when the scripts
    /// changed since. Worked out again only after a saved file is noticed.
    pub fn script_revision(&self) -> Result<String, BattleError> {
        self.ask(Command::ScriptRevision)
    }

    /// The rules' answer to a question about the battle as it stands (`rules.query(name, args)`
    /// in `rules/init.lua`, for example `inspect` `{col, row}` or `words` `{name, payload}`).
    /// It changes nothing; a script error is `BattleError::Script`.
    pub fn query(
        &self,
        name: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, BattleError> {
        let name = name.to_owned();
        self.ask(|reply| Command::Query(name, args, reply))?
    }

    /// Spawns a combatant into the running battle (`rules.add_combatant`).
    pub fn add_combatant(
        &self,
        entry: serde_json::Value,
        side: &str,
    ) -> Result<serde_json::Value, BattleError> {
        let side = side.to_owned();
        self.ask(|reply| Command::AddCombatant(entry, side, reply))?
    }

    /// Removes a combatant from the running battle (`rules.remove_combatant`).
    pub fn remove_combatant(&self, id: &str) -> Result<serde_json::Value, BattleError> {
        let id = id.to_owned();
        self.ask(|reply| Command::RemoveCombatant(id, reply))?
    }

    /// Synchronizes tabletop hero states (HP, temporary HP, spell slots, Pact Magic slots,
    /// ammunition, Exhaustion level, active Concentration, and costly material components) into
    /// the live battle ECS world. Returns the number of matching hero entities updated.
    pub fn sync_hero_states(&self, states: &[HeroBattleState]) -> Result<usize, BattleError> {
        let owned = states.to_vec();
        self.ask(|reply| Command::SyncHeroStates(owned, reply))?
    }

    /// Extracts current [`HeroBattleState`] records for every non-token hero combatant in the
    /// battle snapshot.
    pub fn extract_hero_states(&self) -> Result<Vec<HeroBattleState>, BattleError> {
        let snap = self.snapshot()?;
        Ok(extract_hero_states(&snap))
    }

    fn ask<T>(&self, command: impl FnOnce(Reply<T>) -> Command) -> Result<T, BattleError> {
        let commands = self.commands.as_ref().ok_or(BattleError::Stopped)?;
        let (reply, answer) = mpsc::channel();
        commands
            .try_send(command(reply))
            .map_err(|error| match error {
                TrySendError::Full(_) => BattleError::Busy,
                TrySendError::Disconnected(_) => BattleError::Stopped,
            })?;
        answer.recv().map_err(|_| BattleError::Stopped)
    }
}

impl Drop for BattleRuntime {
    fn drop(&mut self) {
        // Closing the queue ends the owner's loop.
        self.commands = None;
        if let Some(owner) = self.owner.take() {
            // A panicked owner has nothing left to stop.
            let _ = owner.join();
        }
    }
}

fn run_owner(
    config: BattleConfig,
    motions: Option<BattleMotions>,
    commands: Receiver<Command>,
    started: Sender<Result<(), BattleError>>,
) {
    let mut battle_config = json!({
        "seed": config.seed,
        "level_id": config.level_id,
        "scene_id": config.scene_id,
    });
    if let Some(preset) = &config.preset {
        battle_config["preset"] = json!(preset);
    }
    let reset_resources = vec![
        (CONFIG_RESOURCE, battle_config),
        (PARTY_RESOURCE, serde_json::Value::Array(config.party)),
    ];
    let mut battle = match Battle::new(
        &config.assets_root,
        config.seed,
        config.grid,
        reset_resources,
        motions,
    ) {
        Ok(battle) => battle,
        Err(error) => {
            // The caller is waiting in `new`; if it went away there is no one to tell.
            let _ = started.send(Err(error));
            return;
        }
    };
    if started.send(Ok(())).is_err() {
        return;
    }
    let mut looked = Instant::now();
    loop {
        let command = match commands.recv_timeout(RELOAD_POLL) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => {
                battle.apply_saved_files();
                looked = Instant::now();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if command.sees_every_save() || looked.elapsed() >= RELOAD_POLL {
            battle.apply_saved_files();
            looked = Instant::now();
        }
        match command {
            Command::Tick(reply) => answer(&reply, battle.tick()),
            Command::Step(reply) => answer(&reply, battle.step()),
            Command::Reset(reply) => answer(&reply, battle.reset()),
            Command::Snapshot(reply) => answer(&reply, battle.snapshot()),
            Command::TracedTick(recorded, reply) => answer(&reply, battle.traced_tick(recorded)),
            Command::Checkpoint(reply) => answer(&reply, battle.checkpoint()),
            Command::Restore(checkpoint, reply) => answer(&reply, battle.restore(&checkpoint)),
            Command::Resource(name, reply) => answer(&reply, battle.resource(&name)),
            Command::SetResource(name, value, reply) => {
                battle.set_resource(&name, value);
                answer(&reply, ());
            }
            Command::ScriptRevision(reply) => answer(&reply, battle.script_revision()),
            Command::Query(name, args, reply) => answer(&reply, battle.query(&name, &args)),
            Command::AddCombatant(entry, side, reply) => {
                answer(&reply, battle.add_combatant(&entry, &side));
            }
            Command::RemoveCombatant(id, reply) => {
                answer(&reply, battle.remove_combatant(&id));
            }
            Command::SyncHeroStates(states, reply) => {
                answer(&reply, battle.sync_hero_states(&states));
            }
        }
    }
}

fn answer<T>(reply: &Reply<T>, value: T) {
    // A caller that stopped waiting no longer needs the answer.
    let _ = reply.send(value);
}
