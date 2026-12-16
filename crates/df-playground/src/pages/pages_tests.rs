use super::screens::{
    CLUES_PAGE, LookCard, MAP_PAGE, NotesFilter, PageTap, PagesInput, PagesUi, TalkMic, WayCard,
    clue_viewer, panels, tab_of,
};
use super::wire::{KeptKind, MapEdge, MapPlace, SeatPages, Thing};
use crate::clues::{ClueBoard, ClueNote};
use crate::phone_kit::page::{Block, NodeState};
use crate::phone_kit::shell::TabKey;

// TODO(DEV-12): the Bag's item and trade cards, the Talk thread's speaker names and the send
// button's reason, the Notebook's filters and keep rows, the painting reveal (`new_painting`).

#[test]
fn every_tap_reads_back_from_its_action() {
    let taps = [
        PageTap::Say(3),
        PageTap::Address(None),
        PageTap::Address(Some("mara".to_owned())),
        PageTap::Send,
        PageTap::Filter(NotesFilter::Kind(KeptKind::Painting)),
        PageTap::Filter(NotesFilter::Recent),
        PageTap::Write,
        PageTap::Snap,
        PageTap::Keep(41),
        PageTap::Refused("plate_7".to_owned()),
        PageTap::SelectPlace("wayfarers_rest".to_owned()),
        PageTap::Travel("wayfarers_rest".to_owned()),
        PageTap::Trade("garrick".to_owned()),
        PageTap::Mic,
        PageTap::Speaking(true),
        PageTap::Speaking(false),
        PageTap::Use("rags".to_owned()),
        PageTap::Drop("rags".to_owned()),
        PageTap::Give("painting-01".to_owned()),
        PageTap::Sell("painting-01".to_owned()),
        PageTap::Clue("seal".to_owned()),
        PageTap::Clue("close".to_owned()),
        PageTap::CloseClue,
        PageTap::ShowClue("seal".to_owned()),
        PageTap::TakeClueOff,
    ];
    for tap in taps {
        assert_eq!(PageTap::from_action(&tap.action()), Some(tap));
    }
    assert_eq!(PageTap::from_action("seat:say-1"), None);
    assert_eq!(PageTap::from_action("pages:to-"), None);
}

#[test]
fn the_map_marks_where_the_party_is_and_offers_the_asked_ways() {
    let pages = SeatPages {
        places: vec![
            MapPlace {
                id: "road".to_owned(),
                name: "The road".to_owned(),
                plate: None,
                here: false,
                refused: Some("No way back".to_owned()),
                card: None,
                ..MapPlace::default()
            },
            MapPlace {
                id: "square".to_owned(),
                name: "The square".to_owned(),
                plate: None,
                here: true,
                refused: None,
                card: None,
                ..MapPlace::default()
            },
        ],
        ..SeatPages::default()
    };
    let ways = [WayCard {
        index: 1,
        label: "The market".to_owned(),
    }];
    let input = PagesInput {
        pages: &pages,
        hero: "Rylan",
        lines: &[],
        faces: &[],
        ways: &ways,
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: None,
        on_table: None,
        ui: &PagesUi::default(),
    };
    let drawn = panels(MAP_PAGE, &input).expect("the map is a live page");
    let Some(Block::Map { nodes, ways }) = drawn
        .blocks
        .iter()
        .find(|block| matches!(block, Block::Map { .. }))
    else {
        panic!("the map page draws a map");
    };
    assert_eq!(nodes[1].state, NodeState::Here);
    assert_eq!(
        nodes[0].action,
        Some(PageTap::Refused("road".to_owned()).action())
    );
    assert_eq!(nodes[2].action, Some(PageTap::Say(1).action()));
    assert!(
        ways.iter()
            .any(|way| way.from == "The square" && way.to == "The market")
    );
    assert_eq!(tab_of(MAP_PAGE), Some(TabKey::Map));
    // The paintings are reached from "more": the bar lights "more", never another panel's name.
    assert_eq!(tab_of(super::screens::GALLERY_PAGE), None);
}

#[test]
fn a_thing_is_tappable_only_when_the_table_asks_to_step_up_to_it() {
    let pages = SeatPages {
        things: vec![
            Thing {
                id: "well".to_owned(),
                name: "Old well".to_owned(),
                look: None,
                picture: None,
            },
            Thing {
                id: "gate".to_owned(),
                name: "Gate".to_owned(),
                look: None,
                picture: None,
            },
        ],
        ..SeatPages::default()
    };
    let looks = [LookCard {
        index: 0,
        thing: "gate".to_owned(),
    }];
    let input = PagesInput {
        pages: &pages,
        hero: "Rylan",
        lines: &[],
        faces: &[],
        ways: &[],
        looks: &looks,
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: None,
        on_table: None,
        ui: &PagesUi::default(),
    };
    let drawn = panels("look", &input).expect("look closer is a live page");
    let Some(Block::Cards { cards, .. }) = drawn
        .blocks
        .iter()
        .find(|block| matches!(block, Block::Cards { .. }))
    else {
        panic!("the things are cards");
    };
    assert_eq!(cards[0].action, None);
    assert_eq!(cards[1].action, Some(PageTap::Say(0).action()));
}

#[test]
fn the_talk_page_says_how_many_lines_wait_for_the_table() {
    let (pages, ui) = (SeatPages::default(), PagesUi::default());
    let said = |talk_waiting| {
        let input = PagesInput {
            pages: &pages,
            hero: "Wren",
            lines: &[],
            faces: &[],
            ways: &[],
            looks: &[],
            talk_waiting,
            mic: TalkMic::default(),
            called: None,
            clues: None,
            on_table: None,
            ui: &ui,
        };
        format!("{:?}", panels(super::screens::TALK_PAGE, &input))
    };
    assert!(said(1).contains("1 line waiting for the next moment"));
    assert!(said(3).contains("3 lines waiting for the next moment"));
    assert!(!said(0).contains("waiting for the next moment"));
}

