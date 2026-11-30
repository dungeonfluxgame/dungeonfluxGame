//! The scripts of the explore baselines (A17): R1 to R5 and the seeded hundred of J3, from `S0`.
//!
//! The fixture judge never reads a line, so a script says what the judge answers to each one. This
//! module builds those answers from a small world: three places the hero can go by the scenario's
//! ways (`town`, `market`, `road`), each with its things and its people, each designed the same way
//! whenever it is gone to. An action is built from what the hero meets where it stands: a look at a
//! thing of the place, a word to one of its people, a deal with one who sells. The generated files
//! are `development/parity/<id>/script.json`; `tests/parity.rs` checks they are this module's
//! output and writes them again on request.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::rows::Handler;
use super::script::{Action, Ad, Disposition, Input, Script};

/// The persona id the host gives the seat's hero (`hero-<id>`; `S0` has the first hero).
const HERO: &str = "hero-1";
/// The beats file every explore baseline plays.
pub const BEATS: &str = "development/parity/explore.beats";
/// The initial snapshot every explore baseline starts from.
pub const SNAPSHOT: &str = "S0";
/// How many scans a move makes of its pictures (its sights and the place itself): the script
/// answers each the same way.
const SCANS_PER_MOVE: usize = 6;

/// A persona the judge answers a `persona` call with.
fn persona(display_name: &str, job: &str) -> Value {
    json!({
        "display_name": display_name,
        "job": job,
        "personality": ["Curious", "Steady"],
        "motivations": ["Wants a quiet life."],
        "goals": ["Find work worth doing."],
        "needs": ["A warm meal."],
        "fears": ["Being lost on a strange road."],
        "speech_style": "Plain and friendly.",
        "backstory": "Lives here and knows the town.",
        "private_backstory": "Keeps a small worry.",
        "boundaries": ["Will not harm the innocent."],
        "secrets": [],
        "behaviors": [{"id": "calm", "description": "Keeps an easy pace.", "speech_style": ""}],
        "default_behavior": "calm",
        "triggers": [],
        "emotional_triggers": [],
        "expertise": [],
        "leaked_excerpt": "",
        "leaks_private_side": false,
        "temperament": {
            "baseline": [{"emotion": "joy", "level": 25}],
            "attention_capacity": 5, "decay_percent": 10, "distractibility": 5,
            "patience": 5, "pride": 5, "reactivity": 5, "warmth": 5
        },
        "voice": {
            "address": "friend", "deflection": "changes the subject",
            "diction": {"favored": [], "never": []},
            "idioms": [], "rhythm": "even", "samples": [], "tics": []
        },
        "voice_packs": []
    })
}

/// What the judge answers the hero's persona call with, before the first action.
fn preparation() -> BTreeMap<String, Vec<Value>> {
    BTreeMap::from([(
        "persona".to_owned(),
        vec![persona("Mara", "A traveller new to this land.")],
    )])
}

/// One person of a place who sells one ware.
struct Seller {
    /// The id of the first seller of the kind; one designed later is numbered, since a person the
    /// host already has is never made again.
    base: &'static str,
    job: &'static str,
    ware: (&'static str, &'static str, u32),
}

/// The names the people of the places are given, one for each place designed.
const NAMES: [&str; 24] = [
    "Ines", "Brann", "Maud", "Orric", "Petra", "Tobin", "Ilsa", "Wystan", "Greta", "Corwin",
    "Hild", "Anselm", "Mirela", "Dunstan", "Odile", "Piers", "Rowena", "Bartol", "Edda", "Lucan",
    "Sabra", "Tamsin", "Ulric", "Vesna",
];

impl Seller {
    /// The id of the seller of place number `made` designed in the script, from 0.
    fn id_for(&self, made: usize) -> String {
        match made {
            0 => self.base.to_owned(),
            _ => format!("{}{made}", self.base),
        }
    }

    fn name_for(&self, made: usize) -> &'static str {
        NAMES[made % NAMES.len()]
    }
}

/// Where the hero stands: a place, and which of the places designed in the script it is.
#[derive(Clone, Copy)]
struct Standing {
    place: &'static Place,
    made: usize,
}

