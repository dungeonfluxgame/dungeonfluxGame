use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use df_battle_script::{BattleConfig, BattleRuntime, FlatGrid};

use crate::feed::{describe, title_words};

/// The battle assets folder.
fn battle_assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

/// The rules' folder.
fn rules() -> PathBuf {
    battle_assets().join("rules")
}

/// The real rules, running, to ask for the words of an event (`rules.query("words")`).
fn running_rules() -> BattleRuntime {
    BattleRuntime::new(BattleConfig {
        assets_root: battle_assets(),
        seed: 19,
        grid: Arc::new(FlatGrid::new(20, 20)),
        level_id: "feed_words".to_owned(),
        scene_id: "feed_words".to_owned(),
        preset: Some("default".to_owned()),
        party: Vec::new(),
    })
    .expect("the rules start")
}

/// `payload` as the rules emit event `name`: with its `text` and `detail` from `rules/words.lua`.
fn as_emitted(rules: &BattleRuntime, name: &str, payload: Value) -> Value {
    let words = rules
        .query("words", json!({ "name": name, "payload": payload }))
        .unwrap_or_else(|error| panic!("{name}: the rules cannot word it: {error}"));
    let mut payload = payload;
    for key in ["text", "detail"] {
        if let Some(value) = words.get(key).filter(|value| value.is_string()) {
            payload[key] = value.clone();
        }
    }
    payload
}

/// A rules id left in shown text: a lowercase word joined to another by `_` (`bardic_inspiration`).
fn snake_case_word(line: &str) -> Option<&str> {
    line.split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .find(|word| {
            word.contains('_') && word.split('_').filter(|part| !part.is_empty()).count() > 1
        })
}

fn lua_files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("the rules are readable") {
        let path = entry.expect("a rules entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "tests") {
                lua_files(&path, out);
            }
        } else if path.extension().is_some_and(|extension| extension == "lua") {
            out.push(path);
        }
    }
}

/// The keys of the table literal at the start of `text` (`{ a = 1, b = { c = 2 } }`: a and b).
fn table_keys(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut depth = 0;
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            '=' if depth == 1 && chars.peek() != Some(&'=') && !word.is_empty() => {
                keys.push(word.clone());
            }
            _ => {}
        }
        if character.is_ascii_alphanumeric() || character == '_' {
            word.push(character);
        } else if !character.is_whitespace() {
            word.clear();
        }
    }
    keys
}

/// Every event the rules emit, with the payload keys its emit names when it writes them out.
fn emitted() -> Vec<(String, Vec<String>)> {
    let mut files = Vec::new();
    lua_files(&rules(), &mut files);
    let mut events: Vec<(String, Vec<String>)> = Vec::new();
    let mut add = |name: &str, keys: Vec<String>| match events.iter_mut().find(|(n, _)| n == name) {
        Some((_, known)) => known.extend(keys),
        None => events.push((name.to_owned(), keys)),
    };
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a rules file");
        for opening in ["emit(ctx, \"", "emit(rules_ctx, \""] {
            for (at, _) in text.match_indices(opening) {
                let rest = &text[at + opening.len()..];
                let Some(end) = rest.find('"') else { continue };
                let name = &rest[..end];
                let after = rest[end + 1..].trim_start_matches([',', ' ']);
                let keys = if after.starts_with('{') {
                    table_keys(after)
                } else {
                    Vec::new()
                };
                add(name, keys);
            }
        }
        // Events named by a variable: the unarmed options and the absorptions.
        for (at, _) in text.match_indices("absorption(\"") {
            let rest = &text[at + "absorption(\"".len()..];
            if let Some(end) = rest.find('"') {
                add(&rest[..end], vec!["who".to_owned(), "absorbed".to_owned()]);
            }
        }
    }
    for option in ["grapple", "shove"] {
        let keys = ["who", "target", "dc", "success", "shove"];
        add(option, keys.iter().map(|key| (*key).to_owned()).collect());
    }
    events
}

/// A stand-in value for payload field `key`.
fn value_for(key: &str) -> Value {
    match key {
        "who" | "target" | "attacker" | "source" | "by" | "reactor" | "mover" | "caster"
        | "from" | "summoner" | "helper" | "roller" | "marked" | "actor" => json!("goblin-2"),
        "targets" | "creatures" | "order" | "hurled" | "frightened" => {
            json!(["hero-1", "goblin-2"])
        }
        "faces" | "first" | "second" => json!([3, 5]),
        "path" => json!([]),
        "parts" => json!([{ "dice": "1d6", "faces": [4], "bonus": 2, "total": 6, "type": "fire" }]),
        "success" | "hit" | "critical" | "saved" | "persistent" | "restored" | "provokes"
        | "forced" | "harmless" | "free" | "kept_old" | "surprised" => json!(true),
        "condition" => json!("bardic_inspiration"),
        // A `name`, and the `spell` the host words, are the rules' display names.
        "name" | "spell" => json!("Fire Bolt"),
        "reason" | "kind" | "option" | "technique" | "form" | "effect" | "use" | "shape"
        | "word" | "skill" | "mastery" | "reaction" | "cause" | "rider" | "why" | "test"
        | "choice" | "action_kind" | "weapon" | "legendary" | "result" | "cunning_strike" => {
            json!("fire_bolt")
        }
        // Fields whose values are one plain word.
        "mode" => json!("advantage"),
        "ability" => json!("dex"),
        "lighting" => json!("dim"),
        _ => json!(3),
    }
}

/// The names the feed shows combatants by.
fn name_of(id: &str) -> String {
    match id {
        "hero-1" => "Bram".to_owned(),
        "goblin-2" => "Goblin 2".to_owned(),
        other => other.to_owned(),
    }
}