#[test]
fn the_talk_page_shows_the_voice_switch_and_microphone_as_the_seat_can_use_them() {
    let (pages, ui) = (SeatPages::default(), PagesUi::default());
    let drawn = |mic| {
        let input = PagesInput {
            pages: &pages,
            hero: "Wren",
            lines: &[],
            faces: &[],
            ways: &[],
            looks: &[],
            talk_waiting: 0,
            mic,
            called: None,
            clues: None,
            on_table: None,
            ui: &ui,
        };
        format!("{:?}", panels(super::screens::TALK_PAGE, &input))
    };
    let unavailable = drawn(TalkMic::Unavailable);
    assert!(!unavailable.contains("pages:mic") && !unavailable.contains("pages:speaking"));
    let off = drawn(TalkMic::Off);
    assert!(off.contains("Voice off") && off.contains("pages:speaking-on"));
    assert!(!off.contains("pages:mic"));
    let ready = drawn(TalkMic::Ready);
    assert!(ready.contains("\"Mic\"") && ready.contains("pages:mic"));
    let recording = drawn(TalkMic::Recording);
    assert!(recording.contains("\"Stop\"") && recording.contains("Listening."));
    assert!(drawn(TalkMic::Busy).contains("enabled: false"));
}

#[test]
fn a_place_a_card_goes_back_to_sends_that_card_and_is_not_drawn_twice() {
    let pages = SeatPages {
        places: vec![
            MapPlace {
                id: "roam-03".to_owned(),
                name: "The square".to_owned(),
                plate: None,
                here: false,
                refused: None,
                card: Some(0),
                ..MapPlace::default()
            },
            MapPlace {
                id: "roam-04".to_owned(),
                name: "The mill".to_owned(),
                plate: None,
                here: true,
                refused: None,
                card: None,
                ..MapPlace::default()
            },
        ],
        ..SeatPages::default()
    };
    let ways = [
        WayCard {
            index: 0,
            label: "Back to the square".to_owned(),
        },
        WayCard {
            index: 1,
            label: "The ford".to_owned(),
        },
    ];
    let input = PagesInput {
        pages: &pages,
        hero: "Rylan",
        lines: &[],
        faces: &[],
        ways: &ways,
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: None,
        on_table: None,
        ui: &PagesUi::default(),
    };
    let drawn = panels(MAP_PAGE, &input).expect("the map is a live page");
    let Some(Block::Map { nodes, .. }) = drawn
        .blocks
        .iter()
        .find(|block| matches!(block, Block::Map { .. }))
    else {
        panic!("the map page draws a map");
    };
    assert_eq!(nodes.len(), 3, "{nodes:?}");
    assert_eq!(nodes[0].action, Some(PageTap::Say(0).action()));
    assert_eq!(nodes[2].action, Some(PageTap::Say(1).action()));
}

fn board() -> ClueBoard {
    let note = |id: &str, picture: Option<&str>| ClueNote {
        id: id.to_owned(),
        name: format!("The {id}"),
        detail: format!("What the {id} shows."),
        worked_out: false,
        picture: picture.map(str::to_owned),
        pictures: Vec::new(),
    };
    ClueBoard {
        notes: vec![
            note("seal", Some("seal.png")),
            note("map", None),
            note("ring", None),
        ],
    }
}

#[test]
fn a_clue_opens_full_screen_with_its_steps_text_and_table_buttons() {
    let board = board();
    // The board's order is the newest first: ring, map, seal.
    let open = clue_viewer(&board, "map", None, None).expect("the clue is on the board");
    assert_eq!(open.viewer.index, 1);
    assert_eq!(open.viewer.count, 3);
    assert_eq!(
        open.viewer.previous,
        Some(PageTap::Clue("ring".to_owned()).action())
    );
    assert_eq!(
        open.viewer.next,
        Some(PageTap::Clue("seal".to_owned()).action())
    );
    assert_eq!(open.viewer.close, PageTap::CloseClue.action());
    assert_eq!(open.text, "What the map shows.");
    let actions: Vec<_> = open
        .viewer
        .item
        .buttons
        .iter()
        .filter_map(|button| button.action.clone())
        .collect();
    assert_eq!(actions, vec![PageTap::ShowClue("map".to_owned()).action()]);

    // While another clue is on the table, any phone may take it off; the one shown is not offered
    // again.
    let shown = clue_viewer(
        &board,
        "seal",
        Some("seal"),
        Some("Nothing is on the table."),
    )
    .expect("the clue is on the board");
    assert_eq!(shown.viewer.item.picture, "seal.png");
    assert_eq!(shown.problem.as_deref(), Some("Nothing is on the table."));
    let actions: Vec<_> = shown
        .viewer
        .item
        .buttons
        .iter()
        .filter_map(|button| button.action.clone())
        .collect();
    assert_eq!(actions, vec![PageTap::TakeClueOff.action()]);
    let other = clue_viewer(&board, "ring", Some("seal"), None).expect("on the board");
    assert_eq!(other.viewer.item.buttons.len(), 2);
    assert!(clue_viewer(&board, "gone", None, None).is_none());
}

