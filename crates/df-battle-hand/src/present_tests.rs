use crate::present::{
    GroupEntry, TagTone, claim_copy, economy_chips, end_turn_copy, ended_banner, format_roll_need,
    group_entries, group_id, group_title, hero_card_copy, jump_destinations, move_confirm_words,
    move_drag_words, move_idle_hint, offer_banner, opening_order_line, present_option, roll_prompt,
    speed_shield, visible_feed, waiting_banner,
};
use crate::wire::{
    Economy, FeedEntry, HandOption, HandPhase, HandSide, HandView, HeroEntry, HeroSheet, MapStep,
    MoveMap, Offer, OfferKind, OptionGroup, OptionGroupKind, OptionId, RollAsk, TurnView,
};

fn option(index: u32, label: &str, detail: Option<&str>) -> HandOption {
    HandOption {
        id: OptionId { stamp: 7, index },
        label: label.to_owned(),
        detail: detail.map(str::to_owned),
    }
}

fn sample_sheet(controlled: bool) -> HeroSheet {
    HeroSheet {
        id: "hero_aric".to_owned(),
        name: "Aric".to_owned(),
        summary: "Fighter 3".to_owned(),
        controlled,
        hit_points: 24,
        maximum: 28,
        temporary: 0,
        armor_class: Some(16),
        speed_ft: Some(30),
        economy: Economy {
            action: 1,
            bonus_action: 1,
            reaction: 1,
            movement_ft: 30,
        },
        conditions: Vec::new(),
        concentration: None,
        death_saves: None,
        slots: Vec::new(),
        uses: Vec::new(),
        offer: None,
        roll: None,
        last_roll: None,
        visual: None,
    }
}

fn sample_view(turn: Option<TurnView>) -> HandView {
    HandView {
        level: "courtyard".to_owned(),
        phase: HandPhase::Running,
        winner: None,
        round: 2,
        turn,
        heroes: Vec::new(),
        sheet: None,
        feed: Vec::new(),
        reviewing: false,
        opening: false,
        turn_order: Vec::new(),
        next_wave: None,
        visual: None,
    }
}

#[test]
fn speed_shield_hides_when_controlled_so_speed_is_not_duplicated_in_header() {
    let controlled = sample_sheet(true);
    let unclaimed = sample_sheet(false);
    assert_eq!(speed_shield(&controlled), None);
    assert_eq!(speed_shield(&unclaimed).as_deref(), Some("30 ft"));
}

#[test]
fn economy_chips_label_ready_used_extra_and_remaining_feet() {
    let chips = economy_chips(
        &Economy {
            action: 2,
            bonus_action: 1,
            reaction: 0,
            movement_ft: 15,
        },
        Some(30),
    );
    assert_eq!(chips[0].name, "Action");
    assert_eq!(chips[0].state, "2 left");
    assert!(!chips[0].spent);
    assert_eq!(chips[1].name, "Bonus");
    assert_eq!(chips[1].state, "Ready");
    assert!(!chips[1].spent);
    assert_eq!(chips[2].name, "Reaction");
    assert_eq!(chips[2].state, "Used");
    assert!(chips[2].spent);
    assert_eq!(chips[3].name, "Move");
    assert_eq!(chips[3].state, "15 ft");
    assert_eq!(chips[3].aria_label, "Movement: 15 of 30 ft left");
}

#[test]
fn roll_prompt_never_duplicates_the_dice_expression_between_heading_and_button() {
    let prompt = roll_prompt(&RollAsk {
        stamp: 4,
        label: "Attack roll".to_owned(),
        dice: "1d20".to_owned(),
    });
    assert_eq!(prompt.title, "Attack roll");
    assert!(!prompt.title.contains("1d20"));
    assert!(!prompt.note.contains("1d20"));
    assert_eq!(prompt.button_label, "Tap to roll 1d20");

    let damage = roll_prompt(&RollAsk {
        stamp: 5,
        label: "Damage".to_owned(),
        dice: "2d6".to_owned(),
    });
    assert_eq!(damage.title, "Damage roll");
    assert_eq!(damage.button_label, "Tap to roll 2d6");
}

#[test]
fn roll_need_formats_clearly_without_repeating_needed_prefix() {
    assert_eq!(
        format_roll_need("15 to hit: Goblin 2's AC"),
        "Needed 15 to hit (Goblin 2's AC)"
    );
    assert_eq!(
        format_roll_need("Needed 14 to save (Fireball)"),
        "Needed 14 to save (Fireball)"
    );
}