/// The sights a move shows on the way, in order.
const SIGHTS: [(&str, &str); 2] = [
    ("first-sight", "A busy gate."),
    ("second-sight", "A lane of shuttered shops."),
];

/// A place the hero can go to by one of the scenario's ways.
struct Place {
    way: &'static str,
    name: &'static str,
    feature: &'static str,
    things: [(&'static str, &'static str); 2],
    seller: Option<Seller>,
    /// How many sights the scenario shows on the way here (`@walk <way> <n>`), and whether the way
    /// seeds the look of the town (`town=seeds`) rather than leaving it.
    sights: usize,
    seeds_town: bool,
}

const PLACES: [Place; 3] = [
    Place {
        sights: 2,
        seeds_town: true,
        way: "town",
        name: "Town Square",
        feature: "well",
        things: [
            ("well", "the stone well"),
            ("notice-board", "the notice board"),
        ],
        seller: Some(Seller {
            base: "vendor_ines",
            job: "A fruit seller",
            ware: ("apple", "Apple", 2),
        }),
    },
    Place {
        sights: 2,
        seeds_town: true,
        way: "market",
        name: "The Market",
        feature: "awning",
        things: [
            ("awning", "the striped awning"),
            ("crates", "the stacked crates"),
        ],
        seller: Some(Seller {
            base: "vendor_brann",
            job: "A rope seller",
            ware: ("rope", "Hempen rope", 100),
        }),
    },
    Place {
        sights: 1,
        seeds_town: false,
        way: "road",
        name: "The Road",
        feature: "milestone",
        things: [
            ("milestone", "the old milestone"),
            ("hedge", "the thorn hedge"),
        ],
        seller: None,
    },
];

impl Place {
    fn of_way(way: &str) -> Option<&'static Self> {
        PLACES.iter().find(|place| place.way == way)
    }

    /// The design the judge answers a move here with.
    fn design(&self, made: usize) -> Value {
        let residents: Vec<Value> = self
            .seller
            .iter()
            .map(|seller| {
                json!({
                    "id": seller.id_for(made), "display_name": seller.name_for(made),
                    "job": seller.job,
                    "look": format!("{} of the place", seller.job),
                    "depth": "middle", "side": "left", "doing": "tending the stall",
                    "wares": [{
                        "id": seller.ware.0, "name": seller.ware.1, "look": seller.ware.1,
                        "use": "consumed", "count": 10, "price_cp": seller.ware.2
                    }],
                    "coin": null
                })
            })
            .collect();
        let mut distances: Vec<Value> = self
            .things
            .iter()
            .enumerate()
            .map(|(index, (id, _))| {
                let distance = if index == 0 {
                    "within_reach"
                } else {
                    "across_the_square"
                };
                json!({"id": id, "distance": distance})
            })
            .collect();
        distances.extend(
            self.seller
                .iter()
                .map(|seller| json!({"id": seller.id_for(made), "distance": "within_reach"})),
        );
        let mut design = json!({
            "place": self.name, "mood": "busy", "feature": self.feature,
            "elements": ["cobbles", "stalls"],
            "things": self.things.iter()
                .map(|(id, name)| json!({"id": id, "name": name, "look": format!("It is {name}.")}))
                .collect::<Vec<Value>>(),
            "shown_items": [], "residents": residents,
            "placements": [{
                "character": HERO, "depth": "middle", "side": "centre", "doing": "stands here"
            }],
            "distances": distances,
            "stages": SIGHTS.iter().take(self.sights)
                .map(|(id, sight)| json!({"id": id, "sight": sight, "pose": "walking"}))
                .collect::<Vec<Value>>(),
        });
        if self.seeds_town {
            design["town_look"] = json!("A walled market town of pale stone.");
        }
        design
    }

    /// The design the judge answers a step toward the thing `target` with: the place as it was
    /// designed, nothing walked on the way, and the thing within reach.
    fn approach_design(&self, target: &str, made: usize) -> Value {
        let mut design = self.design(made);
        if let Some(object) = design.as_object_mut() {
            object.remove("stages");
            object.remove("town_look");
        }
        if let Some(distances) = design["distances"].as_array_mut() {
            for entry in distances {
                if entry["id"] == target {
                    entry["distance"] = json!("within_reach");
                }
            }
        }
        design
    }
    fn people(&self) -> usize {
        1 + usize::from(self.seller.is_some())
    }
}