#[test]
fn the_clues_page_offers_to_take_the_shown_clue_off_the_table() {
    let pages = SeatPages::default();
    let board = board();
    let ui = PagesUi::default();
    let input = |on_table| PagesInput {
        pages: &pages,
        hero: "Rylan",
        lines: &[],
        faces: &[],
        ways: &[],
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: Some(&board),
        on_table,
        ui: &ui,
    };
    let buttons = |drawn: crate::phone_kit::PhonePanels| {
        drawn
            .blocks
            .into_iter()
            .filter_map(|block| match block {
                Block::Buttons { buttons } => Some(buttons),
                _ => None,
            })
            .flatten()
            .filter_map(|button| button.action)
            .collect::<Vec<_>>()
    };
    let idle = panels(CLUES_PAGE, &input(None)).expect("a live page");
    assert!(buttons(idle).is_empty());
    let shown = panels(CLUES_PAGE, &input(Some("seal"))).expect("a live page");
    assert_eq!(buttons(shown), vec![PageTap::TakeClueOff.action()]);
}

#[test]
fn the_shop_page_buys_by_the_bundle_haggles_off_catalog_and_shows_the_load() {
    use super::screens::shop_page;
    use super::wire::{BagLoad, ContainerShown, ShopShown, StockShown};
    let line = |item: &str, per: u32, in_stock: u64, buyable: bool| StockShown {
        item: item.to_owned(),
        name: item.to_owned(),
        in_stock,
        price: "1 gp".to_owned(),
        per,
        weight: Some("1 lb".to_owned()),
        buyable,
    };
    let pages = SeatPages {
        shops: vec![ShopShown {
            id: "garrick".to_owned(),
            keeper: "Garrick".to_owned(),
            lines: vec![
                line("arrow", 20, 40, true),
                line("rope", 1, 0, true),
                line("charm", 1, 3, false),
            ],
        }],
        load: Some(BagLoad {
            weight: "62 lb".to_owned(),
            capacity: Some("150 lb".to_owned()),
            over: false,
            containers: vec![ContainerShown {
                id: "backpack".to_owned(),
                name: "Backpack".to_owned(),
                count: 1,
                load: "30 lb".to_owned(),
                capacity: Some("30 lb".to_owned()),
                full: true,
                shares: None,
            }],
            unweighed: Vec::new(),
        }),
        ..SeatPages::default()
    };
    let ui = PagesUi::default();
    let input = PagesInput {
        pages: &pages,
        hero: "Rylan",
        lines: &[],
        faces: &[],
        ways: &[],
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: None,
        on_table: None,
        ui: &ui,
    };
    assert_eq!(tab_of(&shop_page("garrick")), Some(TabKey::Act));
    let drawn = panels(&shop_page("garrick"), &input).expect("a shop is a live page");
    assert!(
        !drawn.blocks.iter().any(|block| matches!(
            block,
            Block::Buttons { buttons } if buttons.iter().any(|b| b.label.contains("Back"))
        )),
        "shop sub-page relies on top-left header ← Back with no lower Back button"
    );
    let rows: Vec<_> = drawn
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Rows { rows } => Some(rows.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let buy = PageTap::Buy {
        shop: "garrick".to_owned(),
        item: "arrow".to_owned(),
        qty: 20,
    };
    assert_eq!(rows[0].action, Some(buy.action()));
    assert_eq!(PageTap::from_action(&buy.action()), Some(buy));
    assert!(rows[1].action.is_none(), "sold out");
    assert_eq!(
        rows[2].action,
        Some(PageTap::Trade("garrick".to_owned()).action())
    );
    assert!(drawn.blocks.iter().any(|block| matches!(
        block,
        Block::Stats { stats } if stats.iter().any(|stat| stat.value == "62 lb of 150 lb")
    )));
    // The Bag shows the load and marks a full container.
    let bag = panels(super::screens::BAG_PAGE, &input).expect("the bag is a live page");
    assert!(bag.blocks.iter().any(|block| matches!(
        block,
        Block::Rows { rows } if rows.iter().any(|row| row.label == "Backpack"
            && row.value.as_deref() == Some("30 lb of 30 lb")
            && row.mark.as_ref().is_some_and(|mark| mark.text == "Full"))
    )));
}

#[test]
fn a_waiting_question_marks_act_and_a_called_roll_marks_roll_on_the_other_pages() {
    use super::screens::TableWaits;
    let waits = TableWaits {
        ask: Some("Which road?".to_owned()),
        roll: Some("Perception check".to_owned()),
    };
    let marked: Vec<_> = waits
        .badges()
        .into_iter()
        .filter(|badge| badge.waiting)
        .map(|badge| badge.tab)
        .collect();
    assert_eq!(marked, vec![TabKey::Act, TabKey::Roll]);
    let banner = waits.banner("story").expect("Story names the question");
    assert_eq!(banner.text, "Your turn — Which road");
    assert_eq!(
        banner.action,
        crate::phone_kit::nav::page_action(TabKey::Act.page_key())
    );
    assert!(waits.banner("act").is_none());
    let roll_only = TableWaits {
        ask: None,
        roll: Some("Perception check".to_owned()),
    };
    assert!(roll_only.banner("roll").is_none());
    assert_eq!(
        roll_only.banner("talk").map(|banner| banner.text),
        Some("Roll called: Perception check".to_owned())
    );
    assert!(TableWaits::default().badges().is_empty());
    assert!(TableWaits::default().banner("story").is_none());
}

#[test]
fn the_clues_page_lists_each_note_of_the_board_as_a_card_that_opens_it() {
    let pages = SeatPages::default();
    let board = ClueBoard {
        notes: vec![ClueNote {
            id: "shrine_verse".to_owned(),
            name: "The shrine's verse".to_owned(),
            detail: "Ring thrice where the river bends.".to_owned(),
            worked_out: false,
            picture: Some("shrine-verse.png".to_owned()),
            pictures: Vec::new(),
        }],
    };
    let ui = PagesUi::default();
    let input = |clues| PagesInput {
        pages: &pages,
        hero: "Rylan",
        lines: &[],
        faces: &[],
        ways: &[],
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues,
        on_table: None,
        ui: &ui,
    };
    let drawn = panels(CLUES_PAGE, &input(Some(&board))).expect("a live page");
    let cards: Vec<_> = drawn
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Cards { cards, .. } => Some(cards.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].title, "The shrine's verse");
    assert_eq!(
        cards[0].sub.as_deref(),
        Some("Ring thrice where the river bends.")
    );
    assert_eq!(cards[0].picture.as_deref(), Some("shrine-verse.png"));
    assert_eq!(
        cards[0].action,
        Some(PageTap::Clue("shrine_verse".to_owned()).action())
    );
    assert!(drawn.empty.is_none());
    let none = panels(CLUES_PAGE, &input(None)).expect("a live page");
    assert!(none.empty.is_some(), "no board says so");
}

