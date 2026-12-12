//! A phone rolls its hero's dice: over the real `scripts/hand.lua` and a small turn loop whose
//! hero attacks (a d20 and a d8) and whose goblin forces the hero's saving throw (a d20). A draw
//! for a phone-played hero holds the battle with nothing played until the phone rolls; the roll
//! plays the same faces the table's own dice would; a roll is refused during the opening; and a
//! replay of a phone-rolled battle re-simulates without divergence.
use std::sync::Arc;

use df_battle_hand::wire::{HandError, HandReply, HandView, OptionGroupKind, RollRequest};
use df_battlefield::dice_roll::RollKind;
use df_battlefield::timeline::TimelineView;
use df_battlefield::wire::BattleView;

use crate::hand::seats::OpenSeats;
use crate::hand_tests::{LEVEL, STILL, act, claim, option, post_json, serve_scripted, view};
use crate::routes_tests::request;

/// A hero and a goblin. Played by the table, the hero attacks once and ends its turn; the goblin
/// makes the hero save and passes the turn back. A phone's choice comes from `scripts/hand.lua`.
const TURNS: &str = r#"local turns = {}
function turns.start()
    local specs = { { "hero", "Hero", "heroes", 0 }, { "goblin", "Goblin", "enemies", 1 } }
    for _, spec in ipairs(specs) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec[1], name = spec[2], side = spec[3],
            kind = "fighter", level = 3, size = "medium", player = spec[3] == "heroes" })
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
local function die(kind, who, sides)
    local id = host.request_draw(kind, who, { count = 1, sides = sides })
    return host.draw_result(id)[1]
end
function turns.tick()
    local hand = require("hand")
    local turn = ecs.get_resource("battle.turn")
    local id = turn.active
    local legal = { { kind = "end_turn" } }
    if id == "hero" then
        legal = { { kind = "attack", weapon = "sword", name = "Sword", target = "goblin",
            distance = 5 }, { kind = "end_turn" } }
    end
    if hand.hold(id, legal) then return "waiting" end
    local action = hand.take(id, legal)
    if not action then
        action = (id == "hero" and not turn.attacked) and legal[1] or { kind = "end_turn" }
    end
    if action.kind == "attack" then
        local face = die("attack", id, 20)
        local cut = die("damage", id, 8)
        host.event("attack_roll", { attacker = id, target = "goblin", name = "Sword",
            faces = { face }, kept = face, bonus = 5, total = face + 5, ac = 10,
            hit = face + 5 >= 10 })
        host.event("damage", { source = id, target = "goblin", total = cut,
            parts = { { dice = "1d8", faces = { cut }, type = "slashing" } } })
        turn.attacked = true
    elseif id == "goblin" then
        local face = die("save", "hero", 20)
        host.event("saving_throw", { who = "hero", ability = "dex", dc = 12, bonus = 2,
            faces = { face }, kept = face, total = face + 2, success = face + 2 >= 12 })
        turn.active, turn.attacked, turn.round = "hero", nil, turn.round + 1
    else
        turn.active = "goblin"
    end
    turn.acting = turn.active
    ecs.set_resource("battle.turn", turn)
    return "running"
end
return turns"#;

async fn serve() -> (std::net::SocketAddr, [tempfile::TempDir; 3]) {
    serve_scripted(STILL, Arc::new(OpenSeats), TURNS).await
}

async fn battle(address: std::net::SocketAddr) -> BattleView {
    let (status, _, body) = request(address, "GET", &format!("/battle/state/{LEVEL}")).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).expect("a battle view")
}

/// The faces of the battle's rolls of `kind`, oldest first.
async fn faces(address: std::net::SocketAddr, kind: RollKind) -> Vec<u32> {
    battle(address)
        .await
        .dice_rolls
        .iter()
        .filter(|roll| roll.kind == kind)
        .flat_map(|roll| roll.dice.iter().map(|die| die.value))
        .collect()
}

async fn timeline_end(address: std::net::SocketAddr) -> u32 {
    let (_, _, body) = request(address, "GET", &format!("/battle/timeline/{LEVEL}")).await;
    let timeline: TimelineView = serde_json::from_slice(&body).expect("a timeline");
    timeline.end
}

async fn dev_step(address: std::net::SocketAddr) {
    let (status, _, body) =
        request(address, "POST", &format!("/dev/battle/step?level={LEVEL}")).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
}

async fn roll(address: std::net::SocketAddr, stamp: u64) -> (u16, HandReply) {
    let body = serde_json::to_string(&RollRequest {
        hero: "hero".to_owned(),
        stamp,
        client_request_id: None,
    })
    .expect("json");
    let (status, reply) = post_json(address, &format!("/battle/hand/{LEVEL}/roll"), &body).await;
    (status, serde_json::from_slice(&reply).expect("a reply"))
}

fn refused_with(reply: &HandReply, wanted: HandError) -> bool {
    matches!(reply, HandReply::Rejected { error, .. } if *error == wanted)
}

/// The stamp of the dice the hero is asked to roll, with its words.
fn asked(view: &HandView) -> (u64, String, String) {
    let ask = view
        .sheet
        .as_ref()
        .and_then(|sheet| sheet.roll.as_ref())
        .expect("a roll asked for");
    (ask.stamp, ask.label.clone(), ask.dice.clone())
}

