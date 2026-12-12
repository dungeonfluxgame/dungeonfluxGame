//! The hand routes over the real `scripts/hand.lua` and a small turn loop: a claimed hero waits
//! with its options in words, plays one by its id, refuses a stale or unknown id, holds the paced
//! battle while it waits, and a replay of the hand-played battle re-simulates without divergence.
//! While the battle holds its opening a phone sees the turn order and every input waits.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use df_battle_hand::wire::{
    ActRequest, HandError, HandPhase, HandReply, HandView, HeroRequest, OptionGroupKind, OptionId,
};
use df_battlefield::intro::{INTRO_END_PART, INTRO_RECIPE};
use df_battlefield::timeline::TimelineView;
use df_battlefield::wire::{VfxLogEntry, VfxLogReport, VfxPhase};

use crate::catalog::LevelCatalog;
use crate::catalog_tests::catalog_directory;
use crate::hand::seats::{HeroSeats, OpenSeats, SeatCheck};
use crate::routes::{BattleHost, BattleSettings};
use crate::routes_tests::request;
use crate::serve::dev_server_router;

pub(crate) const LEVEL: &str = "aaaaaaaa";
pub(crate) const HAND: &str = include_str!("../../../assets/battle/scripts/hand.lua");
const ENCOUNTER: &str = "return {}";
/// A hero and a goblin. The hero is offered a step east, a sword cut, a surrender that ends the
/// battle and the end of its turn; the goblin only ends its turn. A choice comes from
/// `scripts/hand.lua`, else the turn ends.
const TURNS: &str = r#"local turns = {}
local function entity_of(id)
    for _, entity in ipairs(ecs.query({ "Combatant" })) do
        if ecs.get(entity, "Combatant").id == id then return entity end
    end
end
function turns.start()
    local specs = { { "hero", "Hero", "heroes", 0 }, { "goblin", "Goblin", "enemies", 4 } }
    for _, spec in ipairs(specs) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec[1], name = spec[2], side = spec[3],
            kind = "fighter",
            level = 3, size = "medium", player = spec[3] == "heroes" })
        ecs.set(entity, "Position", { col = spec[4], row = 0 })
        ecs.set(entity, "Health", { hp = 9, max = 9, temp = 0 })
        ecs.set(entity, "Stats", { ac = 16, speed = 30 })
        ecs.set(entity, "Derived", { ac = 16, bloodied = false })
        ecs.set(entity, "Resources",
            { action = 1, bonus_action = 1, reaction = 1, movement_ft = 30 })
    end
    ecs.set_resource("battle.turn",
        { round = 1, order = { "hero", "goblin" }, index = 1, active = "hero", acting = "hero" })
    ecs.set_resource("battle.state", { phase = "running" })
end
local function offers(id)
    if id ~= "hero" then return { { kind = "end_turn" } } end
    local at = ecs.get(entity_of("hero"), "Position")
    return {
        { kind = "move", col = at.col + 1, row = 0, cost = 5,
            path = { { col = at.col + 1, row = 0 } } },
        { kind = "attack", weapon = "sword", name = "Sword", target = "goblin", distance = 5 },
        { kind = "surrender" },
        { kind = "end_turn" },
    }
end
function turns.tick()
    local hand = require("hand")
    local turn = ecs.get_resource("battle.turn")
    local id = turn.active
    local legal = offers(id)
    if hand.hold(id, legal) then return "waiting" end
    local action = hand.take(id, legal) or { kind = "end_turn" }
    if action.kind == "move" then
        local entity = entity_of(id)
        local at = ecs.get(entity, "Position")
        ecs.set(entity, "Position", { col = action.col, row = action.row })
        host.event("move",
            { who = id, from = at, to = { col = action.col, row = action.row }, cost_ft = 5 })
    elseif action.kind == "attack" then
        host.event("attack_roll",
            { attacker = id, target = action.target, name = action.name, hit = true })
    elseif action.kind == "surrender" then
        ecs.set_resource("battle.state", { phase = "ended", winner = "enemies" })
    else
        turn.active = id == "hero" and "goblin" or "hero"
        if turn.active == "hero" then turn.round = turn.round + 1 end
        turn.acting = turn.active
        ecs.set_resource("battle.turn", turn)
    end
    return "running"
end
return turns"#;

fn write(directory: &Path, file: &str, text: &str) {
    let path = directory.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("written");
}