#[test]
fn credits_page_contains_verbatim_srd_5_2_1_attribution_under_more() {
    let pages = SeatPages::default();
    let ui = PagesUi::default();
    let input = PagesInput {
        pages: &pages,
        hero: "Rylan",
        lines: &[],
        faces: &[],
        ways: &[],
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: None,
        on_table: None,
        ui: &ui,
    };
    assert_eq!(tab_of(super::screens::CREDITS_PAGE), None);
    let drawn = panels(super::screens::CREDITS_PAGE, &input).expect("credits is a live page");
    assert!(drawn.blocks.iter().any(|block| {
        matches!(
            block,
            Block::Paragraph { text } if text == crate::copy::SRD_5_2_1_ATTRIBUTION
        )
    }));
    assert!(
        !drawn.blocks.iter().any(|block| matches!(
            block,
            Block::Buttons { buttons } if buttons.iter().any(|b| b.label.contains("Back"))
        )),
        "credits sub-page relies on top-left header ← Back with no lower Back button"
    );
}

#[test]
fn in_game_more_links_include_pool_topup_mute_and_leave_table() {
    use super::screens::{LiveMoreInputs, live_more_links};
    use crate::phone_kit::nav::{CONFIRM_COMPUTE_ACTION, CONFIRM_LEAVE_ACTION};
    use crate::seat::screen::SeatTap;
    use crate::seat::wire::HostChoice;
    use crate::sound_plan::MUTE_TOGGLE_ACTION;

    let links = live_more_links(LiveMoreInputs {
        has_paintings: true,
        sound_on: true,
        is_host: true,
        in_game: true,
        battle_active: false,
        session_pool_micro_usd: Some(5_550_000),
    });
    use crate::phone_kit::shell::MoreState;
    assert!(links.iter().any(|link| {
        link.label == "Sound"
            && link.state == Some(MoreState::On)
            && link.action == MUTE_TOGGLE_ACTION
    }));
    assert!(links.iter().any(|link| {
        link.label == "Add session compute"
            && link.state == Some(MoreState::Text("Balance $5.55".to_owned()))
            && link.action == CONFIRM_COMPUTE_ACTION
    }));
    assert!(links.iter().any(|link| {
        link.label == "Launch 3D battle" && link.action == SeatTap::HostBattleLaunch.action()
    }));
    assert!(
        links
            .iter()
            .all(|link| !link.label.to_ascii_lowercase().contains("session pool")),
        "More sheet must use Shared Session Compute Authorization framing, never 'session pool'"
    );
    assert!(links.iter().any(|link| {
        link.label == HostChoice::PauseSave.label()
            && link.action == SeatTap::Host(HostChoice::PauseSave).action()
    }));
    assert_eq!(
        links
            .last()
            .map(|link| (link.label.as_str(), link.action.as_str(), link.danger)),
        Some(("Leave the table", CONFIRM_LEAVE_ACTION, true))
    );

    let muted_out_of_game = live_more_links(LiveMoreInputs {
        has_paintings: false,
        sound_on: false,
        is_host: false,
        in_game: false,
        battle_active: false,
        session_pool_micro_usd: Some(5_550_000),
    });
    assert!(muted_out_of_game.iter().any(|link| {
        link.label == "Sound"
            && link.state == Some(MoreState::Off)
            && link.action == MUTE_TOGGLE_ACTION
    }));
    assert!(
        !muted_out_of_game
            .iter()
            .any(|link| link.action == CONFIRM_COMPUTE_ACTION)
    );
    assert!(
        !muted_out_of_game
            .iter()
            .any(|link| link.action == CONFIRM_LEAVE_ACTION)
    );
}

#[test]
fn roll_refusal_words_surfaces_check_route_error_messages_cleanly() {
    use super::sheet::roll_refusal_words;
    use crate::dev_reply::Rejection;
    use crate::seat::wire::{SEAT_TROUBLE_WORDS, SeatErrorKind};

    let check_bad_request = Rejection {
        kind: None,
        message: "the request cannot be used: the table is not playing".to_owned(),
    };
    assert_eq!(
        roll_refusal_words(&check_bad_request),
        "The table is not playing"
    );

    let check_service = Rejection {
        kind: None,
        message: "the text service gave no answer".to_owned(),
    };
    assert_eq!(
        roll_refusal_words(&check_service),
        "The text service gave no answer"
    );

    let known_seat = Rejection {
        kind: Some(SeatErrorKind::UnknownKey),
        message: "raw message".to_owned(),
    };
    assert_eq!(
        roll_refusal_words(&known_seat),
        SeatErrorKind::UnknownKey.player_words()
    );

    let empty = Rejection {
        kind: None,
        message: "   ".to_owned(),
    };
    assert_eq!(roll_refusal_words(&empty), SEAT_TROUBLE_WORDS);
}