/// A reading of one line: every field of a step, the ones given set.
struct Reading {
    kind: &'static str,
    target: Option<String>,
    way: Option<&'static str>,
    revisit: Option<Value>,
    words: Option<String>,
    spoken: Option<String>,
    candidates: Vec<&'static str>,
    question: Option<&'static str>,
    sets: Option<&'static str>,
}

impl Reading {
    fn of(kind: &'static str) -> Self {
        Self {
            kind,
            target: None,
            way: None,
            revisit: None,
            words: None,
            spoken: None,
            candidates: Vec::new(),
            question: None,
            sets: None,
        }
    }

    fn json(&self) -> Value {
        json!({
            "intent": self.kind, "target": self.target, "way": self.way, "revisit": self.revisit,
            "pace": null, "away": false, "affects": null, "enter": null, "depends": false,
            "reads": false, "into": false, "words": self.words, "sets": self.sets,
            "renamed": null, "pose": null, "spoken": self.spoken, "direction": null,
            "toward": null, "distance": null, "candidates": self.candidates, "addressees": [],
            "question": self.question, "continue": false, "named": null,
            "target_is_named": false, "meaningful": true, "committed": true, "noun": null,
            "named_id": null, "because": "the fixture's reading", "then": []
        })
    }
}

/// One check the judge calls for: an ability check of `skill` against a difficulty of 10.
fn check(skill: &str, ability: &str) -> Value {
    json!({
        "check_required": true, "initiator": "player", "kind": "ability_check",
        "ability": ability, "skill": skill, "dc_band": 10, "mode": "normal", "grounds": "none",
        "uses": null, "attack_mode": null, "target_creature": null,
        "reason": "uncertain_with_consequence"
    })
}

/// A weapon attack on a commoner: an attack roll with the hero's greatsword.
fn attack() -> Value {
    json!({
        "check_required": true, "initiator": "player", "kind": "attack_roll",
        "ability": "strength", "skill": null, "dc_band": null, "mode": "normal",
        "grounds": "none", "uses": "greatsword", "attack_mode": "melee",
        "target_creature": "commoner", "reason": "uncertain_with_consequence"
    })
}

/// A script under construction: the actions so far and the place the hero stands in.
struct Builder {
    id: &'static str,
    seed: u64,
    actions: Vec<Action>,
    at: Option<Standing>,
    /// The places gone to, oldest first, as the host keeps them for a way back.
    visited: Vec<Standing>,
}

impl Builder {
    fn new(id: &'static str, seed: u64) -> Self {
        Self {
            id,
            seed,
            actions: Vec::new(),
            at: None,
            visited: Vec::new(),
        }
    }

    fn push(
        &mut self,
        text: &str,
        reading: &Reading,
        handler: Handler,
        judges: BTreeMap<String, Vec<Value>>,
    ) -> &mut Action {
        let mut judges = judges;
        judges.insert("player_intent".to_owned(), vec![reading.json()]);
        self.actions.push(Action {
            n: self.actions.len() as u64 + 1,
            seat: 1,
            input: Input::Line {
                text: text.to_owned(),
                card: None,
            },
            follow_ups: Vec::new(),
            intends: handler,
            hostile: false,
            end_stub: false,
            disposition: Disposition::Compare,
            ads: Vec::new(),
            judges,
        });
        self.actions
            .last_mut()
            .unwrap_or_else(|| unreachable!("one was just pushed"))
    }

