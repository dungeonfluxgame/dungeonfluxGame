//! The phone's seat machine: it follows the host's answers and ignores what a state does not take.

use crate::look::wire::HeroPack;
use crate::seat::wire::{
    FriendCard, HelloReply, HeroCard, JoinStatus, PlayerKind, RoomReply, RoomState, SeatCard,
    SeatErrorKind, SeatIntentReply,
};
use crate::seat::{HeroPickerPanel, RefusedReason, SeatEvent, SeatMachine, SeatPoll, SeatState};

fn card(seat: u64, kind: PlayerKind) -> SeatCard {
    SeatCard {
        seat,
        name: "Mara".to_owned(),
        kind,
        hero: None,
        hero_locked: false,
        plays: None,
    }
}

/// The seat once its player chose hero 4 for it and locked in its look.
fn with_hero(seat: SeatCard) -> SeatCard {
    SeatCard {
        hero: Some(4),
        hero_locked: true,
        ..seat
    }
}

fn room(state: RoomState) -> RoomReply {
    RoomReply {
        adventure: Some("The Sunken Bell".to_owned()),
        picture: None,
        players: Vec::new(),
        state,
    }
}

fn friends() -> Vec<FriendCard> {
    vec![FriendCard {
        id: 1,
        name: "Danny".to_owned(),
    }]
}

fn at_who_are_you() -> SeatMachine {
    let mut machine = SeatMachine::default();
    assert!(machine.apply(SeatEvent::RoomLoaded(room(RoomState::Gathering))));
    assert!(machine.apply(SeatEvent::HelloAnswered(HelloReply::Unknown {
        friends: friends()
    })));
    machine
}

#[test]
fn a_new_phone_goes_from_the_room_to_who_are_you_and_a_guest_join_leads_to_the_hero_list() {
    let mut machine = at_who_are_you();
    assert_eq!(machine.state(), &SeatState::WhoAreYou);
    assert_eq!(machine.friends(), friends().as_slice());
    assert!(machine.apply(SeatEvent::ChoseGuest));
    assert!(machine.apply(SeatEvent::JoinAnswered(JoinStatus::Seated {
        seat: card(2, PlayerKind::Guest)
    })));
    assert_eq!(
        machine.state(),
        &SeatState::ChooseHero {
            seat: card(2, PlayerKind::Guest),
            heroes: None
        }
    );
    assert_eq!(machine.poll(), Some(SeatPoll::Heroes));
}

#[test]
fn a_phone_whose_seat_has_a_hero_goes_straight_to_seated_and_waits_for_its_view() {
    let mut machine = SeatMachine::default();
    assert!(machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
        seat: with_hero(card(3, PlayerKind::Guest))
    })));
    assert_eq!(machine.state().key(), "seated");
    assert_eq!(machine.poll(), Some(SeatPoll::SeatView));
}

#[test]
fn a_hero_chosen_but_not_locked_in_returns_to_the_look_studio_on_hello_and_on_continue() {
    let unlocked = SeatCard {
        hero: Some(3),
        ..card(1, PlayerKind::Guest)
    };
    let mut machine = SeatMachine::default();
    machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
        seat: unlocked.clone(),
    }));
    assert_eq!(machine.state().key(), "creation");
    let mut returning = SeatMachine::default();
    returning.apply(SeatEvent::HelloAnswered(HelloReply::Returning {
        seat: unlocked.clone(),
        friends: Vec::new(),
    }));
    returning.apply(SeatEvent::JoinAnswered(JoinStatus::Seated {
        seat: unlocked,
    }));
    assert_eq!(returning.state().key(), "creation");
    assert_eq!(
        returning.poll(),
        None,
        "the studio follows the host itself; the seat asks nothing"
    );
}

#[test]
fn a_key_the_host_lost_while_making_a_hero_returns_to_who_are_you() {
    let unlocked = SeatCard {
        hero: Some(3),
        ..card(1, PlayerKind::Guest)
    };
    let mut machine = SeatMachine::default();
    machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
        seat: unlocked,
    }));
    assert_eq!(machine.state().key(), "creation");
    assert!(machine.apply(SeatEvent::Refused {
        kind: Some(SeatErrorKind::UnknownKey),
        message: "join again".to_owned(),
    }));
    assert_eq!(machine.state().key(), "who_are_you");
    assert_eq!(machine.returning(), None);
}

#[test]
fn a_seated_player_with_no_hero_chosen_returns_to_your_hero_before_the_lobby() {
    let mut machine = SeatMachine::default();
    machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
        seat: card(2, PlayerKind::Guest),
    }));
    assert_eq!(machine.state().key(), "choose_hero");
}

#[test]
fn continue_as_from_who_are_you_returns_to_the_table_without_the_hero_list() {
    let mut machine = SeatMachine::default();
    machine.apply(SeatEvent::HelloAnswered(HelloReply::Returning {
        seat: card(3, PlayerKind::Friend),
        friends: Vec::new(),
    }));
    assert_eq!(machine.returning(), Some(&card(3, PlayerKind::Friend)));
    assert!(machine.apply(SeatEvent::JoinAnswered(JoinStatus::Seated {
        seat: with_hero(card(3, PlayerKind::Friend))
    })));
    assert_eq!(machine.state().key(), "seated");
}

#[test]
fn a_friend_waits_for_approval_and_follows_the_hosts_answer() {
    let mut machine = at_who_are_you();
    machine.apply(SeatEvent::ChoseFriend);
    assert!(
        machine.apply(SeatEvent::JoinAnswered(JoinStatus::AwaitingApproval {
            request: 7
        }))
    );
    assert_eq!(machine.poll(), Some(SeatPoll::JoinStatus));
    assert!(
        machine.apply(SeatEvent::JoinAnswered(JoinStatus::AwaitingApproval {
            request: 7
        }))
    );
    assert!(machine.apply(SeatEvent::JoinAnswered(JoinStatus::Refused)));
    assert_eq!(machine.state(), &SeatState::Refused(RefusedReason::ByHost));
}

#[test]
fn signing_in_shows_the_hosts_refusal_and_back_returns_to_who_are_you() {
    let mut machine = at_who_are_you();
    machine.apply(SeatEvent::ChoseSignIn);
    assert!(machine.apply(SeatEvent::Refused {
        kind: Some(SeatErrorKind::AccountsNotAvailable),
        message: "signing in comes later on this table".to_owned(),
    }));
    assert_eq!(
        machine.state(),
        &SeatState::SigningIn {
            answer: Some("signing in comes later on this table".to_owned())
        }
    );
    assert!(machine.apply(SeatEvent::Back));
    assert_eq!(machine.state(), &SeatState::WhoAreYou);
}

#[test]
fn the_phone_never_seats_itself_a_join_answer_out_of_turn_is_ignored() {
    let mut machine = SeatMachine::default();
    assert!(!machine.apply(SeatEvent::JoinAnswered(JoinStatus::Seated {
        seat: card(1, PlayerKind::Guest)
    })));
    assert_eq!(machine.state(), &SeatState::Room);
    let mut guest = at_who_are_you();
    guest.apply(SeatEvent::ChoseGuest);
    assert!(
        !guest.apply(SeatEvent::JoinAnswered(JoinStatus::AwaitingApproval {
            request: 1
        }))
    );
    assert_eq!(guest.state(), &SeatState::Guest);
}

#[test]
fn a_refused_name_stays_on_the_screen_with_the_hosts_sentence() {
    let mut machine = at_who_are_you();
    machine.apply(SeatEvent::ChoseGuest);
    machine.apply(SeatEvent::Refused {
        kind: Some(SeatErrorKind::InvalidName),
        message: "a name is letters".to_owned(),
    });
    assert_eq!(machine.state(), &SeatState::Guest);
    assert_eq!(machine.problem(), Some("a name is letters"));
}

#[test]
fn a_full_table_a_started_game_and_a_closed_room_end_the_way_in() {
    for (kind, expected) in [
        (
            SeatErrorKind::TableFull,
            SeatState::Refused(RefusedReason::TableFull),
        ),
        (
            SeatErrorKind::GameStarted,
            SeatState::Refused(RefusedReason::GameStarted),
        ),
        (SeatErrorKind::TableClosed, SeatState::RoomEnded),
    ] {
        let mut machine = at_who_are_you();
        machine.apply(SeatEvent::ChoseGuest);
        machine.apply(SeatEvent::Refused {
            kind: Some(kind),
            message: String::new(),
        });
        assert_eq!(machine.state(), &expected, "{kind:?}");
    }
    let mut closed = SeatMachine::default();
    closed.apply(SeatEvent::RoomLoaded(room(RoomState::Closed)));
    assert_eq!(closed.state(), &SeatState::RoomNotOpen);
}

#[test]
fn a_table_not_open_and_one_that_ended_each_say_so_and_name_no_recovery_a_phone_cannot_make() {
    let mut closed = SeatMachine::default();
    closed.apply(SeatEvent::RoomLoaded(room(RoomState::Closed)));
    let screen = crate::seat::screen::screen_of(&closed).expect("a screen");
    let words = format!("{:?} {:?}", screen.heading, screen.lead).to_lowercase();
    assert!(words.contains("isn't open yet"), "{words}");
    assert!(words.contains("website"), "{words}");
    assert!(!words.contains("ask the host"), "{words}");

    // A table that ended under the phone is not "not open yet".
    let mut ended = at_who_are_you();
    ended.apply(SeatEvent::ChoseGuest);
    ended.apply(SeatEvent::Refused {
        kind: Some(SeatErrorKind::TableClosed),
        message: String::new(),
    });
    assert_eq!(ended.state(), &SeatState::RoomEnded);
    let screen = crate::seat::screen::screen_of(&ended).expect("a screen");
    let words = format!("{:?} {:?}", screen.heading, screen.lead).to_lowercase();
    assert!(words.contains("has ended"), "{words}");
    assert!(
        !words.contains("ask the host") && !words.contains("isn't open yet"),
        "{words}"
    );
}