/// A host whose paced ticks run every `tick`.
async fn serve(tick: Duration) -> (std::net::SocketAddr, [tempfile::TempDir; 3]) {
    serve_seated(tick, Arc::new(OpenSeats)).await
}

/// A host whose paced ticks run every `tick` and whose phones are checked by `seats`.
async fn serve_seated(
    tick: Duration,
    seats: Arc<dyn HeroSeats>,
) -> (std::net::SocketAddr, [tempfile::TempDir; 3]) {
    serve_scripted(tick, seats, TURNS).await
}

/// A host whose battle runs the turn script `turns`.
pub(crate) async fn serve_scripted(
    tick: Duration,
    seats: Arc<dyn HeroSeats>,
    turns: &str,
) -> (std::net::SocketAddr, [tempfile::TempDir; 3]) {
    let levels = catalog_directory();
    let package = tempfile::tempdir().expect("temporary folder");
    write(package.path(), "hand.html", "<!doctype html>hand");
    let assets = tempfile::tempdir().expect("temporary folder");
    write(assets.path(), "scripts/encounter.lua", ENCOUNTER);
    write(assets.path(), "scripts/turns.lua", turns);
    write(assets.path(), "scripts/hand.lua", HAND);
    let catalog = LevelCatalog::load(levels.path()).expect("a catalog");
    let settings = BattleSettings {
        assets_directory: assets.path().to_owned(),
        seed: 1,
        tick,
        preset: None,
        party: None,
        replays_directory: package.path().join("replays"),
    };
    let host = BattleHost::new(
        catalog,
        settings,
        package.path().to_owned(),
        Vec::new(),
        seats,
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { axum::serve(listener, dev_server_router(Arc::new(host))).await });
    (address, [levels, package, assets])
}

/// No paced ticks during a test: only the phone's requests move the battle.
pub(crate) const STILL: Duration = Duration::from_secs(3600);

pub(crate) async fn post_json(
    address: std::net::SocketAddr,
    path: &str,
    body: &str,
) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.expect("connected");
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.expect("sent");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.expect("read");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("a header end");
    let status = String::from_utf8_lossy(&response[9..12])
        .parse()
        .expect("a status");
    (status, response[split + 4..].to_vec())
}

pub(crate) async fn view(address: std::net::SocketAddr) -> HandView {
    let (status, _, body) = request(address, "GET", "/battle/hand/aaaaaaaa?hero=hero").await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).expect("a hand view")
}

pub(crate) async fn claim(address: std::net::SocketAddr) -> HandView {
    let body = serde_json::to_string(&HeroRequest {
        hero: "hero".to_owned(),
        client_request_id: None,
    })
    .expect("json");
    let (status, reply) = post_json(address, "/battle/hand/aaaaaaaa/claim", &body).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&reply));
    match serde_json::from_slice(&reply).expect("a reply") {
        HandReply::Done { view } => *view,
        rejected => panic!("claim refused: {rejected:?}"),
    }
}

pub(crate) async fn act(address: std::net::SocketAddr, option: OptionId) -> (u16, HandReply) {
    let body = serde_json::to_string(&ActRequest {
        hero: "hero".to_owned(),
        option,
        client_request_id: None,
    })
    .expect("json");
    let (status, reply) = post_json(address, "/battle/hand/aaaaaaaa/act", &body).await;
    (status, serde_json::from_slice(&reply).expect("a reply"))
}

/// The id of the offered option labelled `label` in `group`.
pub(crate) fn option(view: &HandView, group: OptionGroupKind, label: &str) -> OptionId {
    let offer = view
        .sheet
        .as_ref()
        .and_then(|sheet| sheet.offer.as_ref())
        .expect("an offer");
    offer
        .groups
        .iter()
        .filter(|candidate| candidate.kind == group)
        .flat_map(|candidate| &candidate.options)
        .find(|candidate| candidate.label == label)
        .map(|candidate| candidate.id)
        .unwrap_or_else(|| panic!("no {label} in {offer:?}"))
}

fn step_east(view: &HandView) -> OptionId {
    let offer = view.sheet.as_ref().and_then(|sheet| sheet.offer.as_ref());
    let map = offer.and_then(|offer| offer.map.as_ref()).expect("a map");
    assert_eq!(map.steps.len(), 1);
    map.steps[0].option
}

