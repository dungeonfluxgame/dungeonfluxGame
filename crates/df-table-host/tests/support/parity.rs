//! The parity harness (runner slice F0): plays a baseline's script on a fixture host, as a phone,
//! and reads back what each action came to.
//!
//! One run starts the `df-table` binary on ephemeral ports over a copy of the playground, in the
//! fixture host's record or replay mode (`fixture_host`), makes the hero of snapshot `S0` through
//! the phone's own routes (the look studio, creation, the lobby), starts the day (the host starts
//! bash on the scenario), and then releases the script's inputs one at a time, each only at the
//! barrier of its ask. Between two barriers the host's projections are read before and after, and
//! the difference is the action's row.
//!
//! Everything it calls is a route the phone or the developer API has; nothing here reads the
//! host's files while it runs. It never calls a provider: the host runs on the fixture backends.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use df_table_host::fixture_host::barrier::{Barrier, BarrierEvent};
use df_table_host::fixture_host::request::FixtureReport;
use df_table_host::fixture_host::rows::{Face, Handler, Row};
use df_table_host::fixture_host::script::{Input, Script};
use df_table_host::fixture_host::tape::TapeEntry;
use df_table_host::fixture_host::{
    DIRECTORY_VARIABLE, MODE_VARIABLE, Mode, ROLLS_FILE, SCRIPT_FILE, TAPE_FILE,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// How long the host may take to listen.
const READY_WAIT: Duration = Duration::from_secs(90);
/// How long one ask may wait for the runner to set it: bash's longest wait (a move) is ten
/// minutes.
const ASK_WAIT: Duration = Duration::from_secs(900);
/// How long the day may take to end after its last input.
const END_WAIT: Duration = Duration::from_secs(900);
/// The seat key of the one phone, 64 hex digits.
const SEAT_KEY: &str = "0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a";
/// The card thing and words of the end-the-roam question's answers (the runner's protocol).
const END_YES: (&str, &str) = ("end-roam-yes", "Yes, I am done for today.");
const END_NO: (&str, &str) = ("end-roam-no", "No, I will keep going.");
/// What the runner's one hero is called on the host.
const FRAME: &str = "medium";

/// The initial snapshot a baseline starts from: the hero's make, so every run builds the same one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    pub species: String,
    pub class: String,
    /// The creation picks, slot to option; empty until the first record fills them.
    #[serde(default)]
    pub picks: BTreeMap<String, String>,
}

/// What a run read back.
pub struct Played {
    pub rows: Vec<Row>,
    /// Every id the run made or listed, so [`df_table_host::fixture_host::rows::canonical`] can
    /// rename them.
    pub known: BTreeSet<String>,
    pub report: FixtureReport,
    /// Where the run's tape and rolls are (a record's, to be kept).
    pub fixture_directory: PathBuf,
    /// The picks creation made, when the snapshot had none.
    pub picks: BTreeMap<String, String>,
}

/// The repository root: the host runs from it, as it is started by hand.
pub fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

// ---- plain HTTP over a socket ----

/// One request to `port`, its status and its JSON body (null when it has none).
async fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<(u16, Value), String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .map_err(|error| format!("connect {port}: {error}"))?;
    let text = body.map(Value::to_string).unwrap_or_default();
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if body.is_some() {
        head.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            text.len()
        ));
    }
    head.push_str("Connection: close\r\n\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|error| format!("write: {error}"))?;
    stream
        .write_all(text.as_bytes())
        .await
        .map_err(|error| format!("write: {error}"))?;
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .await
        .map_err(|error| format!("read: {error}"))?;
    let answer = String::from_utf8_lossy(&answer).into_owned();
    let status = answer
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| format!("no status line in {answer:?}"))?;
    let body = answer
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or_default();
    Ok((status, serde_json::from_str(body).unwrap_or(Value::Null)))
}

/// The `value` of a `done` reply, or why it was not one.
fn done(path: &str, reply: (u16, Value)) -> Result<Value, String> {
    match reply.1.get("outcome").and_then(Value::as_str) {
        Some("done") => Ok(reply.1.get("value").cloned().unwrap_or(Value::Null)),
        _ => Err(format!("{path} answered {}: {}", reply.0, reply.1)),
    }
}

/// A host being driven.
struct Host {
    child: tokio::process::Child,
    dev: u16,
    players: u16,
    said: u64,
}