#[test]
fn a_fresh_phone_whose_room_cannot_be_read_is_told_so_and_not_that_the_table_never_opened() {
    // The host could not read the table: the phone keeps finding it and says the ask failed.
    let mut unread = SeatMachine::default();
    unread.apply(SeatEvent::Refused {
        kind: Some(SeatErrorKind::Engine),
        message: "That didn't reach the table; try again.".to_owned(),
    });
    assert_eq!(unread.state(), &SeatState::Room);
    let screen = crate::seat::screen::screen_of(&unread).expect("a screen");
    let notice = screen.notice.expect("the failed read is said");
    assert!(notice.text.contains("didn't reach the table"), "{notice:?}");
    let words = format!("{:?} {:?}", screen.heading, screen.lead).to_lowercase();
    assert!(!words.contains("isn't open yet"), "{words}");
    // A table that ran and stopped, met by a fresh phone, has ended.
    let mut ended = SeatMachine::default();
    ended.apply(SeatEvent::Refused {
        kind: Some(SeatErrorKind::TableClosed),
        message: String::new(),
    });
    assert_eq!(ended.state(), &SeatState::RoomEnded);
}

#[test]
fn a_hero_from_the_list_seats_the_player_and_make_a_new_hero_leads_to_creation() {
    let hero = HeroCard {
        id: 4,
        name: "Vix".to_owned(),
        species: "elf".to_owned(),
        class: "fighter".to_owned(),
        portrait: None,
        pack: HeroPack {
            headshot: crate::look::wire::PackStatus::Ready {
                picture: "vix-headshot.png".to_owned(),
            },
            ..HeroPack::default()
        },
        last_played_ms: None,
        chronicle: Vec::new(),
        carry_over: Default::default(),
        account_id: None,
        fears_and_scars: Vec::new(),
    };
    let mut machine = at_who_are_you();
    machine.apply(SeatEvent::ChoseGuest);
    machine.apply(SeatEvent::JoinAnswered(JoinStatus::Seated {
        seat: card(1, PlayerKind::Guest),
    }));
    machine.apply(SeatEvent::HeroesLoaded(vec![hero]));
    let list = crate::seat::screen::screen_of(&machine).expect("the hero list");
    assert_eq!(
        list.cards[0].card.explain.as_deref(),
        Some("Elf \u{b7} Fighter")
    );
    assert_eq!(list.cards[0].picture.as_deref(), Some("vix-headshot.png"));
    let mut creating = machine.clone();
    assert!(
        !machine.apply(SeatEvent::HeroChosen(card(1, PlayerKind::Guest))),
        "only the host's record of a chosen hero seats the player"
    );
    assert!(machine.apply(SeatEvent::HeroChosen(with_hero(card(1, PlayerKind::Guest)))));
    assert_eq!(machine.state().key(), "seated");
    assert!(creating.apply(SeatEvent::MakeHero));
    assert_eq!(creating.state().key(), "creation");
}

#[test]
fn leaving_the_table_returns_to_who_are_you_without_continue_as() {
    let mut machine = SeatMachine::default();
    machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
        seat: with_hero(card(2, PlayerKind::Guest)),
    }));
    assert!(machine.apply(SeatEvent::IntentAnswered(SeatIntentReply::Left)));
    assert_eq!(machine.state(), &SeatState::WhoAreYou);
    assert_eq!(machine.returning(), None);
}

mod screens {
    use super::*;
    use crate::phone_kit::shell::ButtonKind;
    use crate::seat::screen::{SeatTap, screen_of};
    use crate::seat::wire::{DayEnd, LobbyStep, SeatView, TablePlayer, TableStage};

    fn player(name: &str, present: bool, ready: bool, you: bool) -> TablePlayer {
        TablePlayer {
            seat: 0,
            name: name.to_owned(),
            present,
            ready,
            you,
            hero: None,
        }
    }

    fn lobby_view(ready: bool) -> SeatView {
        SeatView {
            revision: 3,
            stage: TableStage::Gathering,
            ready,
            can_toggle_ready: true,
            can_start: true,
            players: vec![
                player("Mara", true, ready, true),
                player("Danny", true, false, false),
                player("Vix", false, false, false),
            ],
            ask: None,
            active_hero: None,
            resolving_action: false,
            story: None,
            day_end: None,
            start_problem: None,
            talk_waiting: 0,
            stt: Default::default(),
            notice: None,
            pending_roll: None,
            last_roll: None,
            answered_by: None,
            room_private: false,
            is_host: true,
            host_name: Some("Mara".to_owned()),
            tv_screen: Default::default(),
            host_step: Default::default(),
            story_offers: None,
            story_state: Default::default(),
            story_draft: None,
            saved_adventures: Vec::new(),
            active_battle: None,
            pending_chronicle: None,
            session_pool: None,
            party_profiles: Vec::new(),
            visual_mode: Default::default(),
        }
    }