#[test]
fn waiting_banner_distinguishes_own_resolution_ally_turn_and_enemy_turn() {
    let sheet = sample_sheet(true);

    let own = waiting_banner(
        &sample_view(Some(TurnView {
            id: "hero_aric".to_owned(),
            name: "Aric".to_owned(),
            side: HandSide::Heroes,
        })),
        &sheet,
    );
    assert_eq!(own.title, "Your turn");
    assert!(own.lit);
    assert!(own.note.as_deref().is_some_and(|n| n.contains("Resolving")));

    let ally = waiting_banner(
        &sample_view(Some(TurnView {
            id: "hero_silvain".to_owned(),
            name: "Silvain".to_owned(),
            side: HandSide::Heroes,
        })),
        &sheet,
    );
    assert_eq!(ally.title, "Silvain's turn");
    assert!(!ally.lit);
    assert!(
        ally.note
            .as_deref()
            .is_some_and(|n| n.contains("Watch the table"))
    );

    let foe = waiting_banner(
        &sample_view(Some(TurnView {
            id: "bandit_2".to_owned(),
            name: "Bandit 2".to_owned(),
            side: HandSide::Enemies,
        })),
        &sheet,
    );
    assert_eq!(foe.title, "Bandit 2's turn");
    assert!(
        foe.note
            .as_deref()
            .is_some_and(|n| n.contains("Enemy acting"))
    );
}

#[test]
fn ended_banner_handles_heroes_enemies_and_draw_cleanly() {
    let mut view = sample_view(None);
    view.phase = HandPhase::Ended;
    view.round = 3;
    view.winner = Some("draw".to_owned());
    let draw = ended_banner(&view);
    assert_eq!(draw.title, "Battle ends in a draw");
    assert_eq!(draw.note.as_deref(), Some("Finished in 3 rounds"));
}

#[test]
fn claim_copy_clearly_explains_control_and_shows_active_turn() {
    let sheet = sample_sheet(false);
    let view = sample_view(Some(TurnView {
        id: "bandit_1".to_owned(),
        name: "Bandit 1".to_owned(),
        side: HandSide::Enemies,
    }));
    let copy = claim_copy(&view, &sheet);
    assert_eq!(copy.title, "Take control of Aric");
    assert_eq!(copy.button_title, "Take control of Aric");
    assert_eq!(
        copy.turn_status.as_deref(),
        Some("Round 2 \u{00b7} Bandit 1's turn")
    );
}

#[test]
fn combat_utility_actions_explain_what_they_do_and_show_cost_once() {
    let dash = present_option(
        OptionGroupKind::Action,
        &option(1, "Dash", Some("Action")),
        Some(30),
    );
    assert_eq!(dash.title, "Dash");
    assert_eq!(
        dash.subtitle.as_deref(),
        Some("Gain +30 ft movement this turn")
    );
    assert_eq!(dash.tags.len(), 1);
    assert_eq!(dash.tags[0].text, "Action");
    assert_eq!(dash.tags[0].tone, TagTone::Cost);

    let dodge = present_option(
        OptionGroupKind::Action,
        &option(2, "Dodge", Some("Action")),
        Some(30),
    );
    assert!(
        dodge
            .subtitle
            .as_deref()
            .is_some_and(|sub| sub.contains("Disadvantage"))
    );

    let disengage = present_option(
        OptionGroupKind::Action,
        &option(3, "Disengage", Some("Action")),
        Some(30),
    );
    assert!(
        disengage
            .subtitle
            .as_deref()
            .is_some_and(|sub| sub.contains("opportunity attacks"))
    );

    let stand = present_option(
        OptionGroupKind::Action,
        &option(4, "Stand up", Some("half your speed")),
        Some(30),
    );
    assert_eq!(
        stand.subtitle.as_deref(),
        Some("End Prone (costs 15 ft of movement)")
    );
    assert!(
        !stand
            .tags
            .iter()
            .any(|tag| tag.text.eq_ignore_ascii_case("half your speed"))
    );
    assert!(stand.tags.iter().any(|tag| tag.text == "Movement"));
}