#[test]
fn every_event_the_rules_emit_reads_as_a_plain_sentence_never_raw_fields() {
    let rules = running_rules();
    let events = emitted();
    let mut ids_shown = Vec::new();
    assert!(
        events.len() >= 150,
        "the rules read whole ({} events)",
        events.len()
    );
    for (name, keys) in &events {
        // Every key its emit writes, and the usual ones for an event emitted from a table built
        // before it (an attack roll, a save, damage, a death save).
        let mut payload = serde_json::Map::new();
        let usual = [
            "who",
            "target",
            "attacker",
            "caster",
            "name",
            "total",
            "dc",
            "spell",
            "faces",
            "kept",
            "bonus",
            "ac",
            "ability",
            "hp_before",
            "hp_after",
            "parts",
            "result",
            "successes",
            "failures",
            "amount",
            "first",
            "second",
            "mode",
        ];
        for key in keys.iter().map(String::as_str).chain(usual) {
            payload.insert(key.to_owned(), value_for(key));
        }
        let payload = as_emitted(&rules, name, Value::Object(payload));
        let line = describe(name, &payload, &name_of);
        let raw = line.char_indices().any(|(at, character)| {
            character == '='
                && line[..at]
                    .chars()
                    .last()
                    .is_some_and(|before| before.is_ascii_alphanumeric() || before == '_')
        });
        assert!(!raw, "{name} shows raw fields: {line}");
        assert!(
            !line.contains('{') && !line.contains('}') && !line.contains("  "),
            "{name}: {line}"
        );
        assert!(
            !line.contains("goblin-2") && !line.contains("hero-1"),
            "{name} shows an id, not a name: {line}"
        );
        if let Some(word) = snake_case_word(&line) {
            ids_shown.push(format!(
                "{name} shows the rules id {word}, not its name: {line}"
            ));
        }
        // A roll shows what it rolled.
        if name.contains("roll") || keys.iter().any(|key| key == "faces") {
            assert!(
                line.chars().any(|character| character.is_ascii_digit()),
                "{name} is a roll with no number: {line}"
            );
        }
        let bare = title_words(name);
        assert!(
            line != bare && line != format!("Goblin 2: {bare}"),
            "{name} has no words of its own: {line}"
        );
    }
    assert!(
        ids_shown.is_empty(),
        "{}",
        ids_shown.join(
            "
"
        )
    );
}

#[test]
fn bardic_inspiration_reads_by_its_name_and_its_roll_by_its_number() {
    let rules = running_rules();
    let line =
        |name: &str, payload: Value| describe(name, &as_emitted(&rules, name, payload), &name_of);
    assert_eq!(
        line(
            "condition_added",
            json!({ "who": "hero-1", "condition": "bardic_inspiration", "sides": 6 })
        ),
        "Bram gains Bardic Inspiration (d6)"
    );
    assert_eq!(
        line(
            "condition_removed",
            json!({ "who": "hero-1", "condition": "bardic_inspiration" })
        ),
        "Bram's Bardic Inspiration fades"
    );
    assert_eq!(
        line(
            "bardic_inspiration_roll",
            json!({ "who": "hero-1", "faces": [4], "total": 4 })
        ),
        "Bram adds Bardic Inspiration: 4"
    );
    assert_eq!(
        line(
            "condition_added",
            json!({ "who": "goblin-2", "condition": "prone" })
        ),
        "Goblin 2 is Prone"
    );
    assert_eq!(
        line(
            "condition_added",
            json!({ "who": "goblin-2", "condition": "helped", "source": "hero-1" })
        ),
        "Bram helps an ally against Goblin 2"
    );
    assert_eq!(
        line(
            "condition_removed",
            json!({ "who": "goblin-2", "condition": "helped", "reason": "used" })
        ),
        "The help on Goblin 2 fades"
    );
}

#[test]
fn an_event_without_the_rules_words_reads_as_its_name() {
    assert_eq!(
        describe(
            "brand_new_event",
            &json!({ "who": "hero-1", "amount": 3 }),
            &name_of
        ),
        "Bram: Brand New Event"
    );
}

#[test]
fn a_dropped_item_and_a_grapple_read_as_sentences() {
    let rules = running_rules();
    let describe = |name: &str, payload: &Value, name_of: &dyn Fn(&str) -> String| {
        describe(name, &as_emitted(&rules, name, payload.clone()), name_of)
    };
    let dropped = json!({ "who": "hero-1", "items": "held", "reason": "unconscious" });
    assert_eq!(
        describe("dropped", &dropped, &name_of),
        "Bram drops what they are holding (unconscious)"
    );
    let grapple = json!({ "who": "goblin-2", "target": "hero-1", "dc": 13, "success": false });
    assert_eq!(
        describe("grapple", &grapple, &name_of),
        "Bram slips Goblin 2's grapple"
    );
    let missing = json!({ "who": "hero-1" });
    assert_eq!(
        describe("dropped", &missing, &name_of),
        "Bram drops what they are holding"
    );
}

#[test]
fn a_feature_event_shows_an_effect_when_the_effect_library_has_a_look_for_it() {
    crate::vfx::install(&battle_assets());
    let features = crate::vfx::feature_events();
    assert!(features.contains("rage") && features.contains("bardic_inspiration"));
    let payload = json!({ "who": "hero-1", "target": "goblin-2" });
    assert!(crate::feed::cue_of("rage", &payload, &[]).is_some());
    assert!(crate::feed::cue_of("brand_new_feature", &payload, &[]).is_none());
}