    fn seated() -> SeatMachine {
        let mut machine = SeatMachine::default();
        machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
            seat: with_hero(card(1, PlayerKind::Guest)),
        }));
        machine
    }

    #[test]
    fn every_tap_reads_back_from_its_action() {
        for tap in [
            SeatTap::Continue,
            SeatTap::Guest,
            SeatTap::Friend,
            SeatTap::SignIn,
            SeatTap::Back,
            SeatTap::JoinGuest,
            SeatTap::PickFriend(12),
            SeatTap::PlayHero(3),
            SeatTap::MakeHero,
            SeatTap::SwitchHero,
            SeatTap::Act(LobbyStep::Ready),
            SeatTap::Act(LobbyStep::Leave),
            SeatTap::Retry,
            SeatTap::Roll,
            SeatTap::EnterCode,
            SeatTap::ScanQr,
            SeatTap::CancelScanQr,
            SeatTap::RoomPrivacy(true),
            SeatTap::RoomPrivacy(false),
            SeatTap::ChronicleKeepAll,
            SeatTap::ChronicleKeepStory,
            SeatTap::ChronicleDiscard,
            SeatTap::OpenHeroManage(4),
            SeatTap::OpenHeroImport,
            SeatTap::CloseHeroPanel,
            SeatTap::ImportHero,
            SeatTap::ExportHero(4),
            SeatTap::RenameHero(4),
            SeatTap::DeleteHero(4),
            SeatTap::LinkHeroAccount(4),
            SeatTap::ContributePool(500),
            SeatTap::InspectHero(4),
            SeatTap::CloseHeroInspect,
        ] {
            assert_eq!(SeatTap::from_action(&tap.action()), Some(tap), "{tap:?}");
        }
        assert_eq!(SeatTap::from_action("toggle:sound"), None);
    }

    #[test]
    fn lobby_keeps_at_the_table_lead_clean_and_offers_contribute_button_for_every_player() {
        for is_host in [true, false] {
            let mut machine = seated();
            let mut view = lobby_view(false);
            view.is_host = is_host;
            view.session_pool = Some(crate::seat::wire::SessionPoolSummary {
                balance_micro_usd: 12_500_000,
                total_contributed_micro_usd: 15_000_000,
                total_billed_micro_usd: 2_500_000,
                profit_margin_bps: 2_000,
                enforced: true,
            });
            machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
            let screen = screen_of(&machine).expect("lobby screen");
            assert!(
                screen
                    .lead
                    .as_deref()
                    .is_some_and(|lead| !lead.contains("Session pool:")),
                "At the table lead must omit Session pool balance copy, got {:?}",
                screen.lead
            );
            assert!(
                screen
                    .buttons
                    .iter()
                    .any(|b| b.tap == SeatTap::AskContributePool),
                "every player (is_host={is_host}) must open the Shared Session Compute \
                 Authorization confirmation sheet"
            );
            assert!(
                screen
                    .buttons
                    .iter()
                    .all(|b| !b.label.to_ascii_lowercase().contains("session pool")),
                "lobby buttons must use Shared Session Compute Authorization framing, never \
                 'session pool'"
            );
            assert_eq!(screen.session_pool_micro_usd, Some(12_500_000));
            assert!(machine.apply(SeatEvent::AskConfirm(
                crate::phone_kit::nav::MoreConfirm::ComputeAuth
            )));
            assert_eq!(
                screen_of(&machine).expect("confirm screen").confirm,
                Some(crate::phone_kit::nav::MoreConfirm::ComputeAuth)
            );
            assert!(machine.apply(SeatEvent::CancelConfirm));
            assert_eq!(screen_of(&machine).expect("cleared confirm").confirm, None);
        }
    }

    #[test]
    fn post_run_pending_chronicle_offers_keep_story_loot_and_never_happened() {
        let mut machine = seated();
        let mut view = lobby_view(false);
        view.pending_chronicle = Some(Box::new(crate::seat::wire::PendingChronicleOffer {
            hero_id: 4,
            adventure_id: "bell-before-dusk".to_owned(),
            title: "The Bell Before Dusk".to_owned(),
            summary: "Completed The Bell Before Dusk, uncovering 3 key clues along the way."
                .to_owned(),
            earned_carry_over: crate::seat::wire::HeroCarryOver {
                gold_cp: 10_000,
                xp: 0,
                items: vec![crate::seat::wire::CarriedItem {
                    item_id: "healing-potion".to_owned(),
                    name: "Potion of Healing".to_owned(),
                    qty: 1,
                }],
            },
            fears_and_scars: vec!["Wary of rising river tides".to_owned()],
        }));
        machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
        let screen = screen_of(&machine).expect("post-run chronicle screen");
        assert_eq!(
            screen.heading.as_deref(),
            Some("Remember The Bell Before Dusk?")
        );
        let taps: Vec<SeatTap> = screen.buttons.iter().map(|b| b.tap).collect();
        assert_eq!(
            taps,
            vec![
                SeatTap::ChronicleKeepAll,
                SeatTap::ChronicleKeepStory,
                SeatTap::ChronicleDiscard,
            ]
        );
    }

    #[test]
    fn lobby_privacy_button_toggles_label_and_tap() {
        let mut machine = seated();
        machine.apply(SeatEvent::ViewLoaded(Box::new(lobby_view(false))));
        let public_screen = screen_of(&machine).expect("a lobby screen");
        let public_toggle = public_screen
            .buttons
            .iter()
            .find(|btn| matches!(btn.tap, SeatTap::RoomPrivacy(_)))
            .expect("privacy toggle button");
        assert_eq!(public_toggle.label, "Hide join code (streaming)");
        assert_eq!(public_toggle.tap, SeatTap::RoomPrivacy(true));

        let mut private_view = lobby_view(false);
        private_view.room_private = true;
        machine.apply(SeatEvent::ViewLoaded(Box::new(private_view)));
        let private_screen = screen_of(&machine).expect("a lobby screen");
        let private_toggle = private_screen
            .buttons
            .iter()
            .find(|btn| matches!(btn.tap, SeatTap::RoomPrivacy(_)))
            .expect("privacy toggle button");
        assert_eq!(private_toggle.label, "Show join code & QR");
        assert_eq!(private_toggle.tap, SeatTap::RoomPrivacy(false));
    }

    #[test]
    fn the_lobby_offers_start_and_privacy_to_the_host_and_a_waiting_line_to_the_rest() {
        let ready_view = |is_host: bool, host_name: Option<&str>| {
            let mut view = lobby_view(true);
            for player in &mut view.players {
                player.ready = true;
            }
            view.is_host = is_host;
            view.can_start = is_host;
            view.host_name = host_name.map(str::to_owned);
            view
        };
        let taps_of = |view: SeatView| {
            let mut machine = seated();
            machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
            let screen = screen_of(&machine).expect("a lobby screen");
            let taps: Vec<SeatTap> = screen.buttons.iter().map(|button| button.tap).collect();
            (taps, screen.lead.unwrap_or_default())
        };
        let (host_taps, _) = taps_of(ready_view(true, Some("Mara")));
        assert!(host_taps.contains(&SeatTap::Act(LobbyStep::Start)));
        assert!(host_taps.contains(&SeatTap::RoomPrivacy(true)));
        let (taps, lead) = taps_of(ready_view(false, Some("Mara")));
        assert!(!taps.contains(&SeatTap::Act(LobbyStep::Start)));
        assert!(!taps.contains(&SeatTap::RoomPrivacy(true)));
        assert!(
            lead.contains("Waiting for Mara to start the game"),
            "{lead}"
        );
        let (_, lead) = taps_of(ready_view(false, None));
        assert!(lead.contains("Waiting for the host to join"), "{lead}");
    }

    #[test]
    fn who_are_you_offers_continue_as_first_when_the_key_holds_a_seat() {
        let mut machine = SeatMachine::default();
        machine.apply(SeatEvent::HelloAnswered(HelloReply::Returning {
            seat: card(2, PlayerKind::Guest),
            friends: Vec::new(),
        }));
        let screen = screen_of(&machine).expect("a join screen");
        assert_eq!(screen.cards[0].card.label, "Continue as Mara");
        assert_eq!(screen.cards[0].tap, SeatTap::Continue);
        let taps: Vec<_> = screen.cards.iter().map(|card| card.tap).collect();
        assert_eq!(
            taps,
            [
                SeatTap::Continue,
                SeatTap::Guest,
                SeatTap::Friend,
                SeatTap::SignIn
            ]
        );
    }

    #[test]
    fn the_seated_lobby_shows_who_is_here_the_ready_toggle_and_leave() {
        let mut machine = seated();
        machine.apply(SeatEvent::ViewLoaded(Box::new(lobby_view(false))));
        let screen = screen_of(&machine).expect("the lobby screen");
        let others: Vec<&str> = screen.table.iter().map(|card| card.name.as_str()).collect();
        assert_eq!(
            others,
            ["Danny", "Vix"],
            "the others at the table; Mara is this phone"
        );
        assert_eq!(
            screen.buttons.last().map(|btn| btn.tap),
            Some(SeatTap::Act(LobbyStep::Ready))
        );
        assert!(
            screen
                .buttons
                .iter()
                .any(|btn| btn.tap == SeatTap::AskLeave && btn.kind == ButtonKind::Danger)
        );
        machine.apply(SeatEvent::ViewLoaded(Box::new(lobby_view(true))));
        let ready = screen_of(&machine).expect("the lobby screen");
        assert_eq!(
            ready.buttons.last().map(|btn| btn.tap),
            Some(SeatTap::Act(LobbyStep::Unready))
        );
        assert!(
            ready
                .buttons
                .iter()
                .all(|button| button.tap != SeatTap::Act(LobbyStep::Start)),
            "Danny at the table is not ready, so no start is offered"
        );
        assert_eq!(ready.status.map(|pill| pill.text), Some("Ready".to_owned()));
    }

    #[test]
    fn after_a_day_the_lobby_says_how_it_ended_and_offers_ready_again() {
        let mut machine = seated();
        let mut view = lobby_view(false);
        view.day_end = Some(DayEnd::Finished);
        machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
        let screen = screen_of(&machine).expect("the lobby screen, not the day-over page");
        let notice = screen.notice.expect("how the day ended").text;
        assert!(notice.starts_with("The day is over."), "{notice}");
        assert!(
            screen
                .buttons
                .iter()
                .any(|button| button.tap == SeatTap::Act(LobbyStep::Ready))
        );
    }

    #[test]
    fn the_lobby_counts_only_who_is_at_the_table_and_marks_the_others_away() {
        let mut machine = seated();
        machine.apply(SeatEvent::ViewLoaded(Box::new(lobby_view(true))));
        let screen = screen_of(&machine).expect("the lobby screen");
        assert_eq!(
            screen.lead.as_deref(),
            Some("Waiting for everyone to be ready: 1 of 2 ready.")
        );
        assert!(
            screen.table[1].away,
            "Vix holds a seat but is not at the table"
        );
    }

    #[test]
    fn with_everyone_at_the_table_ready_a_start_is_offered_and_an_away_player_does_not_hold_it_up()
    {
        let mut machine = seated();
        let mut view = lobby_view(true);
        view.players[1].ready = true;
        machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
        let screen = screen_of(&machine).expect("the lobby screen");
        assert_eq!(screen.lead.as_deref(), Some("Everyone is ready."));
        assert_eq!(
            screen.buttons.last().map(|btn| btn.label.as_str()),
            Some("Start Adventure")
        );
        assert_eq!(
            screen.buttons.last().map(|btn| btn.tap),
            Some(SeatTap::Act(LobbyStep::Start))
        );
    }

    #[test]
    fn until_the_first_seat_view_arrives_the_phone_stays_on_the_loading_screen() {
        let screen = screen_of(&seated()).expect("a loading screen, never the play page");
        assert!(screen.loading.is_some());
    }

    #[test]
    fn once_the_table_moves_on_from_the_lobby_no_join_screen_is_shown() {
        let mut machine = seated();
        let mut view = lobby_view(false);
        view.stage = TableStage::Playing;
        machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
        assert_eq!(screen_of(&machine), None);
    }

    #[test]
    fn every_state_but_the_moved_on_table_has_a_screen() {
        let mut machine = at_who_are_you();
        assert!(screen_of(&machine).is_some_and(|screen| screen.heading.is_some()));
        machine.apply(SeatEvent::ChoseGuest);
        let guest = screen_of(&machine).expect("the guest name screen");
        assert!(guest.name_field);
        assert!(!guest.field_multiline);
        assert_eq!(guest.field_placeholder, None);
        machine.apply(SeatEvent::Back);
        machine.apply(SeatEvent::ChoseFriend);
        let friends = screen_of(&machine).expect("the friends screen");
        assert_eq!(friends.cards[0].tap, SeatTap::PickFriend(1));
    }

    #[test]
    fn hero_picker_uses_single_line_input_and_hero_placeholder_while_custom_story_keeps_textarea() {
        let mut hero_machine = SeatMachine::default();
        hero_machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
            seat: card(1, PlayerKind::Guest),
        }));
        let sample_hero = HeroCard {
            id: 4,
            name: "Vix".to_owned(),
            species: "elf".to_owned(),
            class: "fighter".to_owned(),
            portrait: None,
            pack: HeroPack::default(),
            last_played_ms: None,
            chronicle: Vec::new(),
            carry_over: Default::default(),
            account_id: None,
            fears_and_scars: Vec::new(),
        };
        hero_machine.apply(SeatEvent::HeroesLoaded(vec![sample_hero]));
        let hero_screen = screen_of(&hero_machine).expect("the hero picker screen");
        assert_eq!(hero_screen.heading.as_deref(), Some("Your hero"));
        assert!(
            !hero_screen.name_field,
            "browsing saved heroes hides the text input until import or manage is opened"
        );

        assert!(hero_machine.apply(SeatEvent::OpenHeroImport));
        let import_screen = screen_of(&hero_machine).expect("the hero import screen");
        assert!(import_screen.name_field);
        assert!(!import_screen.field_multiline);
        let import_placeholder = import_screen
            .field_placeholder
            .as_deref()
            .expect("hero import sets its own placeholder");
        assert!(import_placeholder.contains("hero"), "{import_placeholder}");
        assert!(
            !import_placeholder.to_lowercase().contains("premise"),
            "hero import must not show story-premise placeholder: {import_placeholder}"
        );

        assert!(hero_machine.apply(SeatEvent::CloseHeroPanel));
        assert!(hero_machine.apply(SeatEvent::OpenHeroManage(4)));
        let manage_screen = screen_of(&hero_machine).expect("the hero manage screen");
        assert!(manage_screen.name_field);
        assert!(!manage_screen.field_multiline);
        let manage_placeholder = manage_screen
            .field_placeholder
            .as_deref()
            .expect("hero manage sets its own placeholder");
        assert!(manage_placeholder.contains("hero"), "{manage_placeholder}");
        assert!(
            !manage_placeholder.to_lowercase().contains("premise"),
            "hero manage must not show story-premise placeholder: {manage_placeholder}"
        );

        let mut story_machine = SeatMachine::default();
        story_machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
            seat: card(1, PlayerKind::Guest),
        }));
        let mut view = lobby_view(false);
        view.host_step = crate::seat::wire::HostStep::Story;
        view.story_offers = Some(Box::new(crate::seat::wire::StoryOffers {
            sampler_title: "The Bell Before Dusk".to_owned(),
            sampler_hook: "A quiet bell rings across the estuary.".to_owned(),
            rolls: vec!["A vanished lantern".to_owned(), "A sealed vault".to_owned()],
        }));
        story_machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
        let story_screen = screen_of(&story_machine).expect("the custom story chooser screen");
        assert!(story_screen.name_field);
        assert!(story_screen.field_multiline);
        assert_eq!(
            story_screen.field_placeholder.as_deref(),
            Some("Enter your premise and plot points (one per line)...")
        );
    }

    #[test]
    fn hero_picker_keeps_footer_compact_with_many_heroes_and_manages_one_at_a_time() {
        let make_hero = |id: u64, name: &str, species: &str, class: &str| HeroCard {
            id,
            name: name.to_owned(),
            species: species.to_owned(),
            class: class.to_owned(),
            portrait: None,
            pack: HeroPack::default(),
            last_played_ms: None,
            chronicle: Vec::new(),
            carry_over: Default::default(),
            account_id: None,
            fears_and_scars: Vec::new(),
        };
        let heroes = vec![
            make_hero(1, "Vix", "elf", "fighter"),
            make_hero(2, "Bram", "dwarf", "cleric"),
            make_hero(3, "Lyra", "human", "wizard"),
        ];

        let mut machine = SeatMachine::default();
        machine.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
            seat: card(1, PlayerKind::Guest),
        }));
        machine.apply(SeatEvent::HeroesLoaded(heroes.clone()));

        let browse = screen_of(&machine).expect("browse hero picker");
        assert_eq!(browse.heading.as_deref(), Some("Your hero"));
        assert!(!browse.name_field);
        assert!(browse.body_buttons.is_empty());
        assert_eq!(browse.cards.len(), 3);
        assert_eq!(
            browse.cards.iter().map(|c| c.tap).collect::<Vec<_>>(),
            vec![
                SeatTap::PlayHero(1),
                SeatTap::PlayHero(2),
                SeatTap::PlayHero(3)
            ]
        );
        assert_eq!(
            browse
                .card_actions
                .iter()
                .map(|b| b.tap)
                .collect::<Vec<_>>(),
            vec![
                SeatTap::OpenHeroManage(1),
                SeatTap::OpenHeroManage(2),
                SeatTap::OpenHeroManage(3),
            ]
        );
        assert!(
            browse.buttons.len() <= 3,
            "sticky footer must stay compact (<= 3 actions), got {}",
            browse.buttons.len()
        );
        assert!(
            browse.buttons.iter().all(|b| !matches!(
                b.tap,
                SeatTap::ExportHero(_)
                    | SeatTap::RenameHero(_)
                    | SeatTap::LinkHeroAccount(_)
                    | SeatTap::DeleteHero(_)
            )),
            "default Your hero footer must never contain per-hero management buttons: {:?}",
            browse.buttons
        );
        assert_eq!(
            browse.buttons.iter().map(|b| b.tap).collect::<Vec<_>>(),
            vec![SeatTap::MakeHero, SeatTap::OpenHeroImport, SeatTap::AskLeave]
        );

        // Host viewing Your hero also stays within <= 3 footer actions (adds Back to home screen).
        let mut host_machine = machine.clone();
        let mut host_view = lobby_view(false);
        host_view.is_host = true;
        host_view.tv_screen = crate::seat::wire::TvScreen::Lobby;
        host_machine.apply(SeatEvent::ViewLoaded(Box::new(host_view)));
        let host_browse = screen_of(&host_machine).expect("host browse hero picker");
        assert!(host_browse.buttons.len() <= 3);
        assert_eq!(
            host_browse
                .buttons
                .iter()
                .map(|b| b.tap)
                .collect::<Vec<_>>(),
            vec![
                SeatTap::MakeHero,
                SeatTap::OpenHeroImport,
                SeatTap::Host(crate::seat::wire::HostChoice::Home),
            ]
        );

        // Opening management for a missing hero id is ignored.
        assert!(!machine.apply(SeatEvent::OpenHeroManage(999)));
        assert_eq!(machine.hero_panel(), HeroPickerPanel::Browse);

        // Opening management for ONE hero exposes all 4 actions cleanly for that hero alone.
        assert!(machine.apply(SeatEvent::OpenHeroManage(2)));
        assert_eq!(machine.hero_panel(), HeroPickerPanel::Manage(2));
        let manage = screen_of(&machine).expect("manage single hero");
        assert_eq!(manage.heading.as_deref(), Some("Manage Bram"));
        assert!(manage.name_field);
        assert!(!manage.field_multiline);
        assert_eq!(manage.cards.len(), 1);
        assert_eq!(manage.cards[0].tap, SeatTap::PlayHero(2));
        assert!(manage.card_actions.is_empty());
        assert_eq!(
            manage
                .body_buttons
                .iter()
                .map(|b| b.tap)
                .collect::<Vec<_>>(),
            vec![
                SeatTap::RenameHero(2),
                SeatTap::ExportHero(2),
                SeatTap::LinkHeroAccount(2),
                SeatTap::DeleteHero(2),
            ]
        );
        assert!(
            manage.buttons.is_empty(),
            "Manage hero relies on top-left header ← Back with no lower Back button"
        );
        assert!(machine.can_go_back());

        // Closing management returns to the full hero list.
        assert!(machine.apply(SeatEvent::CloseHeroPanel));
        assert_eq!(machine.hero_panel(), HeroPickerPanel::Browse);
        assert_eq!(screen_of(&machine).expect("browse again").cards.len(), 3);

        // Deleting the currently managed hero automatically closes its management panel.
        assert!(machine.apply(SeatEvent::OpenHeroManage(2)));
        let remaining: Vec<HeroCard> = heroes.into_iter().filter(|h| h.id != 2).collect();
        assert!(machine.apply(SeatEvent::HeroesLoaded(remaining)));
        assert_eq!(machine.hero_panel(), HeroPickerPanel::Browse);
        assert_eq!(screen_of(&machine).expect("after delete").cards.len(), 2);

        // Opening Import shows only the passport input + Import + Cancel.
        assert!(machine.apply(SeatEvent::OpenHeroImport));
        assert_eq!(machine.hero_panel(), HeroPickerPanel::Import);
        let import = screen_of(&machine).expect("import hero");
        assert_eq!(import.heading.as_deref(), Some("Import hero code"));
        assert!(import.name_field);
        assert!(!import.field_multiline);
        assert!(import.cards.is_empty());
        assert_eq!(
            import.buttons.iter().map(|b| b.tap).collect::<Vec<_>>(),
            vec![SeatTap::ImportHero, SeatTap::CloseHeroPanel]
        );
        assert!(machine.apply(SeatEvent::Back));
        assert_eq!(machine.hero_panel(), HeroPickerPanel::Browse);
    }

    #[test]
    fn switching_hero_from_seated_lobby_returns_to_hero_picker_without_leaving_seat() {
        let mut machine = seated();
        let mut view = lobby_view(true);
        view.players[0].hero = Some(crate::seat::wire::TableHero {
            id: 4,
            name: "Vix".to_owned(),
            species: "elf".to_owned(),
            class: "fighter".to_owned(),
            portrait: None,
            pack: HeroPack::default(),
        });
        machine.apply(SeatEvent::ViewLoaded(Box::new(view.clone())));
        let lobby = screen_of(&machine).expect("lobby screen");
        assert!(
            lobby
                .buttons
                .iter()
                .any(|button| button.label == "Switch hero" && button.tap == SeatTap::SwitchHero),
            "lobby must offer Switch hero separately from Leave the table"
        );
        assert!(
            lobby
                .buttons
                .iter()
                .any(|button| button.tap == SeatTap::AskLeave),
            "Leave the table remains separate and gated by confirmation"
        );

        assert!(machine.apply(SeatEvent::SwitchHero));
        assert_eq!(machine.state().key(), "choose_hero");
        assert_eq!(
            machine.returning(),
            Some(&with_hero(card(1, PlayerKind::Guest))),
            "player keeps their seat when switching heroes"
        );

        // Lobby polls carrying the previous hero must not snap the player back out of ChooseHero.
        assert!(machine.apply(SeatEvent::HeroesLoaded(Vec::new())));
        assert!(machine.apply(SeatEvent::ViewLoaded(Box::new(view.clone()))));
        assert_eq!(machine.state().key(), "choose_hero");

        let picker = screen_of(&machine).expect("hero picker screen");
        assert!(
            !picker
                .buttons
                .iter()
                .any(|button| button.tap == SeatTap::Back),
            "seated player browsing heroes uses top-left header ← Back with no lower Back button"
        );
        assert!(
            machine.can_go_back(),
            "seated player browsing heroes enables top-left header ← Back"
        );

        // Hero picker -> Make a new hero -> Back returns to hero picker without leaving table.
        assert!(machine.apply(SeatEvent::MakeHero));
        assert_eq!(machine.state().key(), "creation");
        assert!(machine.apply(SeatEvent::Back));
        assert_eq!(machine.state().key(), "choose_hero");
        assert!(machine.apply(SeatEvent::ViewLoaded(Box::new(view))));
        assert_eq!(machine.state().key(), "choose_hero");

        // Back from hero picker returns straight to seated lobby with current hero.
        assert!(machine.apply(SeatEvent::Back));
        assert_eq!(machine.state().key(), "seated");
    }

    #[test]
    fn code_screen_offers_scan_qr_code_alongside_manual_entry() {
        let machine = at_who_are_you();
        let screen = crate::seat::screen::code_screen(&machine, None);
        let taps: Vec<SeatTap> = screen.buttons.iter().map(|button| button.tap).collect();
        assert_eq!(taps, vec![SeatTap::EnterCode, SeatTap::ScanQr]);
        assert_eq!(screen.buttons[1].label, "Scan QR code");
    }

    #[test]
    fn lobby_party_inspector_opens_persists_across_polls_and_clears_when_play_starts() {
        use crate::phone_kit::page::Block;
        use crate::seat::wire::{SeatHeroAbility, SeatHeroProfile, TableHero};

        let sample_profile = |hp: u32| SeatHeroProfile {
            seat: 2,
            hero_id: 9,
            name: "Lyra Quill".to_owned(),
            species: "Elf".to_owned(),
            class: "Ranger".to_owned(),
            level: 1,
            portrait: Some("lyra-ready.png".to_owned()),
            max_hp: Some(hp),
            armor_class: Some(15),
            armor_note: Some("Studded Leather".to_owned()),
            initiative: Some(3),
            speed_feet: Some(30),
            ability_scores: vec![
                SeatHeroAbility {
                    key: "STR".to_owned(),
                    score: 10,
                    modifier: 0,
                },
                SeatHeroAbility {
                    key: "DEX".to_owned(),
                    score: 16,
                    modifier: 3,
                },
                SeatHeroAbility {
                    key: "CON".to_owned(),
                    score: 14,
                    modifier: 2,
                },
                SeatHeroAbility {
                    key: "INT".to_owned(),
                    score: 12,
                    modifier: 1,
                },
                SeatHeroAbility {
                    key: "WIS".to_owned(),
                    score: 14,
                    modifier: 2,
                },
                SeatHeroAbility {
                    key: "CHA".to_owned(),
                    score: 8,
                    modifier: -1,
                },
            ],
            background: Some("Guide".to_owned()),
            origin_feats: vec!["Magic Initiate (Druid)".to_owned()],
            outlook: Some("Neutral Good".to_owned()),
            skills: vec!["Perception +4".to_owned(), "Stealth +5".to_owned()],
            languages: vec!["Common".to_owned(), "Elvish".to_owned()],
            equipment: vec!["Longbow".to_owned(), "Studded Leather Armor".to_owned()],
            backstory_summary: Some("Tracks river barges along the misty coast.".to_owned()),
            backstory_detail: Some(
                "Left the Watchtower Guild to search for her missing lantern master.".to_owned(),
            ),
        };

        let make_view = |hp: u32, stage: TableStage| {
            let mut view = lobby_view(false);
            view.stage = stage;
            view.players[0].seat = 1;
            view.players[1].seat = 2;
            view.players[1].hero = Some(TableHero {
                id: 9,
                name: "Lyra Quill".to_owned(),
                species: "elf".to_owned(),
                class: "ranger".to_owned(),
                portrait: Some("lyra-ready.png".to_owned()),
                pack: HeroPack::default(),
            });
            view.players[2].seat = 3;
            view.players[2].present = true;
            view.players[2].hero = None;
            view.party_profiles = if stage == TableStage::Gathering {
                vec![sample_profile(hp)]
            } else {
                Vec::new()
            };
            view
        };

        let mut machine = seated();
        machine.apply(SeatEvent::ViewLoaded(Box::new(make_view(
            12,
            TableStage::Gathering,
        ))));
        let table = screen_of(&machine).expect("waiting lobby screen");
        assert_eq!(table.table[0].name, "Lyra Quill");
        assert_eq!(table.table[0].tap, Some(SeatTap::InspectHero(9)));
        assert_eq!(table.table[0].hint.as_deref(), Some("Tap to view"));
        assert_eq!(table.table[1].tap, None);
        assert_eq!(table.table[1].hint.as_deref(), Some("Choosing a hero..."));

        // Tapping a seated hero opens the inspector with portrait, stats, background, backstory.
        assert!(machine.apply(SeatEvent::InspectHero(9)));
        assert_eq!(machine.inspecting_hero(), Some(9));
        let inspector = screen_of(&machine).expect("hero inspector screen");
        assert!(
            inspector.top_button.is_none(),
            "hero inspector uses top-left header ← Back with no duplicate body back button"
        );
        assert!(
            inspector.buttons.is_empty(),
            "hero inspector has no lower Back button"
        );
        assert!(machine.can_go_back());
        let showcase = inspector.showcase.as_ref().expect("inspected hero header");
        assert_eq!(showcase.name, "Lyra Quill");
        assert_eq!(showcase.picture.as_deref(), Some("lyra-ready.png"));
        assert!(showcase.build.contains("Elf") && showcase.build.contains("Ranger"));

        let rendered_text = format!("{:?}", inspector.blocks);
        for expected in [
            "12",
            "15",
            "+3",
            "30 ft",
            "DEX",
            "Guide",
            "Magic Initiate (Druid)",
            "Tracks river barges along the misty coast.",
            "Left the Watchtower Guild to search for her missing lantern master.",
            "Perception +4",
            "Longbow",
        ] {
            assert!(
                rendered_text.contains(expected),
                "expected inspector to contain `{expected}`, got: {rendered_text}"
            );
        }
        assert!(
            inspector
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Stats { stats } if stats.len() == 4))
        );
        assert!(
            inspector
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Stats { stats } if stats.len() == 6))
        );

        // Polling refresh in the lobby keeps the inspector open and updates live values.
        assert!(machine.apply(SeatEvent::ViewLoaded(Box::new(make_view(
            14,
            TableStage::Gathering,
        )))));
        assert_eq!(machine.inspecting_hero(), Some(9));
        let refreshed = screen_of(&machine).expect("refreshed inspector");
        assert!(format!("{:?}", refreshed.blocks).contains("\"14\""));

        // Clicking "Back to table" returns cleanly to the waiting screen.
        assert!(machine.apply(SeatEvent::CloseHeroInspect));
        assert_eq!(machine.inspecting_hero(), None);
        assert_eq!(
            screen_of(&machine).and_then(|s| s.heading).as_deref(),
            Some("At the table")
        );

        // Re-open inspector, then transition to live play: inspector clears cleanly.
        assert!(machine.apply(SeatEvent::InspectHero(9)));
        assert_eq!(machine.inspecting_hero(), Some(9));
        assert!(machine.apply(SeatEvent::ViewLoaded(Box::new(make_view(
            14,
            TableStage::Playing,
        )))));
        assert_eq!(machine.inspecting_hero(), None);
        assert_eq!(screen_of(&machine), None);
    }
}