#[test]
fn travel_seat_action_and_outcome_round_trip_with_canonical_keys() {
    use crate::seat::wire::{SeatAction, SeatOutcome};

    let action = SeatAction::Travel {
        said: 42,
        place_id: "wayfarers_rest".to_owned(),
    };
    assert_eq!(action.key(), "travel");
    assert_eq!(action.said(), 42);
    assert_eq!(action.with_said(99).said(), 99);
    assert!(!action.spends());

    let encoded = serde_json::to_value(&action).expect("serialize travel action");
    assert_eq!(encoded["action"], "travel");
    assert_eq!(encoded["place_id"], "wayfarers_rest");
    assert_eq!(
        serde_json::from_value::<SeatAction>(encoded).expect("deserialize travel action"),
        action
    );

    let outcome = SeatOutcome::Traveled {
        place_id: "wayfarers_rest".to_owned(),
    };
    let encoded = serde_json::to_value(&outcome).expect("serialize traveled outcome");
    assert_eq!(encoded["done"], "traveled");
    assert_eq!(encoded["place_id"], "wayfarers_rest");
    assert_eq!(
        serde_json::from_value::<SeatOutcome>(encoded).expect("deserialize traveled outcome"),
        outcome
    );
}

#[test]
fn living_atlas_map_renders_server_coordinates_edges_detail_card_and_travel_button() {
    let pages = SeatPages {
        place: Some("Lantern Crossroads".to_owned()),
        places: vec![
            MapPlace {
                id: "lantern_crossroads".to_owned(),
                name: "Lantern Crossroads".to_owned(),
                plate: Some("plate-crossroads.png".to_owned()),
                here: true,
                x: Some(50),
                y: Some(56),
                visibility: Some("visited".to_owned()),
                summary: Some("A cobbled square lit by brass oil lanterns.".to_owned()),
                npcs: vec!["Bram".to_owned(), "Wren".to_owned()],
                open_hooks: vec!["Investigate the torn charter".to_owned()],
                reachable: true,
                ..MapPlace::default()
            },
            MapPlace {
                id: "wayfarers_rest".to_owned(),
                name: "Wayfarer's Rest".to_owned(),
                here: false,
                x: Some(26),
                y: Some(42),
                visibility: Some("seen".to_owned()),
                summary: Some("Warm tavern glowing through leaded glass.".to_owned()),
                reachable: true,
                ..MapPlace::default()
            },
            MapPlace {
                id: "sunken_cellar".to_owned(),
                name: "Sunken Cellar".to_owned(),
                here: false,
                x: Some(74),
                y: Some(28),
                visibility: Some("rumored".to_owned()),
                rumor_note: Some("Whispers say smugglers meet below the mill.".to_owned()),
                reachable: false,
                refused: Some("The iron grate is padlocked.".to_owned()),
                ..MapPlace::default()
            },
        ],
        edges: vec![
            MapEdge {
                id: "edge_crossroads_rest".to_owned(),
                from: "lantern_crossroads".to_owned(),
                to: "wayfarers_rest".to_owned(),
                label: "Oak door".to_owned(),
                state: "open".to_owned(),
                lock_reason: None,
            },
            MapEdge {
                id: "edge_crossroads_cellar".to_owned(),
                from: "lantern_crossroads".to_owned(),
                to: "sunken_cellar".to_owned(),
                label: "Iron grate".to_owned(),
                state: "locked".to_owned(),
                lock_reason: Some("The iron grate is padlocked.".to_owned()),
            },
        ],
        ..SeatPages::default()
    };

    // Default selection is `here` (Lantern Crossroads): shows NPCs & open leads, no "Go here".
    let default_ui = PagesUi::default();
    let default_input = PagesInput {
        pages: &pages,
        hero: "Aria",
        lines: &[],
        faces: &[],
        ways: &[],
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: None,
        on_table: None,
        ui: &default_ui,
    };
    let drawn = panels(MAP_PAGE, &default_input).expect("map page renders");
    let Some(Block::Map { nodes, ways }) = drawn
        .blocks
        .iter()
        .find(|block| matches!(block, Block::Map { .. }))
    else {
        panic!("expected Block::Map");
    };
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[0].id.as_deref(), Some("lantern_crossroads"));
    assert_eq!((nodes[0].x, nodes[0].y), (50, 56));
    assert!(nodes[0].selected);
    assert_eq!(
        nodes[1].action,
        Some(PageTap::SelectPlace("wayfarers_rest".to_owned()).action())
    );
    assert_eq!((nodes[1].x, nodes[1].y), (26, 42));
    assert_eq!(ways.len(), 2);
    assert_eq!(ways[0].from, "lantern_crossroads");
    assert_eq!(ways[0].to, "wayfarers_rest");
    assert!(!ways[0].blocked && !ways[0].dashed);
    assert!(ways[1].blocked);
    assert_eq!(ways[0].ends(nodes), Some(([50, 56], [26, 42])));

    let rendered_default = format!("{drawn:?}");
    assert!(rendered_default.contains("People last seen here"));
    assert!(rendered_default.contains("Bram, Wren"));
    assert!(rendered_default.contains("Open leads"));
    assert!(rendered_default.contains("Investigate the torn charter"));
    assert!(!rendered_default.contains("Go here"));

    // Selecting a reachable non-here place renders "Go here" wired to PageTap::Travel.
    let select_tavern = PagesUi {
        selected_place: Some("wayfarers_rest".to_owned()),
        ..PagesUi::default()
    };
    let tavern_input = PagesInput {
        ui: &select_tavern,
        ..default_input
    };
    let tavern_drawn = panels(MAP_PAGE, &tavern_input).expect("map page with tavern selected");
    let has_travel_button = tavern_drawn.blocks.iter().any(|block| match block {
        Block::Buttons { buttons } => buttons.iter().any(|button| {
            button.label == "Go here"
                && button.action == Some(PageTap::Travel("wayfarers_rest".to_owned()).action())
        }),
        _ => false,
    });
    assert!(has_travel_button, "{tavern_drawn:?}");

    // Selecting a rumored unreachable place renders rumor note + lock reason and omits "Go here".
    let select_cellar = PagesUi {
        selected_place: Some("sunken_cellar".to_owned()),
        ..PagesUi::default()
    };
    let cellar_input = PagesInput {
        ui: &select_cellar,
        ..default_input
    };
    let cellar_drawn = panels(MAP_PAGE, &cellar_input).expect("map page with cellar selected");
    let rendered_cellar = format!("{cellar_drawn:?}");
    assert!(rendered_cellar.contains("Rumored"));
    assert!(rendered_cellar.contains("smugglers meet below the mill"));
    assert!(rendered_cellar.contains("The iron grate is padlocked."));
    assert!(!rendered_cellar.contains("Go here"));
}