    /// Goes by `way`: the place is designed, its people painted and named.
    fn go(&mut self, text: &str, way: &'static str) {
        let place = Place::of_way(way).unwrap_or_else(|| unreachable!("a way of the scenario"));
        let mut reading = Reading::of("move");
        reading.way = Some(way);
        let mut judges = BTreeMap::new();
        let made = self.visited.len();
        judges.insert("scene_design".to_owned(), vec![place.design(made)]);
        judges.insert(
            "scan".to_owned(),
            vec![json!({"regions": place.people()}); SCANS_PER_MOVE],
        );
        if let Some(seller) = &place.seller {
            judges.insert(
                "persona".to_owned(),
                vec![persona(seller.name_for(made), seller.job)],
            );
        }
        // The sights on the way are shown or, when late, skipped by bash: AD-4 reports them.
        self.push(text, &reading, Handler::Move, judges)
            .ads
            .push(Ad::Ad4);
        let standing = Standing { place, made };
        self.at = Some(standing);
        self.visited.push(standing);
    }

    /// Walks up to the thing `index` of the place: one step, which reaches it, as the place's own
    /// design puts it across the square.
    fn walk_to(&mut self, text: &str, index: usize) {
        let at = self.at.unwrap_or(Standing {
            place: &PLACES[0],
            made: 0,
        });
        let place = at.place;
        let (id, _) = self.thing(index);
        let mut reading = Reading::of("move");
        reading.target = Some(id.to_owned());
        let mut judges = BTreeMap::new();
        judges.insert(
            "scene_design".to_owned(),
            vec![place.approach_design(id, at.made)],
        );
        judges.insert(
            "scan".to_owned(),
            vec![json!({"regions": place.people()}); SCANS_PER_MOVE],
        );
        self.push(text, &reading, Handler::Move, judges);
    }

    /// Goes back to place number `index` of those gone to: shown as it was left, nothing
    /// designed again.
    fn back(&mut self, text: &str, index: usize) {
        let mut reading = Reading::of("move");
        // The host lists the place the day opened on before the places designed in play.
        let listed = index + 1;
        reading.revisit = Some(json!({"$fact": format!("/context/visited/{listed}/id")}));
        self.push(text, &reading, Handler::Move, BTreeMap::new());
        self.at = self.visited.get(index).copied().or(self.at);
    }

    /// The id of the seller of the place the hero stands in, or none.
    fn seller_id(&self) -> String {
        self.at
            .and_then(|at| {
                at.place
                    .seller
                    .as_ref()
                    .map(|seller| seller.id_for(at.made))
            })
            .unwrap_or_default()
    }

    /// The thing `index` of the place the hero stands in.
    fn thing(&self, index: usize) -> (&'static str, &'static str) {
        self.at.map_or(("", ""), |at| {
            at.place.things[index % at.place.things.len()]
        })
    }

    fn look(&mut self, text: &str, index: usize) {
        let mut reading = Reading::of("look");
        reading.target = Some(self.thing(index).0.to_owned());
        self.push(text, &reading, Handler::Look, BTreeMap::new());
    }

    fn ask(&mut self, text: &str) {
        self.push(text, &Reading::of("ask"), Handler::Ask, BTreeMap::new());
    }

    fn clarify(&mut self, text: &str, question: &'static str) {
        let mut reading = Reading::of("clarify");
        reading.candidates = vec![self.thing(0).0, self.thing(1).0];
        reading.question = Some(question);
        self.push(text, &reading, Handler::Clarify, BTreeMap::new());
    }

    /// Words to the seller of the place; `deal` makes them a trade.
    fn say(&mut self, text: &str, deal: bool) {
        let seller = self.seller_id();
        let mut reading = Reading::of(if deal { "trade" } else { "talk" });
        reading.target = Some(seller);
        reading.spoken = Some(text.to_owned());
        let handler = if deal { Handler::Trade } else { Handler::Talk };
        self.push(text, &reading, handler, BTreeMap::new());
    }

    /// A deed on a thing of the place that the rules call a check for; the player rolls it.
    fn act(&mut self, text: &str, index: usize, skill: &str, ability: &str) {
        let mut reading = Reading::of("act");
        reading.target = Some(self.thing(index).0.to_owned());
        reading.words = Some(text.to_owned());
        let mut judges = BTreeMap::new();
        judges.insert("check".to_owned(), vec![check(skill, ability)]);
        let action = self.push(text, &reading, Handler::Act, judges);
        action.follow_ups.push(Input::Roll {});
    }