#[cfg(debug_assertions)]
#[test]
fn the_join_board_has_one_screen_for_every_join_state() {
    use crate::seat::samples::{join_samples, names_join_board};
    use crate::seat::screen::screen_of;

    let keys: Vec<&str> = join_samples()
        .iter()
        .map(|(title, machine)| {
            assert!(screen_of(machine).is_some(), "{title} has a screen");
            machine.state().key()
        })
        .collect();
    for state in [
        "room",
        "who_are_you",
        "guest",
        "friend",
        "signing_in",
        "awaiting_approval",
        "choose_hero",
        "creation",
        "seated",
        "refused",
        "room_ended",
        "room_not_open",
    ] {
        assert!(keys.contains(&state), "{state} is on the board");
    }
    assert!(names_join_board("?phone_kit=join"));
    assert!(!names_join_board("?phone_kit=2"));
}

mod play {
    use crate::fixture::Status;
    use crate::seat::play::play_of;
    use crate::seat::screen::SeatTap;
    use crate::seat::wire::{
        AskKind, DayEnd, SeatAsk, SeatStory, SeatThought, SeatView, StoryLine, SuggestedLine,
        TableStage,
    };

    fn view(ask: Option<SeatAsk>) -> SeatView {
        SeatView {
            revision: 1,
            stage: TableStage::Gathering,
            ready: false,
            can_toggle_ready: true,
            can_start: true,
            players: Vec::new(),
            ask,
            active_hero: None,
            resolving_action: false,
            story: Some(Box::new(SeatStory {
                hero: "Danny".to_owned(),
                place: Some("The Mill Ford".to_owned()),
                plate: Some("roam-01.png".to_owned()),
                lines: vec![
                    StoryLine {
                        id: 1,
                        speaker: Some("Danny".to_owned()),
                        you: true,
                        text: "I take the road north.".to_owned(),
                    },
                    StoryLine {
                        id: 1,
                        speaker: None,
                        you: false,
                        text: "Rain on the ford.".to_owned(),
                    },
                ],
                thought: Some(SeatThought {
                    thought: "The mill wheel is worth painting.".to_owned(),
                    saw: vec!["a mill wheel".to_owned()],
                    wanted: vec!["to paint it".to_owned()],
                }),
            })),
            day_end: None,
            start_problem: None,
            talk_waiting: 0,
            stt: Default::default(),
            notice: None,
            pending_roll: None,
            last_roll: None,
            answered_by: None,
            room_private: false,
            is_host: true,
            host_name: None,
            tv_screen: Default::default(),
            host_step: Default::default(),
            story_offers: None,
            story_state: Default::default(),
            story_draft: None,
            saved_adventures: Vec::new(),
            active_battle: None,
            pending_chronicle: None,
            session_pool: None,
            party_profiles: Vec::new(),
            visual_mode: Default::default(),
        }
    }