#[test]
fn talk_page_uses_compact_cast_strip_instead_of_giant_cards_and_keeps_thread() {
    use super::wire::Person;
    use crate::seat::wire::StoryLine;

    let pages = SeatPages {
        people: vec![
            Person {
                id: "merren".to_owned(),
                name: "Merren Flint".to_owned(),
                about: Some("A weathered tollhouse clerk eyeing the ledger.".to_owned()),
                portrait: Some("merren.webp".to_owned()),
            },
            Person {
                id: "corren".to_owned(),
                name: "Corren Vale".to_owned(),
                about: Some("A scarred road warden leaning by the hearth.".to_owned()),
                portrait: None,
            },
        ],
        ..SeatPages::default()
    };
    let lines = [
        StoryLine {
            id: 1,
            speaker: Some("Derren Pike".to_owned()),
            you: false,
            text: "Derren Pike — Melee attack — strikes across the table.".to_owned(),
        },
        StoryLine {
            id: 2,
            speaker: None,
            you: true,
            text: "Stand down before someone gets hurt.".to_owned(),
        },
    ];
    let default_ui = PagesUi::default();
    let input = PagesInput {
        pages: &pages,
        hero: "Rihanna",
        lines: &lines,
        faces: &[],
        ways: &[],
        looks: &[],
        talk_waiting: 0,
        mic: TalkMic::default(),
        called: None,
        clues: None,
        on_table: None,
        ui: &default_ui,
    };

    let drawn = panels(super::screens::TALK_PAGE, &input).expect("talk is a live page");
    assert!(
        !drawn
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Cards { .. })),
        "Talk must not bury the transcript under Block::Cards portrait tiles"
    );
    let talk = drawn.talk.as_ref().expect("Talk builds a TalkPanel");
    assert_eq!(talk.room_action, Some(PageTap::Address(None).action()));
    assert!(talk.is_room_addressed());
    assert_eq!(talk.addressing_text(), "Speaking to the room");
    assert_eq!(talk.cast.len(), 2);
    assert_eq!(talk.cast[0].name, "Merren Flint");
    assert_eq!(talk.cast[0].known_as, None);
    assert_eq!(
        talk.cast[0].action,
        Some(PageTap::Address(Some("merren".to_owned())).action())
    );
    assert!(!talk.cast[0].selected);
    assert_eq!(talk.thread.len(), 2);

    let addressed_ui = PagesUi {
        addressing: Some("merren".to_owned()),
        ..PagesUi::default()
    };
    let addressed = panels(
        super::screens::TALK_PAGE,
        &PagesInput {
            ui: &addressed_ui,
            ..input
        },
    )
    .expect("addressed talk page");
    let talk = addressed.talk.expect("Talk builds a TalkPanel");
    assert!(!talk.is_room_addressed());
    assert!(talk.is_member_addressed(&talk.cast[0]));
    assert!(!talk.is_member_addressed(&talk.cast[1]));
    assert_eq!(talk.addressing_text(), "Speaking to Merren Flint");
}

#[test]
fn phone_css_keeps_talk_cast_horizontal_transcript_unclipped_and_wait_banner_wrapped() {
    let css = include_str!("../../../../assets/playground/phone.css");
    assert!(
        !css.contains("prefers-reduced-motion"),
        "phone.css must never contain prefers-reduced-motion"
    );
    assert!(
        !css.contains(".ph-cast { flex-wrap: wrap;"),
        "Talk cast strip must stay a single-row horizontal scrollable strip"
    );
    assert!(css.contains("flex-wrap: nowrap;"));
    assert!(css.contains(".ph-sample[data-live-page=\"talk\"] .ph-thread"));
    assert!(css.contains("min-height: 160px;"));
    assert!(css.contains(".ph-wait-banner-text"));
    assert!(css.contains("-webkit-line-clamp: 2;"));
    let banner_block = css
        .split(".ph-wait-banner {")
        .nth(1)
        .and_then(|rest| rest.split('}').next())
        .expect("phone.css defines .ph-wait-banner");
    assert!(
        !banner_block.contains("white-space: nowrap"),
        ".ph-wait-banner must wrap instead of clipping on one line"
    );
}