#[test]
fn attacks_and_spells_use_clear_verbs_and_never_duplicate_tags() {
    let melee = present_option(
        OptionGroupKind::Attack,
        &option(1, "Greatsword at Bandit 1", Some("5 ft, Advantage")),
        Some(30),
    );
    assert_eq!(melee.title, "Attack Bandit 1 with Greatsword");
    let tag_texts: Vec<&str> = melee.tags.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(tag_texts, ["Action", "Advantage", "5 ft"]);

    let ranged = present_option(
        OptionGroupKind::Attack,
        &option(2, "Shortbow at Bandit 2", Some("40 ft, ranged, half cover")),
        Some(30),
    );
    assert_eq!(ranged.title, "Shoot Shortbow at Bandit 2");
    assert!(!ranged.tags.iter().any(|t| t.text == "Ranged"));
    assert!(ranged.tags.iter().any(|t| t.text == "Half cover"));

    let spell = present_option(
        OptionGroupKind::Cast,
        &option(
            3,
            "Guiding Bolt on Bandit 1",
            Some("level 1 slot, catches 1 foe and 0 allies"),
        ),
        Some(30),
    );
    assert_eq!(spell.title, "Cast Guiding Bolt on Bandit 1");
    assert!(spell.subtitle.is_some());
    assert!(spell.tags.iter().any(|t| t.text == "Spell Slot Lv 1"));
    assert!(spell.tags.iter().any(|t| t.text == "Hits 1 foe"));
    assert!(!spell.tags.iter().any(|t| t.text.contains("0 allies")));

    let free_spell = present_option(
        OptionGroupKind::Cast,
        &option(4, "Misty Step", Some("level 2, free use, Bonus Action")),
        Some(30),
    );
    assert!(free_spell.tags.iter().any(|t| t.text == "Bonus Action"));
    assert!(
        free_spell
            .tags
            .iter()
            .any(|t| t.text == "Lv 2 \u{00b7} Free cast")
    );
    assert!(!free_spell.tags.iter().any(|t| t.text == "Action"));
}

#[test]
fn target_bundles_show_shared_cost_once_and_never_repeat_it_on_targets() {
    let group = OptionGroup {
        kind: OptionGroupKind::Cast,
        options: vec![
            option(1, "Guiding Bolt on Bandit 1", Some("level 1 slot")),
            option(
                2,
                "Guiding Bolt on Bandit 2",
                Some("level 1 slot, Advantage"),
            ),
        ],
    };
    let entries = group_entries(&group, Some(30));
    assert_eq!(entries.len(), 1);
    let GroupEntry::Bundle(bundle) = &entries[0] else {
        panic!("expected target bundle");
    };
    assert_eq!(bundle.title, "Cast Guiding Bolt");
    assert_eq!(bundle.count_label, "2 targets");
    assert!(bundle.shared_tags.iter().any(|t| t.text == "Action"));
    assert!(
        bundle
            .shared_tags
            .iter()
            .any(|t| t.text == "Spell Slot Lv 1")
    );
    assert_eq!(bundle.targets[0].target_name, "Bandit 1");
    assert!(bundle.targets[0].tags.is_empty());
    assert_eq!(bundle.targets[1].target_name, "Bandit 2");
    assert_eq!(bundle.targets[1].tags.len(), 1);
    assert_eq!(bundle.targets[1].tags[0].text, "Advantage");
}

#[test]
fn opportunity_attack_merges_target_and_skip_reaction_explains_effect() {
    let opp = present_option(
        OptionGroupKind::Reaction,
        &option(1, "Opportunity attack with Longsword", Some("at Goblin 2")),
        Some(30),
    );
    assert_eq!(opp.title, "Opportunity attack Goblin 2 with Longsword");
    assert!(!opp.tags.iter().any(|t| t.text == "at Goblin 2"));
    assert!(opp.tags.iter().any(|t| t.text == "Reaction"));

    let skip = present_option(
        OptionGroupKind::Reaction,
        &option(2, "Let it pass", None),
        Some(30),
    );
    assert_eq!(skip.title, "Skip reaction");
    assert!(skip.tags.is_empty());
}

#[test]
fn visible_feed_excludes_shown_roll_seq_and_collapses_consecutive_duplicates() {
    let entries = vec![
        FeedEntry {
            seq: 1,
            text: "Aric moves 15 ft".to_owned(),
        },
        FeedEntry {
            seq: 2,
            text: "Aric moves 15 ft".to_owned(),
        },
        FeedEntry {
            seq: 3,
            text: "Aric attacks Goblin 1: hit".to_owned(),
        },
    ];
    let shown = visible_feed(&entries, 5, None, Some(3));
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].seq, 2);
}