/// Claims the hero and plays its sword cut: the battle waits for the phone's roll. The roll's
/// stamp and the view that offered the cut.
async fn attack_waiting_for_roll(address: std::net::SocketAddr) -> (u64, HandView) {
    let offered = claim(address).await;
    let sword = option(&offered, OptionGroupKind::Attack, "Sword at Goblin");
    let (status, reply) = act(address, sword).await;
    assert_eq!(status, 200, "{reply:?}");
    let waiting = view(address).await;
    let (stamp, label, dice) = asked(&waiting);
    assert_eq!((label.as_str(), dice.as_str()), ("Attack roll", "1d20"));
    (stamp, offered)
}

#[tokio::test]
async fn a_phone_heros_attack_waits_for_its_roll_and_draws_the_faces_the_table_would() {
    let (table, _table_folders) = serve().await;
    view(table).await;
    dev_step(table).await;
    let table_attack = faces(table, RollKind::Attack).await;
    let table_damage = faces(table, RollKind::Damage).await;
    assert_eq!((table_attack.len(), table_damage.len()), (1, 1));

    let (phone, _phone_folders) = serve().await;
    let (stamp, offered) = attack_waiting_for_roll(phone).await;
    let end = timeline_end(phone).await;
    let waiting = view(phone).await;
    let sheet = waiting.sheet.as_ref().expect("the hero's sheet");
    assert_eq!(
        sheet.offer, None,
        "nothing else is offered while the dice wait"
    );
    assert!(
        battle(phone).await.dice_rolls.is_empty(),
        "the stopped tick left no roll in the feed"
    );
    let (status, reply) = act(phone, option(&offered, OptionGroupKind::Turn, "End turn")).await;
    assert!(
        status == 409 && refused_with(&reply, HandError::RollFirst),
        "{reply:?}"
    );
    dev_step(phone).await;
    assert_eq!(
        timeline_end(phone).await,
        end,
        "the battle holds for the roll"
    );
    let (status, reply) = roll(phone, stamp + 1).await;
    assert!(
        status == 409 && refused_with(&reply, HandError::Stale),
        "{reply:?}"
    );

    let (status, reply) = roll(phone, stamp).await;
    assert_eq!(status, 200, "{reply:?}");
    assert_eq!(faces(phone, RollKind::Attack).await, table_attack);
    assert_eq!(faces(phone, RollKind::Damage).await, table_damage);
    let rolled = view(phone).await;
    let sheet = rolled.sheet.expect("the hero's sheet");
    assert_eq!(sheet.roll, None);
    let result = sheet.last_roll.expect("its roll explained");
    assert_eq!(result.headline, "Hero deals damage to Goblin");
    assert!(sheet.offer.is_some(), "the hero chooses again");
    let (status, reply) = roll(phone, stamp).await;
    assert!(
        status == 409 && refused_with(&reply, HandError::NothingToRoll),
        "{reply:?}"
    );
}

#[tokio::test]
async fn a_forced_save_on_the_enemys_turn_waits_for_the_phone_and_the_battle_replays() {
    let (address, _folders) = serve().await;
    let (stamp, _) = attack_waiting_for_roll(address).await;
    roll(address, stamp).await;
    let offered = view(address).await;
    act(address, option(&offered, OptionGroupKind::Turn, "End turn")).await;
    dev_step(address).await;
    let saving = view(address).await;
    let (stamp, label, dice) = asked(&saving);
    assert_eq!((label.as_str(), dice.as_str()), ("Saving throw", "1d20"));
    assert!(faces(address, RollKind::SavingThrow).await.is_empty());
    let end = timeline_end(address).await;
    dev_step(address).await;
    assert_eq!(timeline_end(address).await, end, "the goblin's turn holds");

    let (status, reply) = roll(address, stamp).await;
    assert_eq!(status, 200, "{reply:?}");
    assert_eq!(faces(address, RollKind::SavingThrow).await.len(), 1);
    let saved = view(address).await.sheet.expect("the hero's sheet");
    let result = saved.last_roll.expect("its save explained");
    assert_eq!(result.headline, "Hero makes a Dexterity saving throw");
    assert!(result.outcome.is_some());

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
}

#[tokio::test]
async fn a_roll_during_the_opening_is_refused() {
    let opening = TURNS.replacen(
        r#"ecs.set_resource("battle.state", { phase = "running" })
end"#,
        r#"ecs.set_resource("battle.state", { phase = "running" })
    host.event("battle_start", { heroes = 1, foes = 1 })
    host.event("initiative", { who = "hero", faces = { 15 }, kept = 15, bonus = 2, total = 17 })
end"#,
        1,
    );
    assert_ne!(opening, TURNS);
    let (address, _folders) = serve_scripted(STILL, Arc::new(OpenSeats), &opening).await;
    assert!(view(address).await.opening);
    let (status, reply) = roll(address, 1).await;
    assert!(
        status == 409 && refused_with(&reply, HandError::Opening),
        "{reply:?}"
    );
}