#[test]
fn roll_tab_renders_roll_initiative_button_when_live_and_hides_it_when_battle_active() {
    use super::sheet::{
        InitiativeCard, InitiativeState, ROLL_INITIATIVE_ACTION, roll_page_with_initiative,
    };
    use super::wire::{HeroSheetView, SheetAbility, SheetSkill};

    let pages = SeatPages {
        sheet: Some(HeroSheetView {
            species: "Human".to_owned(),
            class: "Fighter".to_owned(),
            background: "Soldier".to_owned(),
            alignment: "Neutral Good".to_owned(),
            level: 3,
            hit_points: 28,
            current_hp: Some(28),
            temp_hp: 0,
            armor_class: 16,
            armor_note: "Chain Shirt".to_owned(),
            initiative: 2,
            speed_feet: Some(30),
            size: Some("Medium".to_owned()),
            proficiency_bonus: 2,
            passive_perception: 12,
            abilities: vec![SheetAbility {
                key: "str".to_owned(),
                roll_key: "strength".to_owned(),
                name: "Strength".to_owned(),
                score: 16,
                modifier: 3,
                save: 5,
                save_proficient: true,
            }],
            skills: vec![SheetSkill {
                key: "athletics".to_owned(),
                name: "Athletics".to_owned(),
                ability: "Strength".to_owned(),
                bonus: 5,
                source: Some("Fighter".to_owned()),
                expertise: false,
                disadvantage: None,
            }],
            attacks: Vec::new(),
            features: Vec::new(),
            feats: Vec::new(),
            languages: vec!["Common".to_owned()],
            tools: Vec::new(),
            equipment: Vec::new(),
            coins_gp: 10,
            hit_dice: Some("3 of 3 d10".to_owned()),
            uses: Vec::new(),
            spellcasting: None,
            backstory: Default::default(),
            base_backstory: Default::default(),
            revision: 0,
            account_id: None,
            pack: Default::default(),
            marks: Vec::new(),
        }),
        ..SeatPages::default()
    };

    // Live and not in battle -> renders enabled primary "Roll Initiative" button at top of Roll.
    let ready_card =
        InitiativeCard::for_live_play(true, &InitiativeState::Ready).expect("live initiative card");
    let ready_panels = roll_page_with_initiative(&pages, None, None, Some(&ready_card));
    assert!(ready_panels.blocks.iter().any(|block| matches!(
        block,
        Block::Buttons { buttons } if buttons.iter().any(|btn| {
            btn.label == "Roll Initiative"
                && btn.enabled
                && btn.action.as_deref() == Some(ROLL_INITIATIVE_ACTION)
        })
    )));

    // Rolling -> disables button and shows "Rolling initiative...".
    let rolling_card =
        InitiativeCard::for_live_play(true, &InitiativeState::Rolling).expect("rolling card");
    let rolling_panels = roll_page_with_initiative(&pages, None, None, Some(&rolling_card));
    assert!(rolling_panels.blocks.iter().any(|block| matches!(
        block,
        Block::Buttons { buttons } if buttons.iter().any(|btn| {
            btn.label == "Rolling initiative..." && !btn.enabled && btn.action.is_none()
        })
    )));

    // Battle already active -> hides launch button and shows "Battle in progress" notice.
    let active_card =
        InitiativeCard::for_live_play(true, &InitiativeState::InBattle).expect("in-battle card");
    let active_panels = roll_page_with_initiative(&pages, None, None, Some(&active_card));
    assert!(
        !active_panels
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Buttons { .. })),
        "launch button must be hidden while a 3D battle is active"
    );
    assert!(active_panels.blocks.iter().any(|block| matches!(
        block,
        Block::Notice { text, .. } if text == "Battle in progress"
    )));

    // Launch failure -> keeps button enabled for retry and surfaces status notice.
    let failed_card = InitiativeCard::for_live_play(
        true,
        &InitiativeState::Failed("Could not start 3D battle: unreachable".to_owned()),
    )
    .expect("failed card");
    let failed_panels = roll_page_with_initiative(&pages, None, None, Some(&failed_card));
    assert!(failed_panels.blocks.iter().any(|block| matches!(
        block,
        Block::Notice { text, .. } if text.contains("unreachable")
    )));
}

#[test]
fn clue_tap_actions_round_trip_cleanly() {
    use super::screens::ClueTap;

    let taps = [
        ClueTap::Inspect {
            clue_id: "harbour_ledger".to_owned(),
            image_index: 2,
        },
        ClueTap::CloseInspect,
        ClueTap::ShowOnTv("harbour_ledger".to_owned()),
        ClueTap::TakeOffTv,
        ClueTap::ToggleSelect("harbour_ledger".to_owned()),
        ClueTap::CombineSelected,
        ClueTap::CancelCombine,
        ClueTap::ConfirmDelete("harbour_ledger".to_owned()),
        ClueTap::CancelDelete,
        ClueTap::Delete("harbour_ledger".to_owned()),
        ClueTap::Restore("harbour_ledger".to_owned()),
        ClueTap::DismissUndo,
        ClueTap::Illustrate("harbour_ledger".to_owned()),
    ];
    for tap in taps {
        assert_eq!(ClueTap::from_action(&tap.action()), Some(tap));
    }
    assert_eq!(ClueTap::from_action("pages:clue-seal"), None);
    assert_eq!(ClueTap::from_action("seat:clue:delete:"), None);
    assert_eq!(ClueTap::from_action("seat:clue:inspect:0:"), None);
}