#[tokio::test]
async fn the_view_lists_the_heroes_and_an_unclaimed_hero_has_no_offer() {
    let (address, _folders) = serve(STILL).await;
    let view = view(address).await;
    assert_eq!(view.heroes.len(), 1);
    assert_eq!(view.heroes[0].summary, "Fighter 3");
    let sheet = view.sheet.expect("the hero's sheet");
    assert!(!sheet.controlled);
    assert_eq!(sheet.armor_class, Some(16));
    assert_eq!(sheet.offer, None);
}

#[tokio::test]
async fn a_claimed_hero_on_its_turn_is_offered_its_options_in_words() {
    let (address, _folders) = serve(STILL).await;
    let view = claim(address).await;
    let sheet = view.sheet.as_ref().expect("a sheet");
    assert!(sheet.controlled);
    option(&view, OptionGroupKind::Attack, "Sword at Goblin");
    option(&view, OptionGroupKind::Turn, "End turn");
    let map = sheet
        .offer
        .as_ref()
        .and_then(|offer| offer.map.as_ref())
        .expect("a map");
    assert_eq!((map.steps[0].col, map.steps[0].row), (1, 0));
    assert!(
        map.figures
            .iter()
            .any(|figure| figure.is_self && figure.col == 0)
    );
}

#[tokio::test]
async fn a_played_move_moves_the_hero_and_offers_again_with_a_new_stamp() {
    let (address, _folders) = serve(STILL).await;
    let before = claim(address).await;
    let moved = step_east(&before);
    let (status, reply) = act(address, moved).await;
    assert_eq!(status, 200);
    let HandReply::Done { view: after } = reply else {
        panic!("refused: {reply:?}");
    };
    let map = after
        .sheet
        .as_ref()
        .and_then(|sheet| sheet.offer.as_ref())
        .and_then(|offer| offer.map.as_ref())
        .expect("a new offer");
    assert!(
        map.figures
            .iter()
            .any(|figure| figure.is_self && figure.col == 1)
    );
    assert!(step_east(&after).stamp > moved.stamp);
}

#[tokio::test]
async fn a_stale_option_is_refused_and_the_hero_still_waits() {
    let (address, _folders) = serve(STILL).await;
    let first = claim(address).await;
    let moved = step_east(&first);
    act(address, moved).await;
    let (status, reply) = act(address, moved).await;
    assert_eq!(status, 409);
    assert!(matches!(
        reply,
        HandReply::Rejected {
            error: HandError::Stale,
            ..
        }
    ));
    let now = view(address).await;
    assert!(now.sheet.and_then(|sheet| sheet.offer).is_some());
}

#[tokio::test]
async fn an_option_outside_the_offer_is_refused() {
    let (address, _folders) = serve(STILL).await;
    let view = claim(address).await;
    let real = step_east(&view);
    let (status, reply) = act(
        address,
        OptionId {
            stamp: real.stamp,
            index: 99,
        },
    )
    .await;
    assert_eq!(status, 409);
    assert!(matches!(
        reply,
        HandReply::Rejected {
            error: HandError::UnknownOption,
            ..
        }
    ));
}

#[tokio::test]
async fn a_choice_for_an_unclaimed_hero_is_refused() {
    let (address, _folders) = serve(STILL).await;
    let (status, reply) = act(address, OptionId { stamp: 1, index: 1 }).await;
    assert_eq!(status, 409);
    assert!(matches!(
        reply,
        HandReply::Rejected {
            error: HandError::NotClaimed,
            ..
        }
    ));
}

/// A table's seats where no phone plays any hero.
struct NoSeats;

impl HeroSeats for NoSeats {
    fn check<'a>(&'a self, _: &'a HeaderMap, _: &'a str, _: &'a str) -> SeatCheck<'a> {
        Box::pin(std::future::ready(Err(HandError::NotYourHero)))
    }
}

#[tokio::test]
async fn a_phone_whose_seat_does_not_play_the_hero_is_refused_before_the_battle() {
    let (address, _folders) = serve_seated(STILL, Arc::new(NoSeats)).await;
    let body = serde_json::to_string(&HeroRequest {
        hero: "hero".to_owned(),
        client_request_id: None,
    })
    .expect("json");
    let (status, reply) = post_json(address, "/battle/hand/aaaaaaaa/claim", &body).await;
    assert_eq!(status, 403);
    assert!(matches!(
        serde_json::from_slice(&reply).expect("a reply"),
        HandReply::Rejected {
            error: HandError::NotYourHero,
            ..
        }
    ));
    let (status, _, _) = request(address, "GET", "/battle/hand/aaaaaaaa?hero=hero").await;
    assert_eq!(status, 403, "its view is refused too");
    let (status, _, _) = request(address, "GET", "/battle/hand/aaaaaaaa").await;
    assert_eq!(
        status, 403,
        "unauthenticated hand view without ?hero is also refused"
    );
}