    #[test]
    fn the_story_page_shows_the_place_the_lines_heard_and_the_heros_own_thought() {
        let play = play_of(&view(None)).expect("a seat that plays a character is in play");
        assert_eq!(play.phone.goal.as_deref(), Some("The Mill Ford"));
        assert_eq!(
            play.phone.narration,
            ["Danny: I take the road north.", "Rain on the ford."]
        );
        assert_eq!(
            play.phone.note.map(|note| note.text).as_deref(),
            Some("The mill wheel is worth painting.")
        );
    }

    #[test]
    fn while_nothing_is_asked_the_composer_waits_and_names_the_active_player_or_scene() {
        let play = play_of(&view(None)).expect("in play");
        assert_eq!(
            crate::copy::status_copy(&play.phone.status).as_deref(),
            Some("Waiting for the scene to play out"),
        );
        assert_eq!(
            play.act.prompt.as_deref(),
            Some("Playing out on the shared screen")
        );

        let mut resolving = view(None);
        resolving.resolving_action = true;
        resolving.active_hero = Some("Vex".to_owned());
        let resolving_play = play_of(&resolving).expect("in play");
        assert_eq!(
            crate::copy::status_copy(&resolving_play.phone.status).as_deref(),
            Some("Reading your move"),
        );
        assert_eq!(
            resolving_play.act.prompt.as_deref(),
            Some("Resolving your action\u{2026}")
        );

        let mut other_turn = view(None);
        other_turn.active_hero = Some("Vex".to_owned());
        let waiting = play_of(&other_turn).expect("in play");
        assert_eq!(
            crate::copy::status_copy(&waiting.phone.status).as_deref(),
            Some("Waiting for Vex to take their turn"),
        );
        assert_eq!(waiting.act.prompt.as_deref(), Some("Vex's turn"));
        assert!(waiting.act.note.is_some());
        assert!(!waiting.session_ended);

        // End-to-end composer gate: while another player's action is resolving, the phone
        // composer stays editable and disables only Send until the table asks this player.
        let gate_waiting = crate::composer::gate_for_phone(
            true,
            true,
            true,
            waiting.session_ended,
            crate::copy::status_blocks_input(&waiting.phone.status),
        );
        assert_eq!(gate_waiting, crate::composer::ComposerGate::WaitForTable);
        let targets = vec![crate::composer::Target {
            id: String::new(),
            name: "Everyone".to_owned(),
        }];
        let composer_waiting =
            crate::composer::ComposerView::of(&crate::composer::ComposerInputs {
                state: crate::composer::ComposerState::Draft,
                has_text: true,
                gate: gate_waiting,
                speech: &crate::composer::SpeechAvailability::Ready,
                targets: &targets,
                chosen: Some(""),
                elapsed_ms: 0,
                level_permille: 0,
                note: None,
            });
        assert!(composer_waiting.field_enabled);
        assert!(!composer_waiting.send_enabled);
        assert_eq!(
            composer_waiting.submit_decision("I ready my torch"),
            crate::composer::SubmitDecision::Refused
        );
    }