impl Host {
    async fn dev(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let reply = http(self.dev, method, path, &[], body).await?;
        done(path, reply)
    }

    /// A phone's call on the loopback listener (the player routes are on it too).
    async fn phone(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<Value, String> {
        let mut headers = vec![("x-df-seat-key", SEAT_KEY)];
        headers.extend_from_slice(extra);
        let reply = http(self.dev, method, path, &headers, body).await?;
        done(path, reply)
    }

    /// A seat action as the phone sends it, repeated with the same id while the table says it is
    /// too fast (the id is not consumed then).
    async fn act(&mut self, action: Value) -> Result<Value, String> {
        self.said += 1;
        let mut body = action;
        body["said"] = json!(self.said);
        for _ in 0..40 {
            let reply = http(
                self.dev,
                "POST",
                "/play/seat/action",
                &[("x-df-seat-key", SEAT_KEY)],
                Some(&body),
            )
            .await?;
            let too_fast = reply.1.pointer("/error/cause/error") == Some(&json!("too_fast"));
            if !too_fast {
                return done("/play/seat/action", reply);
            }
            let wait = reply
                .1
                .pointer("/error/cause/retry_after_ms")
                .and_then(Value::as_u64)
                .unwrap_or(500);
            tokio::time::sleep(Duration::from_millis(wait + 50)).await;
        }
        Err("the table kept saying too fast".to_owned())
    }

    async fn barriers(&self, after: u64, wait: Duration) -> Result<Vec<BarrierEvent>, String> {
        let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(0);
        let value = self
            .dev(
                "POST",
                "/dev/fixture/barriers",
                Some(&json!({"after": after, "wait_ms": wait_ms})),
            )
            .await?;
        serde_json::from_value(value["events"].clone()).map_err(|error| error.to_string())
    }

    async fn report(&self) -> Result<FixtureReport, String> {
        let value = self
            .dev("POST", "/dev/fixture/state", Some(&json!({})))
            .await?;
        serde_json::from_value(value).map_err(|error| error.to_string())
    }

    /// The audit lines the host holds after the one numbered `after`, oldest first, read a page at
    /// a time (an answer holds at most the host's own bound, and a long day has more lines than
    /// that); `after` is left at the last one read.
    async fn lines_after(&self, after: &mut u64) -> Result<Vec<String>, String> {
        let mut lines = Vec::new();
        loop {
            let path = format!("/events.json?after={after}&limit=10000");
            let (_, body) = http(self.dev, "GET", &path, &[], None).await?;
            let events = body["events"].as_array().cloned().unwrap_or_default();
            let Some(last) = events.last().and_then(|event| event["sequence"].as_u64()) else {
                return Ok(lines);
            };
            lines.extend(
                events
                    .iter()
                    .filter_map(|event| event["text"].as_str().map(str::to_owned)),
            );
            *after = last;
        }
    }

    /// Stops the host and the runner it started, whole.
    fn stop(&mut self) {
        if let Some(pid) = self.child.id() {
            #[cfg(windows)]
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .output();
            #[cfg(not(windows))]
            let _ = std::process::Command::new("kill")
                .arg(pid.to_string())
                .output();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The host binary to run: the one `DF_PARITY_HOST` names (a build kept fixed while the checkout
/// changes), else the one this test was built with.
pub fn host_executable() -> PathBuf {
    std::env::var_os("DF_PARITY_HOST").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_df-table")),
        PathBuf::from,
    )
}

/// A free loopback port.
fn free_port() -> u16 {
    let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    socket.local_addr().expect("its address").port()
}

/// Copies directory `from` to `to`, whole.
fn copy_directory(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

// ---- what the host shows ----

/// What the host shows of the world, read twice around an action.
#[derive(Debug, Clone, Default)]
struct World {
    place: String,
    /// Each thing in sight, by id, with its look as it stands.
    things: BTreeMap<String, String>,
    /// The hero's bag, by item id.
    bag: BTreeMap<String, i64>,
    /// Each line heard so far: its number and `speaker: words`.
    heard: Vec<(u64, String)>,
}

/// The value in copper of a coin item of the bag.
fn coin_value(id: &str) -> Option<i64> {
    match id {
        "platinum-piece" => Some(1_000),
        "gold-piece" => Some(100),
        "electrum-piece" => Some(50),
        "silver-piece" => Some(10),
        "copper-piece" => Some(1),
        _ => None,
    }
}

impl Host {
    async fn world(&self, hero: &str) -> Result<World, String> {
        let shown = self.dev("GET", "/dev/world", None).await?;
        let mut world = World {
            place: shown["place"].as_str().unwrap_or_default().to_owned(),
            ..World::default()
        };
        for thing in shown["facts"]["in_sight"].as_array().into_iter().flatten() {
            world.things.insert(
                thing["id"].as_str().unwrap_or_default().to_owned(),
                thing["look"].as_str().unwrap_or_default().to_owned(),
            );
        }
        let bag = self
            .dev(
                "GET",
                &format!("/dev/world/inventory/owner?owner={hero}"),
                None,
            )
            .await?;
        for item in bag["inventory"]["items"].as_array().into_iter().flatten() {
            world.bag.insert(
                item["id"].as_str().unwrap_or_default().to_owned(),
                item["count"].as_i64().unwrap_or(0),
            );
        }
        let view = self.phone("GET", "/play/seat/view", None, &[]).await?;
        for line in view["story"]["lines"].as_array().into_iter().flatten() {
            let speaker = line["speaker"].as_str().unwrap_or("narrator");
            world.heard.push((
                line["id"].as_u64().unwrap_or(0),
                format!("{speaker}: {}", line["text"].as_str().unwrap_or_default()),
            ));
        }
        Ok(world)
    }
}

/// The bag's change from `before` to `after`, items and coins apart, and the coins' value change.
fn bag_delta(before: &World, after: &World) -> (BTreeMap<String, i64>, i64) {
    let mut items = BTreeMap::new();
    let mut coins = 0;
    let ids: BTreeSet<&String> = before.bag.keys().chain(after.bag.keys()).collect();
    for id in ids {
        let change = after.bag.get(id).unwrap_or(&0) - before.bag.get(id).unwrap_or(&0);
        if change == 0 {
            continue;
        }
        match coin_value(id) {
            Some(value) => coins += change * value,
            None => {
                items.insert(id.clone(), change);
            }
        }
    }
    (items, coins)
}

// ---- the runner's own log (the handler and the sights bash shows) ----

/// The newest bash log of the day (`artifacts/tmp/scenario/play-*.log`).
fn runner_log(repository: &Path) -> String {
    let directory = repository.join("artifacts/tmp/scenario");
    let newest = std::fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("play-"))
        .max_by_key(|entry| entry.metadata().and_then(|meta| meta.modified()).ok());
    newest
        .and_then(|entry| std::fs::read_to_string(entry.path()).ok())
        .unwrap_or_default()
}

/// The handler bash dispatched turn `n` to, from its own `[intent NN] kind=<k>` line (bash has no
/// host-visible handler: it dispatches on the kind it reads), and the sights it showed on the way
/// (`[walk NN] stage k/N <sight> shown_at_ms=..`, a sight it skipped excluded).
fn runner_turn(log: &str, n: u64) -> (Handler, Vec<String>) {
    let tag = format!("[intent {n:02}] kind=");
    let handler = log
        .lines()
        .filter_map(|line| line.strip_prefix(&tag))
        .filter_map(|rest| rest.split_whitespace().next())
        .filter_map(Handler::from_key)
        .next_back()
        .unwrap_or(Handler::None);
    let walk = format!("[walk {n:02}] stage ");
    let sights = log
        .lines()
        .filter_map(|line| line.strip_prefix(&walk))
        .filter(|rest| rest.contains(" shown_at_ms="))
        .filter_map(|rest| rest.split_once(' ').map(|(_, sight)| sight))
        .filter_map(|sight| sight.split(" shown_at_ms=").next())
        .map(str::to_owned)
        .collect();
    (handler, sights)
}

// ---- the run ----

/// The environment every fixture host starts with.
fn host_environment(repository: &Path, mode: Mode, fixture: &Path) -> Vec<(String, String)> {
    let manifest = repository.join("content/srd-5.2.1/manifest.json");
    vec![
        ("DF_SRD_MANIFEST".to_owned(), manifest.display().to_string()),
        (MODE_VARIABLE.to_owned(), mode.key().to_owned()),
        (DIRECTORY_VARIABLE.to_owned(), fixture.display().to_string()),
        ("DF_TEXT_BACKEND".to_owned(), "fixture".to_owned()),
        ("DF_IMAGERY_BACKEND".to_owned(), "fixture".to_owned()),
        ("DF_SCAN_BACKEND".to_owned(), "fixture".to_owned()),
    ]
}

/// Plays the baseline of `baseline` (a directory with `script.json`, and in replay mode its tape
/// and rolls) from `snapshot` under `work`, in `mode`, and reads back its rows.
pub async fn play(
    baseline: &Path,
    snapshot: &Snapshot,
    beats: &Path,
    work: &Path,
    mode: Mode,
) -> Result<Played, String> {
    let repository = repository();
    let script: Script = serde_json::from_str(
        &std::fs::read_to_string(baseline.join(SCRIPT_FILE)).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("script: {error}"))?;
    script.check().map_err(|error| error.to_string())?;

    let _ = std::fs::remove_dir_all(work);
    let fixture = work.join("fix");
    std::fs::create_dir_all(&fixture).map_err(|error| error.to_string())?;
    let files: &[&str] = match mode {
        Mode::Record => &[SCRIPT_FILE],
        Mode::Replay => &[SCRIPT_FILE, TAPE_FILE, ROLLS_FILE],
    };
    for name in files {
        std::fs::copy(baseline.join(name), fixture.join(name))
            .map_err(|error| format!("{name}: {error}"))?;
    }
    copy_directory(
        &repository.join("assets/playground"),
        &work.join("playground"),
    )
    .map_err(|error| error.to_string())?;
    let _ = std::fs::remove_dir_all(repository.join("artifacts/tmp/scenario"));

    let (dev, players) = (free_port(), free_port());
    let log = std::fs::File::create(work.join("host.log")).map_err(|error| error.to_string())?;
    let mut command = tokio::process::Command::new(host_executable());
    command
        .current_dir(&repository)
        .args([
            "serve",
            "--port",
            &dev.to_string(),
            "--players",
            &players.to_string(),
        ])
        .arg("--playground")
        .arg(work.join("playground"))
        .arg("--package")
        .arg(repository.join("artifacts/playground/pkg"))
        .arg("--scenario")
        .arg(beats)
        .arg("--quiet")
        .envs(host_environment(&repository, mode, &fixture))
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|error| error.to_string())?)
        .stderr(log)
        .kill_on_drop(true);
    let child = command.spawn().map_err(|error| format!("spawn: {error}"))?;
    let mut host = Host {
        child,
        dev,
        players,
        said: 0,
    };
    let started = Instant::now();
    loop {
        if host.report().await.is_ok() {
            break;
        }
        if started.elapsed() > READY_WAIT {
            return Err("the host did not listen".to_owned());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    let (hero, picks) = start_day(&mut host, snapshot).await?;
    let (rows, known) = play_actions(&mut host, &script, &repository, &hero).await?;
    let report = host.report().await?;
    let _ = host.players;
    host.stop();
    Ok(Played {
        rows,
        known,
        report,
        fixture_directory: fixture,
        picks,
    })
}

/// Makes the hero of `snapshot` and starts the day; the hero's persona id and the creation picks.
async fn start_day(
    host: &mut Host,
    snapshot: &Snapshot,
) -> Result<(String, BTreeMap<String, String>), String> {
    for (view, from) in [
        ("base", "pose-medium-1.png"),
        ("sheet", "pose-medium-sheet-1.png"),
    ] {
        host.dev(
            "POST",
            "/dev/look/pose/candidates",
            Some(&json!({"frame": FRAME, "view": view, "count": 1})),
        )
        .await?;
        let chosen = json!({"frame": FRAME, "view": view, "picture": from});
        let mut tried = 0;
        while let Err(error) = host
            .dev("POST", "/dev/look/pose/choose", Some(&chosen))
            .await
        {
            tried += 1;
            if tried > 40 {
                return Err(format!("pose {view}: {error}"));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    let room = host.dev("GET", "/dev/players", None).await?;
    let code = room["room_code"].as_str().unwrap_or_default().to_owned();
    host.phone(
        "POST",
        "/play/join",
        Some(&json!({"kind": "guest", "name": snapshot.name, "code": code})),
        &[],
    )
    .await?;
    host.phone(
        "POST",
        "/play/look/start",
        Some(&json!({"name": snapshot.name, "species": snapshot.species, "class": snapshot.class})),
        &[],
    )
    .await?;
    host.phone(
        "POST",
        "/play/look/lock",
        Some(&json!({"draft": {}})),
        &[("x-df-dev-wait", "true")],
    )
    .await?;
    let surprise = host
        .phone("POST", "/play/creation/surprise", Some(&json!({})), &[])
        .await?;
    let made: BTreeMap<String, String> =
        serde_json::from_value(surprise["picks"].clone()).unwrap_or_default();
    if !snapshot.picks.is_empty() {
        let picks: Vec<Value> = snapshot
            .picks
            .iter()
            .map(|(slot, option)| json!({"slot": slot, "option": option}))
            .collect();
        host.phone(
            "POST",
            "/play/creation/choose",
            Some(&json!({"picks": picks})),
            &[],
        )
        .await?;
    }
    let submitted = host
        .phone("POST", "/play/creation/submit", Some(&json!({})), &[])
        .await?;
    let picks: BTreeMap<String, String> =
        serde_json::from_value(submitted["picks"].clone()).unwrap_or(made);
    let hello = host
        .phone("POST", "/play/hello", Some(&json!({})), &[])
        .await?;
    let hero = format!("hero-{}", hello["seat"]["hero"].as_u64().unwrap_or(1));
    host.act(json!({"action": "lobby", "step": "ready"}))
        .await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    host.act(json!({"action": "lobby", "step": "start"}))
        .await?;
    Ok((hero, picks))
}

/// The ask the runner set next, after barrier `after`: its id and the highest event number seen.
async fn next_ask(host: &Host, after: &mut u64) -> Result<(u64, Vec<BarrierEvent>), String> {
    let started = Instant::now();
    let mut seen = Vec::new();
    loop {
        let events = host.barriers(*after, Duration::from_secs(20)).await?;
        for event in events {
            *after = event.seq;
            if let Barrier::AskSet { ask, .. } = event.barrier {
                seen.push(event);
                return Ok((ask, seen));
            }
            seen.push(event);
        }
        if started.elapsed() > ASK_WAIT {
            return Err("the runner set no ask".to_owned());
        }
    }
}

/// Sends the line `input` as the phone, to `ask`.
async fn send(host: &mut Host, input: &Input, ask: u64) -> Result<(), String> {
    let body = match input {
        Input::Line { text, card } => {
            json!({"action": "answer", "ask": ask, "text": text, "thing": card})
        }
        Input::Confirm { yes } => {
            let (thing, text) = if *yes { END_YES } else { END_NO };
            json!({"action": "answer", "ask": ask, "text": text, "thing": thing})
        }
        Input::Roll {} => return Err("a roll is tapped, not sent as a line".to_owned()),
    };
    host.act(body).await.map(|_| ())
}

/// Like [`next_ask`], and meanwhile taps Roll on every roll the phone's view shows called for the
/// hero (an attack and the damage it deals are two): which rolls an action calls for is the
/// rules' to say, so the script only says the player rolls them.
async fn next_ask_tapping(
    host: &mut Host,
    after: &mut u64,
) -> Result<(u64, Vec<BarrierEvent>), String> {
    let started = Instant::now();
    let mut seen = Vec::new();
    let mut tapped = None;
    loop {
        for event in host.barriers(*after, Duration::from_millis(700)).await? {
            *after = event.seq;
            if let Barrier::AskSet { ask, .. } = event.barrier {
                seen.push(event);
                return Ok((ask, seen));
            }
            seen.push(event);
        }
        let view = host.phone("GET", "/play/seat/view", None, &[]).await?;
        if let Some(call) = view["pending_roll"]["roll_id"].as_str().map(str::to_owned)
            && tapped.as_deref() != Some(call.as_str())
        {
            host.act(json!({"action": "roll", "call": call})).await?;
            tapped = Some(call);
        }
        if started.elapsed() > ASK_WAIT {
            return Err("the runner set no ask".to_owned());
        }
    }
}
/// Plays every action of `script` and builds its rows.
async fn play_actions(
    host: &mut Host,
    script: &Script,
    repository: &Path,
    hero: &str,
) -> Result<(Vec<Row>, BTreeSet<String>), String> {
    let mut after = 0;
    let mut rows = Vec::new();
    let mut known = BTreeSet::new();
    let (mut ask, _) = next_ask(host, &mut after).await?;
    let mut before = host.world(hero).await?;
    for action in &script.actions {
        let began = Instant::now();
        host.dev("POST", "/dev/fixture/row", Some(&json!({"row": action.n})))
            .await?;
        let mut notice = None;
        let rolls = action
            .follow_ups
            .iter()
            .any(|input| matches!(input, Input::Roll {}));
        let mut inputs = vec![&action.input];
        inputs.extend(
            action
                .follow_ups
                .iter()
                .filter(|input| !matches!(input, Input::Roll {})),
        );
        // The ask the next line goes to: the turn's own first, then the one the runner sets after
        // each input that is answered by another ask.
        let mut open = Some(ask);
        for input in inputs {
            let to = match open.take() {
                Some(known) => known,
                None => {
                    let (next, events) = next_ask(host, &mut after).await?;
                    notice = notice_of(&events).or(notice);
                    next
                }
            };
            send(host, input, to).await?;
        }
        let terminal = action.n == script.actions.len() as u64;
        let events = if terminal {
            end_of_day(host, &mut after).await?
        } else {
            let (next, events) = if rolls {
                next_ask_tapping(host, &mut after).await?
            } else {
                next_ask(host, &mut after).await?
            };
            ask = next;
            events
        };
        notice = notice_of(&events).or(notice);
        let now = host.world(hero).await?;
        let log = runner_log(repository);
        let (handler, sights) = runner_turn(&log, action.n);
        let report = host.report().await?;
        let (items, coins) = bag_delta(&before, &now);
        let mut row = Row::empty(action.n, action.seat);
        row.input = match &action.input {
            Input::Line { text, .. } => text.clone(),
            Input::Confirm { yes } => (if *yes { END_YES } else { END_NO }).1.to_owned(),
            Input::Roll {} => String::new(),
        };
        row.handler = handler;
        row.place = now.place.clone();
        row.inventory_delta = items;
        row.coin_delta = coins;
        row.thing_state_delta = now
            .things
            .iter()
            .filter(|(id, look)| before.things.get(*id).is_some_and(|was| was != *look))
            .map(|(id, look)| (id.clone(), look.clone()))
            .collect();
        row.roll = report
            .faces
            .iter()
            .filter(|(at, _)| *at == action.n)
            .map(|(_, face): &(u64, Face)| *face)
            .collect();
        let known_before = before.heard.last().map_or(0, |(id, _)| *id);
        for (id, line) in &now.heard {
            if *id > known_before {
                row.speech.push(line.clone());
                row.visibility.push(vec![action.seat]);
            }
        }
        row.notice = notice;
        row.sights = sights;
        row.timing_ms = u64::try_from(began.elapsed().as_millis()).ok();
        known.extend(now.things.keys().cloned());
        known.insert(now.place.clone());
        known.insert(before.place.clone());
        known.extend(now.bag.keys().cloned());
        rows.push(row);
        before = now;
    }
    Ok((rows, known))
}

/// The word from the table a barrier list holds: the last notice.
fn notice_of(events: &[BarrierEvent]) -> Option<String> {
    events.iter().rev().find_map(|event| match &event.barrier {
        Barrier::Notice { text, .. } => Some(text.clone()),
        _ => None,
    })
}

/// Waits for the runner to end the day after the last input; the barrier events it noted.
async fn end_of_day(host: &Host, after: &mut u64) -> Result<Vec<BarrierEvent>, String> {
    let started = Instant::now();
    let mut seen = Vec::new();
    let mut read = 0;
    loop {
        seen.extend(host.barriers(*after, Duration::from_secs(2)).await?);
        if let Some(last) = seen.last() {
            *after = last.seq;
        }
        if host
            .lines_after(&mut read)
            .await?
            .iter()
            .any(|line| line.starts_with("SCENARIO ended"))
        {
            return Ok(seen);
        }
        // The last row is read whether or not bash has finished its own wind-down: what the day
        // came to is in the host's projections before the runner exits.
        if started.elapsed() > END_WAIT {
            return Ok(seen);
        }
    }
}

/// The calls a recording made, as the tape holds them: the answer of the last call of `kind` in
/// `row`, or null.
pub fn taped_answer(directory: &Path, row: u64, kind: &str) -> Value {
    std::fs::read_to_string(directory.join(TAPE_FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<TapeEntry>(line).ok())
        .rfind(|entry| entry.row == row && entry.kind == kind)
        .map_or(Value::Null, |entry| entry.answer)
}