#[tokio::test]
async fn a_dev_step_does_not_move_a_battle_waiting_for_a_phone() {
    let (address, _folders) = serve(STILL).await;
    claim(address).await;
    let timeline =
        |body: Vec<u8>| -> TimelineView { serde_json::from_slice(&body).expect("a timeline") };
    let (_, _, before) = request(address, "GET", "/battle/timeline/aaaaaaaa").await;
    let (status, _, _) = request(address, "POST", "/dev/battle/step?level=aaaaaaaa").await;
    assert_eq!(status, 200);
    let (_, _, after) = request(address, "GET", "/battle/timeline/aaaaaaaa").await;
    assert_eq!(timeline(after).end, timeline(before).end);
}

#[tokio::test]
async fn a_hand_played_battle_replays_back_and_forth_without_divergence() {
    let (address, _folders) = serve(STILL).await;
    let first = claim(address).await;
    act(address, step_east(&first)).await;
    let second = view(address).await;
    act(
        address,
        option(&second, OptionGroupKind::Attack, "Sword at Goblin"),
    )
    .await;
    let third = view(address).await;
    act(address, option(&third, OptionGroupKind::Turn, "End turn")).await;
    for seek in ["step=0", "end=true", "steps=-2", "end=true"] {
        let (status, _, body) = request(
            address,
            "POST",
            &format!("/dev/battle/timeline/seek?level={LEVEL}&{seek}"),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let timeline: TimelineView = serde_json::from_slice(&body).expect("a timeline");
        assert_eq!(timeline.divergence, None, "diverged on {seek}");
    }
    let replayed = view(address).await;
    let map = replayed
        .sheet
        .and_then(|sheet| sheet.offer)
        .and_then(|offer| offer.map);
    assert_eq!(map, None, "the goblin's turn shows, not an offer");
}

#[tokio::test]
async fn after_the_battle_ends_choices_are_refused_and_the_hero_can_be_released() {
    let (address, _folders) = serve(STILL).await;
    let first = claim(address).await;
    let surrender = option(&first, OptionGroupKind::Action, "Surrender");
    act(address, surrender).await;
    let (status, reply) = act(address, surrender).await;
    assert_eq!(status, 409);
    assert!(
        matches!(
            reply,
            HandReply::Rejected {
                error: HandError::BattleOver,
                ..
            }
        ),
        "{reply:?}"
    );
    let body = serde_json::to_string(&HeroRequest {
        hero: "hero".to_owned(),
        client_request_id: None,
    })
    .expect("json");
    let (status, reply) = post_json(address, "/battle/hand/aaaaaaaa/release", &body).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&reply));
    let ended = view(address).await;
    assert_eq!(ended.phase, HandPhase::Ended);
    assert!(!ended.sheet.expect("the hero's sheet").controlled);
}

/// `TURNS` with the start events a real battle has: the battle begins and both roll initiative,
/// so the host holds its opening.
fn turns_with_opening() -> String {
    let started = r#"ecs.set_resource("battle.state", { phase = "running" })
end"#;
    let turn = r#"index = 1, active = "hero", acting = "hero" })"#;
    assert!(TURNS.contains(started) && TURNS.contains(turn));
    TURNS
        .replacen(
            turn,
            r#"index = 1, active = "hero", acting = "hero",
            initiative = { hero = { total = 17 }, goblin = { total = 8 } } })"#,
            1,
        )
        .replacen(
            started,
            r#"ecs.set_resource("battle.state", { phase = "running" })
    host.event("battle_start", { heroes = 1, foes = 1 })
    host.event("initiative", { who = "hero", faces = { 15 }, kept = 15, bonus = 2, total = 17 })
    host.event("initiative", { who = "goblin", faces = { 6 }, kept = 6, bonus = 2, total = 8 })
end"#,
            1,
        )
}