    #[test]
    fn an_ask_offers_its_prompt_and_cards_that_send_their_lines_by_index() {
        let ask = SeatAsk {
            id: 4,
            kind: AskKind::Move,
            prompt: "Where do you go next?".to_owned(),
            cards: vec![SuggestedLine {
                label: "Take the road".to_owned(),
                line: "I take the road on.".to_owned(),
                thing: None,
            }],
            note: Some("the movement names no destination".to_owned()),
        };
        let play = play_of(&view(Some(ask))).expect("in play");
        assert_eq!(play.phone.status, Status::Ok);
        assert_eq!(play.act.prompt.as_deref(), Some("Where do you go next?"));
        assert_eq!(play.act.cards[0].tap, SeatTap::Say(0));
        assert_eq!(
            play.act.cards[0].card.explain.as_deref(),
            Some("I take the road on.")
        );
        assert!(play.act.note.is_some());
    }

    #[test]
    fn a_day_that_stopped_says_so_on_the_act_page_instead_of_waiting() {
        let mut stopped = view(None);
        stopped.day_end = Some(DayEnd::Failed);
        let play = play_of(&stopped).expect("in play");
        assert_eq!(play.phone.status, Status::Ok);
        assert!(play.session_ended);
        assert_eq!(
            crate::composer::gate_for_phone(
                true,
                true,
                true,
                play.session_ended,
                crate::copy::status_blocks_input(&play.phone.status),
            ),
            crate::composer::ComposerGate::Disabled
        );
        assert_eq!(play.act.prompt.as_deref(), Some("The day stopped early."));
        assert!(play.act.note.is_some_and(|note| note.contains("host")));
    }

    #[test]
    fn a_word_from_the_table_shows_on_the_act_page_with_or_without_an_ask() {
        let mut waiting = view(None);
        waiting.notice = Some("The painter is still at work.".to_owned());
        let play = play_of(&waiting).expect("in play");
        assert_eq!(
            play.act.notice.as_deref(),
            Some("The painter is still at work.")
        );
        assert_eq!(
            play.act.prompt.as_deref(),
            Some("Playing out on the shared screen")
        );
    }

    #[test]
    fn a_seat_that_plays_no_character_has_no_play_screen() {
        let mut plain = view(None);
        plain.story = None;
        assert!(play_of(&plain).is_none());
    }

    fn asked(id: u64) -> SeatAsk {
        SeatAsk {
            id,
            kind: AskKind::Line,
            prompt: "What do you do?".to_owned(),
            cards: Vec::new(),
            note: None,
        }
    }

    fn rolled(id: &str, ask: Option<u64>) -> SeatView {
        let roll: crate::fixture::RollView = serde_json::from_value(serde_json::json!({
            "id": id,
            "title": "Performance (Charisma)",
            "kind": "skill_check",
            "dice": [{"sides": 20, "face": 15, "role": "test"}],
            "total": 17,
            "outcome": "success"
        }))
        .expect("a roll");
        SeatView {
            last_roll: Some(Box::new(roll)),
            ..view(ask.map(asked))
        }
    }

    #[test]
    fn the_last_roll_shows_on_act_until_the_table_asks_something_else() {
        use crate::seat::play::RollSeen;
        let mut seen = RollSeen::default();
        assert!(
            seen.still_current(&rolled("roll-1", None)),
            "the result came in"
        );
        assert!(
            seen.still_current(&rolled("roll-1", None)),
            "the same moment"
        );
        assert!(
            !seen.still_current(&rolled("roll-1", Some(5))),
            "the next ask clears it"
        );
        assert!(
            !seen.still_current(&rolled("roll-1", None)),
            "and it stays cleared when that ask is answered"
        );
        assert!(
            !seen.still_current(&rolled("roll-1", Some(6))),
            "many turns later the host still sends it: it stays cleared"
        );
        assert!(
            seen.still_current(&rolled("roll-2", Some(6))),
            "a new roll shows beside the ask it came with"
        );
        assert!(!seen.still_current(&rolled("roll-2", Some(7))));
        assert!(!seen.still_current(&view(None)), "no roll, nothing shown");
        assert!(seen.still_current(&rolled("roll-2", Some(7))), "seen anew");
    }
}

/// The actions a phone sent whose answer has not come: the same tap again keeps its id, so the
/// host does it once, and an answer settles it.
mod unsettled {
    use crate::seat::Unsettled;
    use crate::seat::wire::{LobbyStep, SeatAction};

    fn roll(call: &str) -> SeatAction {
        SeatAction::Roll {
            said: 0,
            call: call.to_owned(),
        }
    }

    #[test]
    fn a_tap_again_before_the_answer_keeps_its_id_and_an_answer_settles_it() {
        let mut unsettled = Unsettled::default();
        let first = unsettled.take_up(&roll("check-3"), 11);
        assert_eq!(first.said(), 11);
        assert_eq!(
            unsettled.take_up(&roll("check-3"), 12).said(),
            11,
            "the same roll goes with the same id while its fate is not known"
        );
        let ready = SeatAction::Lobby {
            said: 0,
            step: LobbyStep::Ready,
        };
        assert_eq!(
            unsettled.take_up(&ready, 13).said(),
            13,
            "another action waits beside it with its own id"
        );
        unsettled.settle(11);
        assert_eq!(
            unsettled.take_up(&roll("check-3"), 14).said(),
            14,
            "once answered, a new tap is a new action"
        );
        assert_eq!(
            unsettled.take_up(&ready, 15).said(),
            13,
            "the other one still waits"
        );
    }

    #[test]
    fn a_reload_keeps_the_id_of_a_purchase_whose_answer_was_lost_so_it_is_not_bought_twice() {
        let buy = SeatAction::Buy {
            said: 0,
            shop: "fruit_vendor".to_owned(),
            item: "apple".to_owned(),
            qty: 1,
        };
        let mut before = Unsettled::default();
        assert_eq!(before.take_up(&buy, 41).said(), 41);

        // The tab reloads: what the session storage kept is all the page has.
        let mut after = Unsettled::from_json(&before.to_json());
        assert_eq!(
            after.take_up(&buy, 42).said(),
            41,
            "the same purchase goes with the id it had, so the host answers from its receipt"
        );
        after.settle(41);
        assert_eq!(Unsettled::from_json(&after.to_json()), Unsettled::default());
        // Storage that holds something else is no unsettled action.
        assert_eq!(Unsettled::from_json("not json"), Unsettled::default());
    }
}

mod hero_header {
    use crate::look::wire::{HeroPack, PackStatus};
    use crate::seat::screen::{LobbyTap, hero_header};
    use crate::seat::wire::{SeatView, TableHero, TablePlayer, TableStage};

    fn view(portrait: Option<&str>) -> SeatView {
        SeatView {
            revision: 1,
            stage: TableStage::Playing,
            ready: true,
            can_toggle_ready: false,
            can_start: false,
            players: vec![TablePlayer {
                seat: 1,
                name: "Cam".to_owned(),
                present: true,
                ready: true,
                you: true,
                hero: Some(TableHero {
                    id: 3,
                    name: "Brynn Quarry".to_owned(),
                    species: "dwarf".to_owned(),
                    class: "fighter".to_owned(),
                    portrait: portrait.map(str::to_owned),
                    pack: HeroPack::default(),
                }),
            }],
            ask: None,
            active_hero: None,
            resolving_action: false,
            story: None,
            day_end: None,
            start_problem: None,
            talk_waiting: 0,
            stt: Default::default(),
            notice: None,
            pending_roll: None,
            last_roll: None,
            answered_by: None,
            room_private: false,
            is_host: true,
            host_name: None,
            tv_screen: Default::default(),
            host_step: Default::default(),
            story_offers: None,
            story_state: Default::default(),
            story_draft: None,
            saved_adventures: Vec::new(),
            active_battle: None,
            pending_chronicle: None,
            session_pool: None,
            party_profiles: Vec::new(),
            visual_mode: Default::default(),
        }
    }

    #[test]
    fn a_seated_phones_header_is_its_own_hero_and_a_tap_opens_the_portrait() {
        let hero = hero_header(&view(Some("hero-3.png"))).expect("the player's hero");
        assert_eq!(hero.header.name, "Brynn Quarry");
        assert_eq!(
            hero.header.subtitle.as_deref(),
            Some("Dwarf \u{b7} Fighter")
        );
        assert_eq!(hero.header.portrait.as_deref(), Some("hero-3.png"));
        assert_eq!(
            hero.action,
            Some(LobbyTap::View("hero-3.png".to_owned()).action())
        );
    }

    #[test]
    fn the_headshot_made_at_lock_in_fills_the_medallion_once_it_is_ready() {
        let mut with_headshot = view(Some("hero-3.png"));
        if let Some(hero) = with_headshot.players[0].hero.as_mut() {
            hero.pack.headshot = PackStatus::Ready {
                picture: "hero-3-head.png".to_owned(),
            };
        }
        let hero = hero_header(&with_headshot).expect("the player's hero");
        assert_eq!(hero.header.portrait.as_deref(), Some("hero-3-head.png"));
        assert_eq!(
            hero.action,
            Some(LobbyTap::View("hero-3.png".to_owned()).action())
        );
    }

    #[test]
    fn a_hero_with_no_portrait_yet_shows_its_name_and_opens_nothing() {
        let hero = hero_header(&view(None)).expect("the player's hero");
        assert_eq!(hero.action, None);
        let mut chosen_none = view(None);
        chosen_none.players[0].hero = None;
        assert!(hero_header(&chosen_none).is_none());
    }
}

/// The seat action contract: every action reads back from its JSON whole, carries its own id and
/// key, and every refusal tag of the family reads back as its kind.
mod action_contract {
    use crate::dev_reply::ErrorTag;
    use crate::pages::wire::{BagAct, NoteAsk, PagesErrorKind};
    use crate::seat::wire::{
        LobbyStep, RollTapErrorKind, SeatAction, SeatActionErrorKind, SeatErrorKind, SeatOutcome,
        SeatStt,
    };

    fn every_action() -> Vec<SeatAction> {
        vec![
            SeatAction::Answer {
                said: 1,
                ask: Some(4),
                text: "I take the road.".to_owned(),
                to: Some("mara".to_owned()),
                thing: Some("gate".to_owned()),
            },
            SeatAction::Talk {
                said: 2,
                text: "Good day!".to_owned(),
                to: None,
            },
            SeatAction::Lobby {
                said: 3,
                step: LobbyStep::Start,
            },
            SeatAction::Hero { said: 4, hero: 7 },
            SeatAction::Voice { said: 5, on: true },
            SeatAction::Note {
                said: 6,
                note: NoteAsk::Snap,
            },
            SeatAction::Bag {
                said: 7,
                bag: BagAct::Give {
                    item: "rags".to_owned(),
                    to: "mara".to_owned(),
                },
            },
            SeatAction::Roll {
                said: 8,
                call: "check-12".to_owned(),
            },
        ]
    }