    /// A weapon attack on the seller of the place: the rules call an attack roll, the player
    /// rolls it (and the damage when it hits), and on the host it ends at the combat stub (AD-10),
    /// which the script's next step ends before any other action.
    fn strike(&mut self, text: &str) {
        let seller = self.seller_id();
        let mut reading = Reading::of("act");
        reading.target = Some(seller);
        reading.words = Some(text.to_owned());
        let mut judges = BTreeMap::new();
        judges.insert("check".to_owned(), vec![attack()]);
        let action = self.push(text, &reading, Handler::Act, judges);
        action.follow_ups.push(Input::Roll {});
        action.hostile = true;
        action.end_stub = true;
        action.disposition = Disposition::CompareThroughStub;
    }
    /// The last action: done, and yes to ending the roam.
    fn done(mut self) -> Script {
        let action = self.push(
            "I am done for today.",
            &Reading::of("done"),
            Handler::Done,
            BTreeMap::new(),
        );
        action.follow_ups.push(Input::Confirm { yes: true });
        action.disposition = Disposition::TerminalDone;
        Script {
            id: self.id.to_owned(),
            seed: self.seed,
            beats: BEATS.to_owned(),
            snapshot: SNAPSHOT.to_owned(),
            preparation: preparation(),
            actions: self.actions,
        }
    }
}

/// R1: twenty look, talk, ask, clarify and done lines, in the first town.
fn r1() -> Script {
    let mut script = Builder::new("R1", 0);
    script.go("I head into town.", "town");
    script.look("I look at the stone well.", 0);
    script.say("Good morning. How are the apples today?", false);
    script.ask("What sort of place is this?");
    script.look("I look at the notice board.", 1);
    script.clarify("I want to see that one.", "The well or the notice board?");
    script.look("The notice board.", 1);
    script.say("Is it a busy day for you?", false);
    script.ask("Is there anything dangerous about this square?");
    script.look("I look at the well again.", 0);
    script.say("Do you know a place to rest?", false);
    script.ask("Who lives around here?");
    script.say("And where does the road go?", false);
    script.look("I look over the notice board once more.", 1);
    script.clarify("Show me the other one.", "The well or the notice board?");
    script.look("The well.", 0);
    script.say("I have been on the road a long while.", false);
    script.ask("What time of day is it?");
    script.say("Have a good day.", false);
    script.done()
}

/// R2: R1's kinds, and acts, trades and rolls, hostile acts among them.
fn r2() -> Script {
    let mut script = Builder::new("R2", 0);
    script.go("I head into town.", "town");
    script.say("I will buy two apples.", true);
    script.act("I climb up on the well.", 0, "athletics", "strength");
    script.say("Good morning. Who keeps this square?", false);
    script.strike("I swing my greatsword at the fruit seller.");
    script.look("I look at the notice board.", 1);
    script.say("I would like a few more apples.", true);
    script.act(
        "I try to pry a notice off the board.",
        1,
        "sleight_of_hand",
        "dexterity",
    );
    script.go("I go on to the market.", "market");
    script.say("Show me what rope you sell.", true);
    script.strike("I draw my greatsword and cut at the rope seller.");
    script.act("I climb the stacked crates.", 1, "acrobatics", "dexterity");
    script.ask("What can I see from up here?");
    script.done()
}

/// R3: close looks, at things of three places.
fn r3() -> Script {
    let mut script = Builder::new("R3", 0);
    script.go("I head into town.", "town");
    script.look("I look closely at the stone well.", 0);
    script.look("I look closely at the notice board.", 1);
    script.go("I go on to the market.", "market");
    script.look("I look closely at the striped awning.", 0);
    script.look("I look closely at the stacked crates.", 1);
    script.go("I take the road out.", "road");
    script.look("I look closely at the old milestone.", 0);
    script.look("I look closely at the thorn hedge.", 1);
    script.done()
}