#[tokio::test]
async fn while_the_opening_plays_a_phone_sees_the_turn_order_and_waits() {
    let (address, _folders) =
        serve_scripted(STILL, Arc::new(OpenSeats), &turns_with_opening()).await;
    let opening = view(address).await;
    assert!(opening.opening);
    let order: Vec<(&str, Option<i64>)> = opening
        .turn_order
        .iter()
        .map(|entry| (entry.id.as_str(), entry.initiative))
        .collect();
    assert_eq!(order, [("hero", Some(17)), ("goblin", Some(8))]);
    assert_eq!(opening.sheet.and_then(|sheet| sheet.offer), None);

    let body = serde_json::to_string(&HeroRequest {
        hero: "hero".to_owned(),
        client_request_id: None,
    })
    .expect("json");
    let (status, reply) = post_json(address, "/battle/hand/aaaaaaaa/claim", &body).await;
    assert_eq!(status, 409, "{}", String::from_utf8_lossy(&reply));
    let reply: HandReply = serde_json::from_slice(&reply).expect("a reply");
    assert!(
        matches!(
            reply,
            HandReply::Rejected {
                error: HandError::Opening,
                ..
            }
        ),
        "{reply:?}"
    );

    // The page plays the opening to its end: the hold lets go and the phone plays.
    let (_, _, state) = request(address, "GET", "/battle/state/aaaaaaaa").await;
    let state: serde_json::Value = serde_json::from_slice(&state).expect("a battle view");
    let number = state["opening"]["number"].as_u64().expect("an opening");
    let end = VfxLogReport {
        entries: vec![VfxLogEntry {
            seq: number,
            recipe: INTRO_RECIPE.to_owned(),
            part: INTRO_END_PART.to_owned(),
            phase: VfxPhase::Start,
            at_ms: 0.0,
            duration_ms: 0.0,
            hit: None,
            play_ms: None,
        }],
    };
    let report = serde_json::to_string(&end).expect("json");
    let (status, _) = post_json(address, "/battle/vfx-log/aaaaaaaa", &report).await;
    assert_eq!(status, 204);
    let started = claim(address).await;
    assert!(!started.opening);
    assert!(started.sheet.and_then(|sheet| sheet.offer).is_some());
}

#[tokio::test]
async fn a_move_that_climbs_or_ends_in_a_fall_says_so_in_the_servers_words() {
    let step = r#"        { kind = "move", col = at.col + 1, row = 0, cost = 5,
            path = { { col = at.col + 1, row = 0 } } },"#;
    assert!(TURNS.contains(step));
    let turns = TURNS.replacen(
        step,
        r#"        { kind = "move", col = at.col + 1, row = 0, cost = 10,
            path = { { col = at.col + 1, row = 0, climb_ft = 5 } } },
        { kind = "move", col = at.col, row = 1, cost = 5, fall_ft = 10,
            path = { { col = at.col, row = 1 } } },"#,
        1,
    );
    let (address, _folders) = serve_scripted(STILL, Arc::new(OpenSeats), &turns).await;
    let offered = claim(address).await;
    let map = offered
        .sheet
        .and_then(|sheet| sheet.offer)
        .and_then(|offer| offer.map)
        .expect("a map");
    let steps: Vec<(u16, u16, u32, Option<u32>, &str)> = map
        .steps
        .iter()
        .map(|step| {
            let words = step.words.as_str();
            (step.col, step.row, step.climb_ft, step.fall_ft, words)
        })
        .collect();
    assert_eq!(
        steps,
        [
            (
                0,
                1,
                0,
                Some(10),
                "Drop here: fall 10 ft (1d6 per 10 ft, prone)"
            ),
            (1, 0, 5, None, "Move here (10 ft, climb +5)"),
        ]
    );
}

#[tokio::test]
async fn replaying_an_act_with_the_same_client_request_id_returns_cached_reply() {
    let (address, _folders) = serve(STILL).await;
    let first = claim(address).await;
    let move_opt = step_east(&first);
    let body = serde_json::to_string(&ActRequest {
        hero: "hero".to_owned(),
        option: move_opt,
        client_request_id: Some("req-mobile-blip-42".to_owned()),
    })
    .expect("json");
    let (status_1, reply_1_bytes) = post_json(address, "/battle/hand/aaaaaaaa/act", &body).await;
    assert_eq!(status_1, 200);
    let reply_1: HandReply = serde_json::from_slice(&reply_1_bytes).expect("first reply");
    assert!(matches!(reply_1, HandReply::Done { .. }));

    // Replaying the exact same client_request_id returns the exact cached Done reply instead of
    // rejecting with Stale or double-stepping.
    let (status_2, reply_2_bytes) = post_json(address, "/battle/hand/aaaaaaaa/act", &body).await;
    assert_eq!(status_2, 200);
    let reply_2: HandReply = serde_json::from_slice(&reply_2_bytes).expect("replayed reply");
    assert_eq!(reply_1, reply_2);
}