    #[test]
    fn every_action_round_trips_and_names_its_id_and_key() {
        let actions = every_action();
        let mut keys: Vec<&str> = actions.iter().map(SeatAction::key).collect();
        keys.dedup();
        assert_eq!(keys.len(), actions.len(), "one sample of each action");
        for (index, action) in actions.iter().enumerate() {
            let json = serde_json::to_value(action).expect("writes");
            assert_eq!(json["action"], action.key(), "{json}");
            assert_eq!(
                serde_json::from_value::<SeatAction>(json).ok().as_ref(),
                Some(action)
            );
            assert_eq!(action.said(), u64::try_from(index + 1).unwrap());
            assert_eq!(action.with_said(99).said(), 99);
            assert_eq!(action.with_said(99).with_said(action.said()), *action);
        }
        assert!(
            serde_json::from_str::<SeatAction>(r#"{"action":"voice","said":1,"on":true,"seat":2}"#)
                .is_err(),
            "the seat is never read from the body"
        );
        let outcome = SeatOutcome::Voice {
            stt: SeatStt {
                on: true,
                available: true,
            },
        };
        let json = serde_json::to_value(&outcome).expect("writes");
        assert_eq!(json["done"], "voice");
        assert_eq!(
            serde_json::from_value::<SeatOutcome>(json).ok(),
            Some(outcome)
        );
    }

    #[test]
    fn every_refusal_tag_of_the_family_reads_back_as_its_kind() {
        for kind in SeatErrorKind::ALL {
            assert_eq!(
                SeatActionErrorKind::from_tag(kind.key()),
                Some(SeatActionErrorKind::Seat(kind))
            );
            assert_eq!(SeatActionErrorKind::Seat(kind).seat(), Some(kind));
        }
        for kind in PagesErrorKind::ALL {
            let read = SeatActionErrorKind::from_tag(kind.key()).expect("a pages tag reads");
            assert_eq!(read.key(), kind.key());
            assert_eq!(read.pages(), kind);
        }
        for kind in RollTapErrorKind::ALL {
            assert_eq!(
                SeatActionErrorKind::from_tag(kind.key()),
                Some(SeatActionErrorKind::Roll(kind))
            );
        }
        assert_eq!(SeatActionErrorKind::from_tag("no_such_refusal"), None);
    }
}

mod mobile_journal_and_navigation {
    use super::*;
    use crate::pages::screens::{
        NAV_HISTORY_MAX, NavHistory, PageTap, PagesInput, PagesUi, STORY_PAGE, StoryJournalInput,
        TALK_PAGE, TalkMic, TalkScrollAction, TalkScrollState, panels, story_journal_panels,
        storyteller_beats,
    };
    use crate::pages::wire::{MapPlace, Person, SeatPages, Thing};
    use crate::phone_kit::nav::page_action;
    use crate::phone_kit::page::Block;
    use crate::seat::wire::{
        AskKind, HostStep, SeatAsk, SeatHeroProfile, SeatStory, SeatStt, SeatView, StoryLine,
        StoryState, TablePlayer, TableStage, TvScreen,
    };

    fn sample_live_view() -> SeatView {
        SeatView {
            revision: 7,
            stage: TableStage::Playing,
            ready: true,
            can_toggle_ready: false,
            can_start: false,
            players: vec![TablePlayer {
                seat: 1,
                name: "Mara".to_owned(),
                present: true,
                ready: true,
                you: true,
                hero: None,
            }],
            ask: Some(SeatAsk {
                id: 12,
                kind: AskKind::Line,
                prompt: "The bell tower groans overhead. What do you do?".to_owned(),
                cards: Vec::new(),
                note: None,
            }),
            active_hero: None,
            resolving_action: false,
            story: Some(Box::new(SeatStory {
                hero: "Aria".to_owned(),
                place: Some("Lantern Crossroads".to_owned()),
                plate: None,
                lines: vec![
                    StoryLine {
                        id: 1,
                        speaker: None,
                        you: false,
                        text: "Rain drums on the slate roofs of Lantern Crossroads.".to_owned(),
                    },
                    StoryLine {
                        id: 2,
                        speaker: None,
                        you: true,
                        text: "I pull my hood up and check the charter.".to_owned(),
                    },
                    StoryLine {
                        id: 3,
                        speaker: Some("Bram".to_owned()),
                        you: false,
                        text: "Keep your voice down near the bridge.".to_owned(),
                    },
                    StoryLine {
                        id: 4,
                        speaker: None,
                        you: false,
                        text: "A brass lantern swings loose above the tollhouse gate.".to_owned(),
                    },
                    StoryLine {
                        id: 5,
                        speaker: Some("Kael".to_owned()),
                        you: false,
                        text: "I ready my shield.".to_owned(),
                    },
                    StoryLine {
                        id: 6,
                        speaker: None,
                        you: false,
                        text: "Footsteps echo from the sunken culvert below.".to_owned(),
                    },
                ],
                thought: None,
            })),
            day_end: None,
            start_problem: None,
            talk_waiting: 0,
            stt: SeatStt::default(),
            notice: None,
            pending_roll: None,
            last_roll: None,
            answered_by: None,
            room_private: false,
            is_host: false,
            host_name: None,
            tv_screen: TvScreen::Play,
            host_step: HostStep::Menu,
            story_offers: None,
            story_state: StoryState::Ready,
            story_draft: None,
            saved_adventures: Vec::new(),
            active_battle: None,
            pending_chronicle: None,
            session_pool: None,
            party_profiles: Vec::new(),
            visual_mode: Default::default(),
        }
    }

    fn sample_pages() -> SeatPages {
        SeatPages {
            place: Some("Lantern Crossroads".to_owned()),
            people: vec![Person {
                id: "bram".to_owned(),
                name: "Bram".to_owned(),
                about: Some("Watch captain".to_owned()),
                portrait: None,
            }],
            things: vec![Thing {
                id: "gate_bell".to_owned(),
                name: "Cracked Bell".to_owned(),
                look: Some("Bronze stained green with verdigris.".to_owned()),
                picture: None,
            }],
            places: vec![
                MapPlace {
                    id: "lantern_crossroads".to_owned(),
                    name: "Lantern Crossroads".to_owned(),
                    here: true,
                    visibility: Some("visited".to_owned()),
                    summary: Some("A cobbled square lit by brass oil lanterns.".to_owned()),
                    open_hooks: vec!["Inspect the torn toll charter".to_owned()],
                    reachable: true,
                    ..MapPlace::default()
                },
                MapPlace {
                    id: "wayfarers_rest".to_owned(),
                    name: "Wayfarer's Rest".to_owned(),
                    here: false,
                    visibility: Some("seen".to_owned()),
                    reachable: true,
                    ..MapPlace::default()
                },
            ],
            ..SeatPages::default()
        }
    }

    #[test]
    fn story_renders_adventure_journal_without_player_chatter_while_talk_keeps_full_chat() {
        let view = sample_live_view();
        let pages = sample_pages();
        let story = view.story.as_deref().expect("story");

        let beats = storyteller_beats(&story.lines);
        assert_eq!(beats.len(), 3, "only narrator lines are Storyteller beats");
        assert!(beats.iter().all(|line| line.speaker.is_none() && !line.you));

        let input = StoryJournalInput {
            view: &view,
            pages: Some(&pages),
        };
        let now_segment = story_journal_panels(&input);
        let rendered_now = format!("{now_segment:?}");
        assert!(rendered_now.contains("Lantern Crossroads"));
        assert!(rendered_now.contains("Footsteps echo from the sunken culvert below."));
        assert!(rendered_now.contains("A brass lantern swings loose above the tollhouse gate."));
        assert!(rendered_now.contains("Open conversation in Talk"));
        // Story no longer duplicates the turn wait strip as an "Unfolding now" card.
        assert!(!rendered_now.contains("Unfolding now"));
        // Player chatter and NPC dialogue must NOT duplicate into the Story Adventure Journal.
        assert!(!rendered_now.contains("I pull my hood up and check the charter."));
        assert!(!rendered_now.contains("Keep your voice down near the bridge."));
        assert!(!rendered_now.contains("I ready my shield."));

        let journal_segment = crate::pages::screens::story_journal_panels_for(
            &input,
            crate::pages::screens::StorySegment::Journal,
        );
        let rendered_journal = format!("{journal_segment:?}");
        assert!(rendered_journal.contains("People here"));
        assert!(rendered_journal.contains("Discovered places"));
        assert!(rendered_journal.contains(&PageTap::TalkWith("bram".to_owned()).action()));
        assert!(
            rendered_journal.contains(&PageTap::OpenPlace("wayfarers_rest".to_owned()).action())
        );

        let leads_segment = crate::pages::screens::story_journal_panels_for(
            &input,
            crate::pages::screens::StorySegment::Leads,
        );
        let rendered_leads = format!("{leads_segment:?}");
        assert!(rendered_leads.contains("Inspect the torn toll charter"));

        // Quick link to Talk is wired cleanly on the default Now segment.
        let has_talk_button = now_segment.blocks.iter().any(|block| match block {
            Block::Buttons { buttons } => buttons
                .iter()
                .any(|btn| btn.action == Some(page_action(TALK_PAGE))),
            _ => false,
        });
        assert!(has_talk_button);

        // Talk tab retains the full chronological chat transcript with real speaker names.
        let ui = PagesUi::default();
        let talk_panels = panels(
            TALK_PAGE,
            &PagesInput {
                pages: &pages,
                hero: &story.hero,
                lines: &story.lines,
                faces: &[],
                ways: &[],
                looks: &[],
                talk_waiting: 0,
                mic: TalkMic::default(),
                called: None,
                clues: None,
                on_table: None,
                ui: &ui,
            },
        )
        .expect("talk panels");
        let thread = talk_panels.talk.expect("talk thread").thread;
        assert_eq!(thread.len(), 6, "Talk keeps every chronological line");
        assert_eq!(thread[0].speaker, "Storyteller");
        assert_eq!(thread[1].speaker, "Aria");
        assert_eq!(thread[2].speaker, "Bram");
        assert_eq!(thread[4].speaker, "Kael");
        assert_eq!(
            thread[5].text,
            "Footsteps echo from the sunken culvert below."
        );
    }