/// R5: approaches, one step up to a thing across the square, and a look at what was reached.
fn r5() -> Script {
    let mut script = Builder::new("R5", 0);
    script.go("I head into town.", "town");
    script.walk_to("I walk over to the notice board.", 1);
    script.look("I look at the notice board.", 1);
    script.say("Good morning. Have you read the notices?", false);
    script.go("I go on to the market.", "market");
    script.walk_to("I walk over to the stacked crates.", 1);
    script.look("I look at the stacked crates.", 1);
    script.ask("What can I see from here?");
    script.done()
}

/// The numbers of the seeded list: a splitmix generator, so the list is the same everywhere.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    /// A number below `bound`.
    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap_or(0)
    }
}

/// The lines each kind of action is said with: the fixture reads none of them, a person would.
const LOOKS: [&str; 3] = [
    "I look at it closely.",
    "I study it for a moment.",
    "I take a good look.",
];
const TALKS: [&str; 4] = [
    "Good day to you.",
    "Tell me about this place.",
    "Have you seen anything strange?",
    "What is the news?",
];
const DEALS: [&str; 3] = [
    "I will buy one.",
    "What would you take for two?",
    "I will take what you have.",
];
const ASKS: [&str; 3] = ["What is around me?", "Where am I?", "Is it safe here?"];
const ACTS: [(&str, &str, &str); 3] = [
    ("I climb up on it.", "athletics", "strength"),
    ("I push at it.", "athletics", "strength"),
    (
        "I try to slip something off it.",
        "sleight_of_hand",
        "dexterity",
    ),
];

/// J3: one hundred actions drawn from `seed` (#1899), a Done last (AD-8) and each hostile act
/// followed by the step that ends its stub (AD-10).
fn j3(seed: u64) -> Script {
    let mut rng = Rng(seed);
    let mut script = Builder::new("J3", seed);
    script.go("I head into town.", "town");
    while script.actions.len() < SEEDED - 1 {
        let in_company = script.at.is_some_and(|at| at.place.seller.is_some());
        match rng.below(100) {
            0..=9 => {
                let way = PLACES[rng.below(PLACES.len())].way;
                script.go(&format!("I make for the {way}."), way);
            }
            10..=17 => script.look(LOOKS[rng.below(LOOKS.len())], rng.below(2)),
            18..=37 if in_company => script.say(TALKS[rng.below(TALKS.len())], false),
            38..=49 if in_company => script.say(DEALS[rng.below(DEALS.len())], true),
            50..=59 => script.ask(ASKS[rng.below(ASKS.len())]),
            60..=66 => {
                let candidates = [script.thing(0).0, script.thing(1).0];
                if candidates[0] != candidates[1] {
                    script.clarify("I want to see that one.", "Which of the two do you mean?");
                    script.look("The first one.", 0);
                }
            }
            67..=69 if in_company => script.strike("I strike at the seller."),
            _ => {
                let (text, skill, ability) = ACTS[rng.below(ACTS.len())];
                script.act(text, rng.below(2), skill, ability);
            }
        }
    }
    script.actions.truncate(SEEDED - 1);
    script.done()
}

/// How many actions the seeded list has.
const SEEDED: usize = super::limits::SEEDED_ACTIONS;

/// The seed J3's list is generated from, once (#1899).
pub const J3_SEED: u64 = 0x4A33_0100;

/// R4: ways on, ways back to places gone to, and the things of each.
fn r4() -> Script {
    let mut script = Builder::new("R4", 0);
    script.go("I head into town.", "town");
    script.go("I go on to the market.", "market");
    script.look("I look at the striped awning.", 0);
    script.go("I take the road out.", "road");
    script.back("I go back to the market.", 1);
    script.say("Show me what rope you sell.", true);
    script.back("I go back to the first square I saw.", 0);
    script.ask("What can I see from here?");
    script.go("I go down to the market again.", "market");
    script.back("Back to the town square.", 0);
    script.done()
}

/// Every baseline of the explore scenario.
pub fn scripts() -> Vec<Script> {
    vec![r1(), r2(), r3(), r4(), r5(), j3(J3_SEED)]
}
#[cfg(test)]
mod explore_tests;