#[test]
fn phone_clues_tab_renders_combine_delete_undo_and_multi_image_gallery_controls() {
    use super::screens::{ClueTabUi, ClueTap, build_clues_tab};

    let board = ClueBoard {
        notes: vec![
            ClueNote {
                id: "wax_seal".to_owned(),
                name: "Broken Wax Seal".to_owned(),
                detail: "Stamped with a twin-serpent crest.".to_owned(),
                worked_out: false,
                picture: Some("clue-wax-1.png".to_owned()),
                pictures: vec!["clue-wax-2.png".to_owned(), "clue-wax-3.png".to_owned()],
            },
            ClueNote {
                id: "ledger_page".to_owned(),
                name: "Harbour Ledger".to_owned(),
                detail: "Midnight cargo scraped out.".to_owned(),
                worked_out: false,
                picture: None,
                pictures: Vec::new(),
            },
        ],
    };

    // Selecting 2 clues reveals the Combine action bar; confirming delete swaps that card's action
    // to Delete; inspecting the 3-image clue populates gallery prev/next & thumbnail switchers.
    let ui = ClueTabUi {
        selected: vec!["wax_seal".to_owned(), "ledger_page".to_owned()],
        combine_title: "Smuggler Conspiracy".to_owned(),
        confirm_delete: Some("ledger_page".to_owned()),
        last_deleted: Some(("old_rumor".to_owned(), "Dockhand Rumor".to_owned())),
        illustrating: Vec::new(),
        inspecting: Some(("wax_seal".to_owned(), 1)),
        busy: false,
        notice: None,
        problem: None,
    };

    let view = build_clues_tab(Some(&board), Some("wax_seal"), &ui);
    assert_eq!(view.cards.len(), 2);
    // Board order is newest first: ledger_page, then wax_seal.
    assert_eq!(view.cards[0].id, "ledger_page");
    assert!(view.cards[0].confirming_delete);
    assert_eq!(
        view.cards[0].delete_action,
        ClueTap::Delete("ledger_page".to_owned()).action()
    );
    assert!(view.cards[0].can_illustrate);

    assert_eq!(view.cards[1].id, "wax_seal");
    assert_eq!(view.cards[1].pictures.len(), 3);
    assert!(view.cards[1].on_table);
    assert!(
        !view.cards[1].can_illustrate,
        "3 pictures reaches per-clue generate cap"
    );

    let bar = view.combine_bar.expect("2 selected clues show combine bar");
    assert_eq!(bar.count, 2);
    assert_eq!(bar.title_draft, "Smuggler Conspiracy");
    assert_eq!(bar.combine_action, ClueTap::CombineSelected.action());
    assert_eq!(bar.cancel_action, ClueTap::CancelCombine.action());

    let (undo_title, undo_action, dismiss_action) = view.undo_banner.expect("undo banner shown");
    assert_eq!(undo_title, "Dockhand Rumor");
    assert_eq!(
        undo_action,
        ClueTap::Restore("old_rumor".to_owned()).action()
    );
    assert_eq!(dismiss_action, ClueTap::DismissUndo.action());

    let modal = view.modal.expect("multi-image clue opens gallery modal");
    assert_eq!(modal.clue_id, "wax_seal");
    assert_eq!(modal.active_index, 1);
    assert_eq!(modal.pictures.len(), 3);
    assert_eq!(modal.thumb_actions.len(), 3);
    assert_eq!(
        modal.previous_action,
        Some(
            ClueTap::Inspect {
                clue_id: "wax_seal".to_owned(),
                image_index: 0,
            }
            .action()
        )
    );
    assert_eq!(
        modal.next_action,
        Some(
            ClueTap::Inspect {
                clue_id: "wax_seal".to_owned(),
                image_index: 2,
            }
            .action()
        )
    );
}

#[test]
fn more_host_controls_exposes_three_pill_visual_mode_selector_only_for_host() {
    use super::screens::live_more_host_controls;
    use crate::scene::VisualDisplayMode;
    use crate::seat::screen::SeatTap;

    assert!(
        live_more_host_controls(false, VisualDisplayMode::FullFrame).is_empty(),
        "non-host players must not see host visual mode controls"
    );

    let groups = live_more_host_controls(true, VisualDisplayMode::CollagePip);
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(group.heading, "Host controls");
    assert_eq!(group.label, "TV display mode");
    assert_eq!(group.options.len(), 3);
    assert_eq!(
        group.options[0].action,
        SeatTap::VisualMode(VisualDisplayMode::FullFrame).action()
    );
    assert!(!group.options[0].active);
    assert_eq!(
        group.options[1].action,
        SeatTap::VisualMode(VisualDisplayMode::CollagePip).action()
    );
    assert!(group.options[1].active);
    assert_eq!(
        group.options[2].action,
        SeatTap::VisualMode(VisualDisplayMode::CollageStrip).action()
    );
    assert!(!group.options[2].active);
}

#[test]
fn table_waits_banner_preserves_asker_name_and_skips_active_page() {
    use super::screens::TableWaits;

    let waits = TableWaits {
        ask: Some("How does Rihanna answer Derren Pike?".to_owned()),
        roll: None,
    };
    assert!(waits.banner("act").is_none());
    let banner = waits.banner("talk").expect("wait strip on non-Act page");
    assert_eq!(banner.text, "Your turn — answer Derren Pike");
    assert!(banner.text.contains("Derren Pike"));

    let roll_waits = TableWaits {
        ask: None,
        roll: Some("Persuasion check".to_owned()),
    };
    let roll_banner = roll_waits.banner("talk").expect("roll banner on Talk");
    assert_eq!(roll_banner.text, "Roll called: Persuasion check");
    assert!(roll_waits.banner("roll").is_none());
}

#[test]
fn compute_confirm_model_enforces_pilot_cap_and_explains_overflow() {
    use super::screens::{
        SESSION_COMPUTE_AUTH_CENTS, SESSION_COMPUTE_CAP_MICRO_USD, compute_confirm_model,
    };

    let ok = compute_confirm_model(
        SESSION_COMPUTE_AUTH_CENTS,
        12_500_000,
        SESSION_COMPUTE_CAP_MICRO_USD,
    );
    assert!(ok.can_authorize);
    assert_eq!(ok.amount_text, "$5.00");
    assert_eq!(ok.balance_text, "$12.50");
    assert_eq!(ok.cap_text, "$500.00");
    assert_eq!(ok.authorize_label, "Authorize $5.00");
    assert!(ok.disabled_reason.is_none());

    let over = compute_confirm_model(
        SESSION_COMPUTE_AUTH_CENTS,
        498_000_000,
        SESSION_COMPUTE_CAP_MICRO_USD,
    );
    assert!(!over.can_authorize);
    assert_eq!(over.balance_text, "$498.00");
    assert!(
        over.disabled_reason
            .as_deref()
            .is_some_and(|r| r.contains("$500.00") && r.contains("cap")),
        "over-cap confirmation must disable Authorize and explain why: {:?}",
        over.disabled_reason
    );
}