    #[test]
    fn talk_scroll_state_auto_scrolls_on_open_and_respects_manual_scroll_up() {
        let mut scroll = TalkScrollState::default();
        assert_eq!(scroll.sync_page(false), TalkScrollAction::None);

        // Switching onto Talk scrolls to bottom and resets outer container to top.
        assert_eq!(
            scroll.sync_page(true),
            TalkScrollAction::ScrollToBottom {
                reset_page_top: true
            }
        );

        // New message arriving while still pinned at bottom keeps auto-scrolling to bottom.
        scroll.on_scroll(980, 1200, 200);
        assert_eq!(
            scroll.sync_page(true),
            TalkScrollAction::ScrollToBottom {
                reset_page_top: false
            }
        );

        // User scrolls deliberately far up into older history -> preserve exact offset.
        scroll.on_scroll(120, 1200, 200);
        assert_eq!(scroll.sync_page(true), TalkScrollAction::Restore(120));

        // Sending a new line re-pins to bottom.
        scroll.pin_to_bottom();
        assert_eq!(
            scroll.sync_page(true),
            TalkScrollAction::ScrollToBottom {
                reset_page_top: false
            }
        );

        // Leaving Talk and coming back resets to bottom again.
        scroll.on_scroll(80, 1200, 200);
        assert_eq!(scroll.sync_page(false), TalkScrollAction::None);
        assert_eq!(
            scroll.sync_page(true),
            TalkScrollAction::ScrollToBottom {
                reset_page_top: true
            }
        );
    }

    #[test]
    fn nav_history_pushes_deduplicates_caps_and_pops_cleanly() {
        let mut history = NavHistory::new(STORY_PAGE);
        assert_eq!(history.current(), STORY_PAGE);
        assert!(!history.can_go_back());
        assert_eq!(history.pop(), None);

        // Consecutive identical state is ignored.
        assert!(!history.visit(STORY_PAGE));
        assert!(!history.can_go_back());

        // Stepping across tabs and More sub-pages pushes in order.
        assert!(history.visit("act"));
        assert!(history.visit(TALK_PAGE));
        assert!(history.visit("bag"));
        assert!(history.visit("map"));
        assert_eq!(history.current(), "map");
        assert_eq!(history.depth(), 4);
        assert!(history.can_go_back());

        assert_eq!(history.pop().as_deref(), Some("bag"));
        assert_eq!(history.pop().as_deref(), Some(TALK_PAGE));
        assert_eq!(history.pop().as_deref(), Some("act"));
        assert_eq!(history.pop().as_deref(), Some(STORY_PAGE));
        assert_eq!(history.current(), STORY_PAGE);
        assert!(!history.can_go_back());
        assert_eq!(history.pop(), None);

        // Stack caps cleanly at NAV_HISTORY_MAX (20) by dropping oldest entries.
        let mut bounded = NavHistory::new(STORY_PAGE);
        for step in 1..=30 {
            assert!(bounded.visit(&format!("page-{step}")));
        }
        assert_eq!(bounded.depth(), NAV_HISTORY_MAX);
        assert_eq!(bounded.current(), "page-30");
        assert_eq!(bounded.pop().as_deref(), Some("page-29"));
        assert_eq!(bounded.depth(), NAV_HISTORY_MAX - 1);
    }

    #[test]
    fn new_navigation_and_journal_page_taps_round_trip() {
        for tap in [
            PageTap::NavBack,
            PageTap::TalkWith("bram".to_owned()),
            PageTap::OpenPlace("wayfarers_rest".to_owned()),
        ] {
            assert_eq!(PageTap::from_action(&tap.action()), Some(tap));
        }
    }

    #[test]
    fn seat_machine_reports_back_availability_for_lobby_sub_views_and_not_roots() {
        let mut machine = at_who_are_you();
        assert!(!machine.can_go_back(), "WhoAreYou root hides Back");

        assert!(machine.apply(SeatEvent::ChoseGuest));
        assert!(machine.can_go_back(), "Guest sub-view shows Back");
        let guest_screen = crate::seat::screen::screen_of(&machine).expect("guest name screen");
        assert!(
            !guest_screen
                .buttons
                .iter()
                .any(|button| button.tap == crate::seat::screen::SeatTap::Back),
            "Guest screen uses top-left header ← Back with no lower Back button"
        );
        assert!(machine.apply(SeatEvent::Back));
        assert!(!machine.can_go_back());

        // Enter ChooseHero with saved heroes: Browse root has no Back, Manage/Import/Creation do.
        assert!(machine.apply(SeatEvent::ChoseGuest));
        assert!(machine.apply(SeatEvent::JoinAnswered(JoinStatus::Seated {
            seat: card(2, PlayerKind::Guest),
        })));
        let heroes = vec![HeroCard {
            id: 9,
            name: "Aria".to_owned(),
            species: "elf".to_owned(),
            class: "ranger".to_owned(),
            portrait: None,
            pack: HeroPack::default(),
            last_played_ms: None,
            chronicle: Vec::new(),
            carry_over: Default::default(),
            account_id: None,
            fears_and_scars: Vec::new(),
        }];
        assert!(machine.apply(SeatEvent::HeroesLoaded(heroes)));
        assert!(!machine.can_go_back(), "initial hero browse has no Back");

        assert!(machine.apply(SeatEvent::OpenHeroManage(9)));
        assert!(machine.can_go_back(), "Manage hero sub-view has Back");
        assert!(machine.apply(SeatEvent::Back));
        assert_eq!(machine.hero_panel(), HeroPickerPanel::Browse);
        assert!(!machine.can_go_back());

        assert!(machine.apply(SeatEvent::OpenHeroImport));
        assert!(machine.can_go_back(), "Import hero sub-view has Back");
        assert!(machine.apply(SeatEvent::Back));
        assert!(!machine.can_go_back());

        assert!(machine.apply(SeatEvent::MakeHero));
        assert!(machine.can_go_back(), "Create hero look studio has Back");
        assert!(machine.apply(SeatEvent::Back));

        // Seated in lobby: root waiting table hides Back, Hero Inspector shows Back.
        let mut lobby = SeatMachine::default();
        assert!(lobby.apply(SeatEvent::HelloAnswered(HelloReply::Seated {
            seat: with_hero(card(1, PlayerKind::Guest)),
        })));
        let mut lobby_view = sample_live_view();
        lobby_view.stage = TableStage::Gathering;
        lobby_view.story = None;
        lobby_view.tv_screen = TvScreen::Lobby;
        lobby_view.party_profiles = vec![SeatHeroProfile {
            seat: 1,
            hero_id: 4,
            name: "Aria".to_owned(),
            species: "elf".to_owned(),
            class: "ranger".to_owned(),
            level: 1,
            portrait: None,
            max_hp: Some(12),
            armor_class: Some(15),
            armor_note: None,
            initiative: Some(3),
            speed_feet: Some(30),
            ability_scores: Vec::new(),
            background: None,
            origin_feats: Vec::new(),
            outlook: None,
            skills: Vec::new(),
            languages: Vec::new(),
            equipment: Vec::new(),
            backstory_summary: None,
            backstory_detail: None,
        }];
        assert!(lobby.apply(SeatEvent::ViewLoaded(Box::new(lobby_view))));
        assert!(!lobby.can_go_back(), "lobby root hides Back");

        assert!(lobby.apply(SeatEvent::InspectHero(4)));
        assert!(lobby.can_go_back(), "lobby Hero Inspector shows Back");
        assert!(lobby.apply(SeatEvent::Back));
        assert_eq!(lobby.inspecting_hero(), None);
        assert!(!lobby.can_go_back());
    }

    #[test]
    fn visual_display_mode_round_trips_and_defaults_to_full_frame() {
        use crate::scene::{StoryboardBoard, StoryboardInset, VisualDisplayMode};
        use crate::seat::screen::SeatTap;

        assert_eq!(VisualDisplayMode::default(), VisualDisplayMode::FullFrame);
        assert!(!VisualDisplayMode::FullFrame.is_collage());
        assert!(VisualDisplayMode::CollagePip.is_collage());
        assert!(VisualDisplayMode::CollageStrip.is_collage());

        for mode in VisualDisplayMode::ALL {
            let encoded = serde_json::to_string(&mode).unwrap();
            assert_eq!(encoded, format!("\"{}\"", mode.key()));
            assert_eq!(VisualDisplayMode::from_key(mode.key()), Some(mode));
            let tap = SeatTap::VisualMode(mode);
            assert_eq!(SeatTap::from_action(&tap.action()), Some(tap));
        }

        let board = StoryboardBoard {
            mode: VisualDisplayMode::CollageStrip,
            insets: vec![StoryboardInset {
                id: 7,
                media: "inset-1.png".to_owned(),
                caption: Some("Bronze key glints".to_owned()),
                speaker: Some("Lyra".to_owned()),
                shot: Some("detail_insert".to_owned()),
            }],
        };
        let raw = serde_json::to_string(&board).unwrap();
        let parsed: StoryboardBoard = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed, board);
    }

    #[test]
    fn seat_background_poll_suppresses_rest_while_grpc_healthy_and_falls_back_on_disconnect() {
        use crate::limits::{HIDDEN_SEAT_POLL_MS, SEAT_POLL_MS};
        use crate::seat::wire::{
            SeatPollDecision, seat_background_poll_decision, seat_poll_wait_ms,
        };

        // Live healthy gRPC stream suppresses redundant 2s background REST polls.
        assert_eq!(
            seat_background_poll_decision(true, true, true, false, false),
            SeatPollDecision::Skip
        );
        assert_eq!(seat_poll_wait_ms(true, true, false, 0), HIDDEN_SEAT_POLL_MS);

        // Stream disconnect automatically re-enables 2s foreground REST fallback polling.
        assert_eq!(
            seat_background_poll_decision(true, true, false, false, false),
            SeatPollDecision::Poll
        );
        assert_eq!(seat_poll_wait_ms(true, false, false, 0), SEAT_POLL_MS);

        // Hidden tab slows fallback polling to 30s; visibility wake triggers immediate resync.
        assert_eq!(seat_poll_wait_ms(true, false, true, 0), HIDDEN_SEAT_POLL_MS);
        assert_eq!(
            seat_background_poll_decision(true, true, true, false, true),
            SeatPollDecision::Poll
        );
        assert_eq!(
            seat_background_poll_decision(true, true, true, true, true),
            SeatPollDecision::Skip
        );

        // Pre-seat lobby polling (Room/JoinStatus/Heroes) always polls when visible.
        assert_eq!(
            seat_background_poll_decision(true, false, true, false, false),
            SeatPollDecision::Poll
        );
        assert_eq!(seat_poll_wait_ms(false, true, false, 0), SEAT_POLL_MS);
    }
}