#[test]
fn offer_banner_and_jump_bar_and_move_words_are_clear() {
    let offer = Offer {
        kind: OfferKind::Turn,
        prompt: None,
        groups: vec![OptionGroup {
            kind: OptionGroupKind::Turn,
            options: vec![option(1, "End turn", None)],
        }],
        map: Some(MoveMap {
            origin: [0, 0],
            cols: 1,
            rows: 1,
            blocked: Vec::new(),
            steps: Vec::new(),
            figures: Vec::new(),
        }),
    };
    let banner = offer_banner(&offer, 2);
    assert_eq!(banner.title, "Your turn");
    assert!(
        banner
            .note
            .as_deref()
            .is_some_and(|n| n.contains("End Turn"))
    );
    // Move alone does not need a jump bar (End Turn stays permanently pinned in the bottom dock).
    assert!(jump_destinations(&offer).is_empty());

    let mut with_attacks = offer.clone();
    with_attacks.groups.push(OptionGroup {
        kind: OptionGroupKind::Attack,
        options: vec![option(2, "Longsword", None)],
    });
    let jumps = jump_destinations(&with_attacks);
    assert_eq!(jumps.len(), 2);
    assert_eq!(jumps[0].label, "Move");
    assert_eq!(jumps[1].label, "Attacks");

    let end_only = Offer {
        kind: OfferKind::Turn,
        prompt: None,
        groups: offer.groups.clone(),
        map: None,
    };
    assert!(jump_destinations(&end_only).is_empty());

    let step = MapStep {
        col: 2,
        row: 3,
        cost_ft: 15,
        option: OptionId { stamp: 1, index: 1 },
        drag: Some(OptionId { stamp: 1, index: 2 }),
        climb_ft: 0,
        fall_ft: None,
        words: "Move here (15 ft)".to_owned(),
    };
    assert_eq!(move_confirm_words(&step), "Move to tile (15 ft)");
    assert_eq!(
        move_drag_words(&step),
        "Move to tile & drag grappled foe (15 ft)"
    );
    assert_eq!(
        move_idle_hint(true, 30),
        "Tap a green tile to preview a move (30 ft left)."
    );
    assert_eq!(move_idle_hint(false, 0), "No movement left this turn.");
    assert_eq!(group_title(OptionGroupKind::Action), "Utility & defense");
    let end_all = end_turn_copy(&Economy {
        action: 1,
        bonus_action: 1,
        reaction: 1,
        movement_ft: 30,
    });
    assert_eq!(end_all.title, "End Turn");
    assert!(end_all.subtitle.contains("Action"));
    assert!(end_all.subtitle.contains("Bonus Action"));
    assert!(end_all.subtitle.contains("Reaction"));
    let dodge_repeat = present_option(
        OptionGroupKind::Action,
        &option(9, "Dodge", Some("Action, Foes attack with Disadvantage")),
        Some(30),
    );
    assert_eq!(
        dodge_repeat.tags.len(),
        1,
        "prose tag duplicating Dodge subtitle must be removed"
    );
    let hero_copy = hero_card_copy(&HeroEntry {
        id: "h1".to_owned(),
        name: "Aric".to_owned(),
        summary: "Fighter 3".to_owned(),
        controlled: false,
        hit_points: 20,
        maximum: 28,
        visual: None,
    });
    assert_eq!(hero_copy.status, "Available");
    assert_eq!(hero_copy.hp_text, "20/28 HP");
    assert_eq!(TagTone::Cost.key(), "cost");
    assert_eq!(TagTone::Good.key(), "good");
    assert_eq!(TagTone::Bad.key(), "bad");
    assert_eq!(TagTone::Info.key(), "info");
    assert_eq!(group_id(OptionGroupKind::Attack), "bh-sec-attack");
    assert_eq!(group_id(OptionGroupKind::Turn), "bh-sec-end");
    assert_eq!(
        opening_order_line("Aric", Some(18)).as_ref(),
        "Aric \u{00b7} Initiative 18"
    );
    assert_eq!(opening_order_line("Bandit 1", None).as_ref(), "Bandit 1");
}
