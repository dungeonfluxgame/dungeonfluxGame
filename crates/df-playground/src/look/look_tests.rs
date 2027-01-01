use super::wire::{
    BodyFrame, BodyRegion, ControlValue, DetailKind, LookDraft, LookVersion, VersionState,
};

fn serde_name<T: serde::Serialize>(value: T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[test]
fn every_closed_key_is_its_serde_name_and_reads_back() {
    for frame in BodyFrame::ALL {
        assert_eq!(frame.key(), serde_name(frame));
        assert_eq!(BodyFrame::from_key(frame.key()), Some(frame));
    }
    for kind in DetailKind::ALL {
        assert_eq!(kind.key(), serde_name(kind));
        assert_eq!(DetailKind::from_key(kind.key()), Some(kind));
    }
    for region in BodyRegion::ALL {
        assert_eq!(region.key(), serde_name(region));
        assert_eq!(BodyRegion::from_key(region.key()), Some(region));
    }
}

#[test]
fn a_draft_reads_numbers_and_choices_and_details_with_where() {
    let draft: LookDraft = serde_json::from_str(
        r#"{"values":{"build":3,"hair_colour":"auburn"},
            "details":[{"kind":"scar","where":"face","what":"across the left cheek"}]}"#,
    )
    .unwrap();
    assert_eq!(draft.values["build"], ControlValue::Number(3));
    assert_eq!(
        draft.values["hair_colour"],
        ControlValue::Choice("auburn".to_owned())
    );
    assert_eq!(draft.details[0].place, BodyRegion::Face);
}

#[test]
fn a_failed_version_carries_its_state_and_cause_beside_its_fields() {
    let version: LookVersion = serde_json::from_str(
        r#"{"id":2,"parent":1,"draft":{},"changes":[],"picture":null,
            "state":"failed","cause":"backend","asked_ms":5,"took_ms":9}"#,
    )
    .unwrap();
    assert!(matches!(version.state, VersionState::Failed { .. }));
    assert!(!version.state.keepable());
}

mod studio_page {
    use crate::look::studio::{LookPage, LookPhase, LookTap};
    use crate::look::wire::{
        BodyFrame, LookControls, LookStudioView, LookVersion, PictureFailure, VersionState,
    };
    use crate::phone_kit::page::{Block, StageState};

    fn version(id: u64, state: VersionState) -> LookVersion {
        LookVersion {
            id,
            parent: None,
            draft: Default::default(),
            changes: Vec::new(),
            picture: Some(format!("look-1-v{id}.png")),
            state,
            asked_ms: 0,
            took_ms: None,
        }
    }

    fn page(kept: Option<u64>, versions: Vec<LookVersion>) -> LookPage {
        LookPage {
            studio: Some(LookStudioView {
                has_hero: true,
                kept,
                versions,
                lock: None,
                no_picture: None,
                model: None,
            }),
            controls: Some(LookControls {
                hero: 1,
                frame: BodyFrame::Medium,
                controls: Vec::new(),
                hero_words: String::new(),
            }),
            ..LookPage::default()
        }
    }

    #[test]
    fn every_tap_reads_back_from_its_action() {
        for tap in [
            LookTap::Choose("hair_colour".to_owned(), "auburn".to_owned()),
            LookTap::Slide("build".to_owned(), 3),
            LookTap::RemoveDetail(2),
            LookTap::ReadDetails,
            LookTap::Refine,
            LookTap::Keep(4),
            LookTap::KeepAndLock(6),
            LookTap::KeepOld(5),
            LookTap::StartAgain,
            LookTap::Roll,
            LookTap::LockIn,
            LookTap::Species("elf".to_owned()),
            LookTap::Class("wizard".to_owned()),
            LookTap::Start,
            LookTap::ToggleActions,
            LookTap::Done,
            LookTap::TakeSeat(7),
            LookTap::PreviewModel3d(crate::path::MODEL_3D_GLB.to_owned()),
            LookTap::RetryModel3d,
            LookTap::View("look-1-v2.png".to_owned()),
            LookTap::ViewNext,
            LookTap::ViewPrevious,
            LookTap::ViewClose,
        ] {
            assert_eq!(LookTap::from_action(&tap.action()), Some(tap));
        }
        assert_eq!(LookTap::from_action("seat:new-hero"), None);
    }

    #[test]
    fn a_hero_with_no_picture_possible_says_why_first_and_locks_in_without_one() {
        use crate::look::wire::NoPicture;
        let mut none = page(None, Vec::new());
        let lock = |page: &LookPage| {
            page.screen()
                .buttons
                .into_iter()
                .find(|button| button.label == "Use This Look")
                .expect("the studio bar has Use This Look")
        };
        // With a picture possible, Save look waits for a kept picture and says so.
        assert!(lock(&none).action.is_none());
        for reason in [NoPicture::NoBasePose, NoPicture::ServiceOff] {
            none.studio.as_mut().expect("a studio").no_picture = Some(reason);
            let screen = none.screen();
            // The reason is the first thing the player reads, above the stage.
            assert!(
                matches!(screen.blocks[0], Block::Notice { .. }),
                "{reason:?}"
            );
            assert!(lock(&none).action.is_some(), "{reason:?}");
        }
    }

    #[test]
    fn with_no_picture_possible_see_my_hero_is_off_with_the_hosts_reason() {
        use crate::look::wire::NoPicture;
        let mut none = page(None, Vec::new());
        let see = |page: &LookPage| {
            page.screen()
                .buttons
                .into_iter()
                .find(|button| button.label == "Generate Portrait")
                .expect("the studio has Generate Portrait")
        };
        assert!(see(&none).action.is_some());
        assert!(see(&none).reason.is_none());
        for reason in [NoPicture::NoBasePose, NoPicture::ServiceOff] {
            none.studio.as_mut().expect("a studio").no_picture = Some(reason);
            let button = see(&none);
            assert!(button.action.is_none(), "{reason:?} offers no tap");
            assert!(
                button
                    .reason
                    .as_deref()
                    .is_some_and(|reason| !reason.is_empty()),
                "{reason:?} says why"
            );
        }
    }

    #[test]
    fn a_locked_hero_with_no_picture_shows_as_text_not_an_empty_silhouette() {
        use crate::look::wire::{LockState, LookLock};
        let mut locked = page(None, Vec::new());
        locked.controls.as_mut().expect("controls").hero_words = "Brenna, Dwarf Cleric".to_owned();
        locked.studio.as_mut().expect("a studio").lock = Some(LookLock {
            hero: 1,
            state: LockState::Locked {
                portrait: None,
                sheet: None,
            },
        });
        assert_eq!(locked.phase(), LookPhase::Locked);
        let Block::Stage {
            picture,
            state,
            words,
            ..
        } = &locked.screen().blocks[0]
        else {
            panic!("the stage comes first");
        };
        assert_eq!(*picture, None);
        assert_eq!(*state, StageState::Ready);
        assert_eq!(words.as_deref(), Some("Brenna, Dwarf Cleric"));
    }

    #[test]
    fn a_locked_heros_3d_figure_is_told_in_one_plain_line_as_the_host_tells_it() {
        use crate::look::wire::{HeroModelFit, HeroModelStage, LockState, LookLock};
        let mut locked = page(None, Vec::new());
        locked.studio.as_mut().expect("a studio").lock = Some(LookLock {
            hero: 1,
            state: LockState::Locked {
                portrait: None,
                sheet: None,
            },
        });
        let lines = |page: &LookPage| -> Vec<String> {
            page.screen()
                .blocks
                .iter()
                .filter_map(|block| match block {
                    Block::Paragraph { text } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        // The host tells of no figure: the phone says nothing of one.
        assert!(lines(&locked).is_empty());

        let ready = |fit| HeroModelStage::Ready { fit };
        let stages = [
            HeroModelStage::Generating,
            HeroModelStage::Rigging,
            HeroModelStage::FittingRig,
            HeroModelStage::AdvisingRigFit,
            ready(None),
            HeroModelStage::Failed,
        ]
        .into_iter()
        .chain(HeroModelFit::ALL.map(|fit| ready(Some(fit))));
        for stage in stages {
            locked.studio.as_mut().expect("a studio").model = Some(stage);
            let told = lines(&locked);
            let [line] = &told[..] else {
                panic!("{stage:?}: one line, not {told:?}");
            };
            let is_standee = matches!(
                stage,
                HeroModelStage::Failed
                    | HeroModelStage::Ready {
                        fit: Some(HeroModelFit::FellBack)
                    }
            );
            assert_eq!(line.contains("standee"), is_standee, "{stage:?}");
            if stage == HeroModelStage::FittingRig {
                assert_eq!(line, "Preparing your hero for battle…");
            }
        }
        for fit in HeroModelFit::ALL {
            assert_eq!(HeroModelFit::from_key(fit.key()), Some(fit));
        }
        let wire = serde_json::to_string(&ready(Some(HeroModelFit::FellBack))).expect("writes");
        assert_eq!(wire, r#"{"stage":"ready","fit":"fell_back"}"#);
    }

    #[test]
    fn model_block_offers_retry_on_failure_and_fallback_only() {
        use crate::look::wire::{HeroModelFit, HeroModelStage, LockState, LookLock};

        let mut locked = page(None, Vec::new());
        locked.studio.as_mut().expect("a studio").lock = Some(LookLock {
            hero: 1,
            state: LockState::Locked {
                portrait: None,
                sheet: None,
            },
        });
        let block_buttons = |page: &LookPage| -> Vec<(String, bool, Option<String>)> {
            page.screen()
                .blocks
                .into_iter()
                .filter_map(|block| match block {
                    Block::Buttons { buttons } => Some(buttons),
                    _ => None,
                })
                .flatten()
                .map(|btn| (btn.label, btn.enabled, btn.action))
                .collect()
        };

        for stage in [
            HeroModelStage::Failed,
            HeroModelStage::Ready {
                fit: Some(HeroModelFit::FellBack),
            },
        ] {
            locked.sending = false;
            locked.studio.as_mut().expect("a studio").model = Some(stage);
            let buttons = block_buttons(&locked);
            assert_eq!(
                buttons,
                vec![(
                    "Retry Hero Model".to_owned(),
                    true,
                    Some(LookTap::RetryModel3d.action()),
                )],
                "{stage:?} should offer Retry Hero Model"
            );

            // While a request is in flight, the retry button is disabled.
            locked.sending = true;
            let disabled = block_buttons(&locked);
            assert_eq!(
                disabled,
                vec![("Retry Hero Model".to_owned(), false, None)],
                "{stage:?} disables retry while sending"
            );
        }

        locked.sending = false;
        for in_progress in [
            HeroModelStage::Generating,
            HeroModelStage::Rigging,
            HeroModelStage::FittingRig,
            HeroModelStage::AdvisingRigFit,
        ] {
            locked.studio.as_mut().expect("a studio").model = Some(in_progress);
            assert!(
                block_buttons(&locked).is_empty(),
                "{in_progress:?} must not show retry or preview buttons"
            );
        }
    }

    #[test]
    fn model_block_offers_3d_glb_preview_when_ready_without_fallback() {
        use crate::look::wire::{HeroModelFit, HeroModelStage, LockState, LookLock};

        let mut locked = page(None, Vec::new());
        locked.studio.as_mut().expect("a studio").lock = Some(LookLock {
            hero: 1,
            state: LockState::Locked {
                portrait: None,
                sheet: None,
            },
        });
        let expected_action =
            LookTap::PreviewModel3d(crate::path::MODEL_3D_GLB.to_owned()).action();
        assert!(expected_action.contains(crate::path::MODEL_3D_GLB));

        for stage in [
            HeroModelStage::Ready { fit: None },
            HeroModelStage::Ready {
                fit: Some(HeroModelFit::Fitted),
            },
            HeroModelStage::Ready {
                fit: Some(HeroModelFit::Advised),
            },
            HeroModelStage::Ready {
                fit: Some(HeroModelFit::FittedWithWarnings),
            },
        ] {
            locked.studio.as_mut().expect("a studio").model = Some(stage);
            let buttons: Vec<(String, bool, Option<String>)> = locked
                .screen()
                .blocks
                .into_iter()
                .filter_map(|block| match block {
                    Block::Buttons { buttons } => Some(buttons),
                    _ => None,
                })
                .flatten()
                .map(|btn| (btn.label, btn.enabled, btn.action))
                .collect();
            assert_eq!(
                buttons,
                vec![(
                    "Preview Hero".to_owned(),
                    true,
                    Some(expected_action.clone()),
                )],
                "{stage:?} should offer 3D GLB preview action"
            );
        }
    }

    #[test]
    fn a_start_card_is_drawn_with_its_own_icon_and_a_generic_one_without() {
        use crate::look::wire::{LookStartOptions, StartCard};
        use crate::overlay::Glyph;
        let card = |id: &str, icon: Option<&str>| StartCard {
            id: id.to_owned(),
            label: id.to_owned(),
            line: String::new(),
            picture: None,
            icon: icon.map(str::to_owned),
        };
        let start = LookPage {
            studio: Some(LookStudioView {
                has_hero: false,
                kept: None,
                versions: Vec::new(),
                lock: None,
                no_picture: None,
                model: None,
            }),
            options: Some(LookStartOptions {
                species: vec![
                    card("dragonborn", Some("flame")),
                    card("human", None),
                    card("odd", Some("no-such-glyph")),
                ],
                classes: vec![card("wizard", Some("book"))],
            }),
            ..LookPage::default()
        };
        let glyphs: Vec<Vec<Option<Glyph>>> = start
            .screen()
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Cards { cards, .. } => Some(cards.iter().map(|card| card.glyph).collect()),
                _ => None,
            })
            .collect();
        assert_eq!(
            glyphs,
            vec![
                vec![Some(Glyph::Flame), Some(Glyph::Crown), Some(Glyph::Crown)],
                vec![Some(Glyph::Book)],
            ]
        );
    }

    #[test]
    fn the_refine_machine_is_read_from_the_hosts_versions() {
        let refining = page(
            Some(1),
            vec![
                version(1, VersionState::Ready),
                version(2, VersionState::Pending),
            ],
        );
        assert_eq!(refining.phase(), LookPhase::Refining(2));
        let comparing = page(
            Some(1),
            vec![
                version(1, VersionState::Ready),
                version(2, VersionState::Ready),
            ],
        );
        assert_eq!(comparing.phase(), LookPhase::Comparing(2));
        assert!(matches!(
            comparing.screen().blocks[0],
            Block::Compare { .. }
        ));
        let stale = page(
            Some(1),
            vec![
                version(1, VersionState::Ready),
                version(2, VersionState::Stale),
            ],
        );
        assert_eq!(stale.phase(), LookPhase::Editing);
    }

    #[test]
    fn a_failed_picture_keeps_the_kept_one_on_the_stage() {
        let failed = VersionState::Failed {
            cause: PictureFailure::Backend,
        };
        let page = page(
            Some(1),
            vec![version(1, VersionState::Ready), version(2, failed)],
        );
        assert_eq!(page.phase(), LookPhase::Editing);
        let Block::Stage { picture, state, .. } = &page.screen().blocks[0] else {
            panic!("the stage comes first");
        };
        assert_eq!(picture.as_deref(), Some("look-1-v1.png"));
        assert_eq!(*state, StageState::Failed);
    }

    #[test]
    fn a_control_change_and_a_removed_detail_stay_on_the_phone() {
        let mut page = page(None, Vec::new());
        page.draft.details.push(crate::look::wire::LookDetail {
            kind: crate::look::wire::DetailKind::Scar,
            place: crate::look::wire::BodyRegion::Face,
            what: "a scar".to_owned(),
        });
        assert!(page.apply_local(&LookTap::Slide("build".to_owned(), 4)));
        assert!(page.apply_local(&LookTap::RemoveDetail(0)));
        assert!(page.draft.details.is_empty());
        assert!(!page.apply_local(&LookTap::Refine));
    }

    #[test]
    fn the_viewer_opens_a_new_picture_with_keep_and_steps_through_the_versions() {
        let mut page = page(
            Some(1),
            vec![
                version(1, VersionState::Ready),
                version(2, VersionState::Ready),
            ],
        );
        assert!(page.apply_local(&LookTap::View("look-1-v2.png".to_owned())));
        let viewer = page.screen().viewer.unwrap();
        assert_eq!(viewer.item.label, "New");
        assert_eq!(viewer.item.buttons.len(), 2);
        assert_eq!(viewer.next, None);
        assert!(page.apply_local(&LookTap::ViewPrevious));
        let viewer = page.screen().viewer.unwrap();
        assert_eq!(viewer.item.label, "Version 1, kept");
        assert!(!page.apply_local(&LookTap::ViewPrevious));
        assert!(page.apply_local(&LookTap::ViewClose));
        assert_eq!(page.screen().viewer, None);
    }

    #[test]
    fn start_and_studio_screens_offer_back_navigation_without_leaving_the_table() {
        use crate::look::wire::{LookStartOptions, StartCard};
        let start = LookPage {
            studio: Some(LookStudioView {
                has_hero: false,
                kept: None,
                versions: Vec::new(),
                lock: None,
                no_picture: None,
                model: None,
            }),
            options: Some(LookStartOptions {
                species: vec![StartCard {
                    id: "elf".to_owned(),
                    label: "Elf".to_owned(),
                    line: String::new(),
                    picture: None,
                    icon: None,
                }],
                classes: vec![StartCard {
                    id: "wizard".to_owned(),
                    label: "Wizard".to_owned(),
                    line: String::new(),
                    picture: None,
                    icon: None,
                }],
            }),
            ..LookPage::default()
        };
        let start_buttons = start.screen().buttons;
        assert!(
            !start_buttons.iter().any(|button| {
                button.action == Some(LookTap::Done.action()) || button.label.contains("Back")
            }),
            "Look Studio header owns ← Back; start screen must not render a lower Back button"
        );
        assert!(
            LookPage::default().screen().buttons.is_empty(),
            "Look Studio loading screen must not render a lower Back button"
        );

        let editing = page(None, Vec::new());
        assert!(
            !editing
                .screen()
                .drawer_buttons
                .iter()
                .any(|button| button.label == "Back"),
            "Look Studio header already owns ← Back; overflow menu must not duplicate Back"
        );

        let comparing = page(
            Some(1),
            vec![
                version(1, VersionState::Ready),
                version(2, VersionState::Ready),
            ],
        );
        assert!(comparing.screen().drawer_buttons.is_empty());
    }

    #[test]
    fn studio_renders_one_clear_description_field_in_initial_and_refine_states() {
        use crate::look::studio::{REFINE_PROMPT_FIELD_ID, combine_refine_prompt};
        use crate::look::wire::{ControlKind, LookControl, LookOption};

        let sample_control = || LookControl {
            id: "hair_colour".to_owned(),
            label: "Hair colour".to_owned(),
            kind: ControlKind::Chip {
                options: vec![LookOption {
                    id: "silver".to_owned(),
                    label: "Silver".to_owned(),
                    colour: None,
                }],
            },
            default: super::ControlValue::Choice("silver".to_owned()),
        };

        // Initial creation: exactly one description box paired with Auto-fill traits.
        let mut initial = page(None, Vec::new());
        initial.controls.as_mut().unwrap().controls = vec![sample_control()];
        let initial_screen = initial.screen();
        let initial_fields: Vec<(&str, Option<&str>, Option<&str>)> = initial_screen
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Field {
                    label, id, message, ..
                } => Some((label.as_str(), id.as_deref(), message.as_deref())),
                _ => None,
            })
            .collect();
        assert_eq!(initial_fields.len(), 1);
        assert_eq!(initial_fields[0].0, "Describe your hero's look");
        assert_eq!(initial_fields[0].1, Some(REFINE_PROMPT_FIELD_ID));
        assert!(initial_fields[0].2.is_some_and(
            |msg| msg.contains("Generate Portrait") && msg.contains("Auto-fill traits")
        ));
        assert!(initial_screen.blocks.iter().any(|block| match block {
            Block::Buttons { buttons } => buttons.iter().any(|btn| {
                btn.label == "Auto-fill traits" && btn.action == Some(LookTap::ReadDetails.action())
            }),
            _ => false,
        }));

        // Kept portrait (refine state): exactly one portrait-edit box and clearly labeled traits.
        let mut kept_page = page(Some(1), vec![version(1, VersionState::Ready)]);
        kept_page.controls.as_mut().unwrap().controls = vec![sample_control()];
        let refine_screen = kept_page.screen();
        let refine_fields: Vec<(&str, Option<&str>, Option<&str>)> = refine_screen
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Field {
                    label, id, message, ..
                } => Some((label.as_str(), id.as_deref(), message.as_deref())),
                _ => None,
            })
            .collect();
        assert_eq!(refine_fields.len(), 1);
        assert_eq!(refine_fields[0].0, "What should change on this picture?");
        assert_eq!(refine_fields[0].1, Some(REFINE_PROMPT_FIELD_ID));
        assert!(
            refine_fields[0]
                .2
                .is_some_and(|msg| msg.contains("Refine Look"))
        );
        assert!(refine_screen.blocks.iter().any(|block| matches!(
            block,
            Block::Caption { text } if text == "Optional: adjust base traits"
        )));
        assert!(!refine_screen.blocks.iter().any(|block| matches!(
            block,
            Block::Buttons { buttons }
                if buttons.iter().any(|btn| btn.action == Some(LookTap::ReadDetails.action()))
        )));

        // Comparing and Refining hide free-text editing boxes so review stays uncluttered.
        let comparing = page(
            Some(1),
            vec![
                version(1, VersionState::Ready),
                version(2, VersionState::Ready),
            ],
        );
        assert!(
            !comparing
                .screen()
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Field { .. }))
        );

        // ALPHA-015 forwarding: typed text is always carried faithfully in refine_ask.
        let from_initial = initial.refine_ask(Some("silver hair and amber eyes"), None);
        assert_eq!(from_initial.kept, None);
        assert_eq!(
            from_initial.prompt.as_deref(),
            Some("silver hair and amber eyes")
        );

        let from_words_fallback = initial.refine_ask(Some("   "), Some("weathered green cloak"));
        assert_eq!(
            from_words_fallback.prompt.as_deref(),
            Some("weathered green cloak")
        );

        let from_refine = kept_page.refine_ask(Some("add a brass spyglass"), Some(""));
        assert_eq!(from_refine.kept, Some(1));
        assert_eq!(from_refine.prompt.as_deref(), Some("add a brass spyglass"));

        let combined = kept_page.refine_ask(
            Some("silver-blue robes"),
            Some("scar across the left cheek"),
        );
        assert_eq!(
            combined.prompt.as_deref(),
            Some("silver-blue robes\nscar across the left cheek")
        );
        assert_eq!(
            combine_refine_prompt(Some("glowing eyes"), Some("glowing eyes")).as_deref(),
            Some("glowing eyes")
        );
        assert_eq!(combine_refine_prompt(Some("  "), None), None);
    }

    #[test]
    fn action_drawer_starts_collapsed_toggles_secondary_actions_and_keeps_review_compact() {
        // Initial editing: compact 1-row bar with Generate + Save look; drawer starts collapsed.
        let mut editing = page(None, Vec::new());
        let collapsed = editing.screen();
        assert!(!collapsed.drawer_open);
        assert_eq!(collapsed.buttons.len(), 2);
        assert_eq!(collapsed.buttons[0].label, "Generate Portrait");
        assert_eq!(collapsed.buttons[1].label, "Use This Look");
        let drawer_labels: Vec<&str> = collapsed
            .drawer_buttons
            .iter()
            .map(|btn| btn.label.as_str())
            .collect();
        assert_eq!(drawer_labels, vec!["Roll a hero"]);

        // Tapping the toggle opens the drawer with Roll a hero (Back stays in the header only).
        assert!(editing.apply_local(&LookTap::ToggleActions));
        let opened = editing.screen();
        assert!(opened.drawer_open);
        assert_eq!(opened.drawer_buttons.len(), 1);

        // Tapping the toggle again collapses it cleanly.
        assert!(editing.apply_local(&LookTap::ToggleActions));
        assert!(!editing.screen().drawer_open);

        // Kept portrait editing: primary CTA is Preview beside Save look; drawer has Roll new.
        let mut kept = page(Some(1), vec![version(1, VersionState::Ready)]);
        assert!(!kept.screen().drawer_open);
        assert_eq!(kept.screen().buttons.len(), 2);
        assert_eq!(kept.screen().buttons[0].label, "Use This Look");
        assert_eq!(kept.screen().buttons[1].label, "Refine Look");
        assert!(kept.apply_local(&LookTap::ToggleActions));
        assert!(kept.screen().drawer_open);
        // Opening a picture full screen also collapses the drawer.
        assert!(kept.apply_local(&LookTap::View("look-1-v1.png".to_owned())));
        assert!(!kept.screen().drawer_open);

        // Preview review (first portrait): Edit this image + Try again + Lock in; header owns Back.
        let first_preview = page(None, vec![version(1, VersionState::Ready)]);
        let review = first_preview.screen();
        assert!(!review.drawer_open);
        let bar_labels: Vec<&str> = review
            .buttons
            .iter()
            .map(|btn| btn.label.as_str())
            .collect();
        assert_eq!(
            bar_labels,
            vec!["Use This Look", "Refine Look", "Try Again"]
        );
        assert!(review.drawer_buttons.is_empty());

        // Preview review (refining kept portrait): Keep it + Keep the old one in compact row.
        let comparing = page(
            Some(1),
            vec![
                version(1, VersionState::Ready),
                version(2, VersionState::Ready),
            ],
        );
        let compare_screen = comparing.screen();
        let compare_labels: Vec<&str> = compare_screen
            .buttons
            .iter()
            .map(|btn| btn.label.as_str())
            .collect();
        assert_eq!(compare_labels, vec!["Use New Look", "Keep Previous"]);
        assert!(!compare_screen.drawer_open);
    }

    #[test]
    fn first_render_exposes_edit_try_again_and_lock_in_actions() {
        use crate::phone_kit::shell::ButtonKind;

        let mut first = page(None, vec![version(1, VersionState::Ready)]);
        assert_eq!(first.phase(), LookPhase::Comparing(1));
        let screen = first.screen();

        let Block::Stage {
            picture,
            state,
            caption,
            ..
        } = &screen.blocks[0]
        else {
            panic!("first render shows the portrait stage first");
        };
        assert_eq!(picture.as_deref(), Some("look-1-v1.png"));
        assert_eq!(*state, StageState::Ready);
        assert_eq!(
            caption,
            "Your first look. Edit it, try a fresh roll, or lock it in."
        );

        let summary: Vec<(&str, ButtonKind, bool, Option<&str>)> = screen
            .buttons
            .iter()
            .map(|btn| {
                (
                    btn.label.as_str(),
                    btn.kind,
                    btn.enabled,
                    btn.action.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (
                    "Use This Look",
                    ButtonKind::Primary,
                    true,
                    Some("look:keep-lock:1"),
                ),
                (
                    "Refine Look",
                    ButtonKind::Secondary,
                    true,
                    Some("look:keep:1"),
                ),
                (
                    "Try Again",
                    ButtonKind::Secondary,
                    true,
                    Some("look:keep-old:1"),
                ),
            ]
        );

        // Opening the first render full screen offers the exact same three choices.
        assert!(first.apply_local(&LookTap::View("look-1-v1.png".to_owned())));
        let viewer = first.screen().viewer.expect("viewer open");
        let viewer_labels: Vec<(&str, Option<&str>)> = viewer
            .item
            .buttons
            .iter()
            .map(|btn| (btn.label.as_str(), btn.action.as_deref()))
            .collect();
        assert_eq!(
            viewer_labels,
            vec![
                ("Use This Look", Some("look:keep-lock:1")),
                ("Refine Look", Some("look:keep:1")),
                ("Try Again", Some("look:keep-old:1")),
            ]
        );

        // While a request is in flight, all three first-render actions are disabled.
        first.sending = true;
        assert!(
            first
                .screen()
                .buttons
                .iter()
                .all(|btn| !btn.enabled && btn.action.is_none())
        );
    }

    #[test]
    fn locked_screen_renders_expression_progress_and_ready_poses_below_model_block() {
        use std::collections::BTreeMap;

        use crate::look::wire::{
            ExpressionManifestView, ExpressionSetEntryView, ExpressionSetStatusView,
            HeroModelStage, LockState, LookLock,
        };

        const SLOTS: [&str; 14] = [
            "talking",
            "joy",
            "irritation",
            "fear",
            "sadness",
            "surprise",
            "trust",
            "pride",
            "amusement",
            "attraction",
            "disgust",
            "embarrassment",
            "affection",
            "jealousy",
        ];

        let make_manifest = |status_of: &dyn Fn(&str) -> ExpressionSetStatusView,
                             tier1_complete: bool,
                             tier2_complete: bool| {
            let mut sets = BTreeMap::new();
            for (index, key) in SLOTS.into_iter().enumerate() {
                let tier = if index < 6 { 1 } else { 2 };
                let status = status_of(key);
                let frames = if status == ExpressionSetStatusView::Ready {
                    vec![
                        format!("expressions/hero-1/{key}-1.png"),
                        format!("expressions/hero-1/{key}-2.png"),
                        format!("expressions/hero-1/{key}-3.png"),
                    ]
                } else {
                    Vec::new()
                };
                sets.insert(
                    key.to_owned(),
                    ExpressionSetEntryView {
                        key: key.to_owned(),
                        tier,
                        status,
                        frames,
                    },
                );
            }
            ExpressionManifestView {
                schema_version: 1,
                actor_key: "hero-1".to_owned(),
                portrait_revision: "rev123".to_owned(),
                tier1_complete,
                tier2_complete,
                sets,
            }
        };

        let find_heading = |blocks: &[Block]| -> Option<(String, Option<String>)> {
            blocks.iter().find_map(|block| match block {
                Block::Heading { text, caption } => Some((text.clone(), caption.clone())),
                _ => None,
            })
        };
        let find_strip = |blocks: &[Block]| -> Vec<(String, Option<String>, Option<String>, bool)> {
            blocks
                .iter()
                .find_map(|block| match block {
                    Block::Strip { label, items } if label == "Expression poses" => Some(
                        items
                            .iter()
                            .map(|item| {
                                (
                                    item.label.clone(),
                                    item.picture.clone(),
                                    item.action.clone(),
                                    item.selected,
                                )
                            })
                            .collect(),
                    ),
                    _ => None,
                })
                .expect("expression poses strip rendered")
        };

        let mut locked = page(None, Vec::new());
        locked.studio.as_mut().expect("a studio").lock = Some(LookLock {
            hero: 1,
            state: LockState::Locked {
                portrait: Some("portrait-1.png".to_owned()),
                sheet: None,
            },
        });
        locked.studio.as_mut().expect("a studio").model = Some(HeroModelStage::Generating);

        // When expressions is None, locked_screen stays clean (no expression heading or strip).
        let clean = locked.screen();
        let clean_paragraphs: Vec<&str> = clean
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(clean_paragraphs, vec!["Preparing your hero for battle…"]);
        assert!(find_heading(&clean.blocks).is_none());
        assert!(
            !clean
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Strip { .. }))
        );

        // 0/14 ready: all 14 slots render immediately in canonical order with Rendering/Queued.
        locked.expressions = Some(make_manifest(
            &|key| {
                if key == "talking" {
                    ExpressionSetStatusView::Generating
                } else {
                    ExpressionSetStatusView::Pending
                }
            },
            false,
            false,
        ));
        let zero_ready = locked.screen();
        assert_eq!(
            find_heading(&zero_ready.blocks),
            Some((
                "Hero expressions (0/14)".to_owned(),
                Some("More poses arriving in the background.".to_owned()),
            ))
        );
        let zero_items = find_strip(&zero_ready.blocks);
        assert_eq!(zero_items.len(), 14);
        assert_eq!(
            zero_items[0],
            ("Talking · Rendering...".to_owned(), None, None, true)
        );
        assert_eq!(
            zero_items[1],
            ("Joy · Queued".to_owned(), None, None, false)
        );
        assert_eq!(
            zero_items[13],
            ("Jealousy · Queued".to_owned(), None, None, false)
        );

        // 2/14 ready: ready slots are clickable thumbnails, others show Rendering/Retry/Queued.
        locked.expressions = Some(make_manifest(
            &|key| match key {
                "talking" | "joy" => ExpressionSetStatusView::Ready,
                "irritation" => ExpressionSetStatusView::Generating,
                "fear" => ExpressionSetStatusView::Failed,
                _ => ExpressionSetStatusView::Pending,
            },
            false,
            false,
        ));
        let in_progress = locked.screen();
        assert_eq!(
            find_heading(&in_progress.blocks),
            Some((
                "Hero expressions (2/14)".to_owned(),
                Some("More poses arriving in the background.".to_owned()),
            ))
        );
        let strip_items = find_strip(&in_progress.blocks);
        assert_eq!(strip_items.len(), 14);
        assert_eq!(
            strip_items[0],
            (
                "Talking".to_owned(),
                Some("expressions/hero-1/talking-1.png".to_owned()),
                Some("look:view:expressions/hero-1/talking-1.png".to_owned()),
                false,
            )
        );
        assert_eq!(
            strip_items[1],
            (
                "Joy".to_owned(),
                Some("expressions/hero-1/joy-1.png".to_owned()),
                Some("look:view:expressions/hero-1/joy-1.png".to_owned()),
                false,
            )
        );
        assert_eq!(
            strip_items[2],
            ("Irritation · Rendering...".to_owned(), None, None, true)
        );
        assert_eq!(
            strip_items[3],
            ("Fear · Retry".to_owned(), None, None, false)
        );
        assert_eq!(
            strip_items[4],
            ("Sadness · Queued".to_owned(), None, None, false)
        );
        assert_eq!(
            strip_items[6],
            ("Trust · Queued".to_owned(), None, None, false)
        );

        // Tapping a ready expression pose opens it in the full-screen viewer.
        assert!(locked.apply_local(&LookTap::View(
            "expressions/hero-1/talking-1.png".to_owned()
        )));
        let viewer = locked.screen().viewer.expect("expression pose viewer open");
        assert_eq!(viewer.item.label, "Talking");
        assert_eq!(viewer.item.picture, "expressions/hero-1/talking-1.png");

        // Fully complete manifest renders the ready summary with total full-body pose count.
        locked.expressions = Some(make_manifest(
            &|_| ExpressionSetStatusView::Ready,
            true,
            true,
        ));
        let done_screen = locked.screen();
        assert_eq!(
            find_heading(&done_screen.blocks),
            Some((
                "Hero expressions ready (14/14)".to_owned(),
                Some("Tap any pose to view.".to_owned()),
            ))
        );
        let done_items = find_strip(&done_screen.blocks);
        assert_eq!(done_items.len(), 14);
        assert!(
            done_items
                .iter()
                .all(|(_, pic, act, sel)| pic.is_some() && act.is_some() && !sel)
        );
    }

    #[test]
    fn prompt_state_survives_pending_hide_redraws_and_drives_prompt_only_generation_and_refine() {
        use crate::look::studio::{LookPendingAction, REFINE_PROMPT_FIELD_ID};

        let field_value_of = |page: &LookPage| -> Option<String> {
            page.screen()
                .blocks
                .into_iter()
                .find_map(|block| match block {
                    Block::Field { id, value, .. }
                        if id.as_deref() == Some(REFINE_PROMPT_FIELD_ID) =>
                    {
                        Some(value)
                    }
                    _ => None,
                })
        };

        // 1. Initial prompt-only generation: stored prompt renders into the field, survives an
        //    optimistic pending_action hide (BL-17), and still populates refine_ask(None, None).
        let mut initial = page(None, Vec::new());
        initial.prompt = "braided silver hair, weathered green cloak, warm smile".to_owned();
        assert_eq!(
            field_value_of(&initial).as_deref(),
            Some("braided silver hair, weathered green cloak, warm smile")
        );

        // Entering optimistic generation hides the textarea, but stored prompt is NOT lost.
        initial.sending = true;
        initial.pending_action = Some(LookPendingAction::GeneratingPortrait);
        assert_eq!(field_value_of(&initial), None);
        let ask_while_hidden = initial.refine_ask(None, None);
        assert_eq!(ask_while_hidden.kept, None);
        assert_eq!(
            ask_while_hidden.prompt.as_deref(),
            Some("braided silver hair, weathered green cloak, warm smile")
        );

        // If the request fails and pending_action clears, the field reappears with the prompt intact.
        initial.sending = false;
        initial.pending_action = None;
        assert_eq!(
            field_value_of(&initial).as_deref(),
            Some("braided silver hair, weathered green cloak, warm smile")
        );

        // An explicit empty live DOM value (`Some("")`) still overrides stored text cleanly.
        assert_eq!(initial.refine_ask(Some(""), None).prompt, None);

        // 2. Prompt-only iterative refinement against a kept portrait (zero trait changes).
        let mut kept = page(Some(1), vec![version(1, VersionState::Ready)]);
        kept.prompt = "give them a braided beard and lantern".to_owned();
        assert_eq!(
            field_value_of(&kept).as_deref(),
            Some("give them a braided beard and lantern")
        );
        kept.sending = true;
        kept.pending_action = Some(LookPendingAction::RefiningPortrait);
        assert_eq!(field_value_of(&kept), None);
        let refine_ask = kept.refine_ask(None, None);
        assert_eq!(refine_ask.kept, Some(1));
        assert_eq!(
            refine_ask.prompt.as_deref(),
            Some("give them a braided beard and lantern")
        );
    }
}

#[test]
fn every_refusal_kind_reads_back_from_its_tag_and_a_seat_refusal_reads_on_every_route() {
    use super::wire::LookErrorKind;
    use crate::dev_reply::ErrorTag;
    use crate::pages::wire::PagesErrorKind;
    use crate::seat::wire::SeatErrorKind;
    for kind in SeatErrorKind::ALL {
        assert_eq!(kind.key(), serde_name(kind));
        assert_eq!(SeatErrorKind::from_tag(kind.key()), Some(kind));
        // A tag both lists have (`invalid_body`, `storage`) reads as the look route's own.
        let look_own = LookErrorKind::ALL
            .into_iter()
            .any(|own| own.key() == kind.key());
        if !look_own {
            assert_eq!(
                LookErrorKind::from_tag(kind.key()),
                Some(LookErrorKind::Seat(kind))
            );
        }
        assert_eq!(
            PagesErrorKind::from_tag(kind.key()),
            Some(PagesErrorKind::Seat(kind))
        );
    }
    for kind in LookErrorKind::ALL
        .into_iter()
        .filter(|kind| *kind != LookErrorKind::StudioUnavailable)
    {
        assert_eq!(LookErrorKind::from_tag(kind.key()), Some(kind));
    }
    for tag in ["studio_unreadable", "studio_invalid", "studio_rejected"] {
        assert_eq!(
            LookErrorKind::from_tag(tag),
            Some(LookErrorKind::StudioUnavailable)
        );
    }
    for kind in [
        PagesErrorKind::Memory,
        PagesErrorKind::UnknownLine,
        PagesErrorKind::NothingShown,
    ] {
        assert_eq!(PagesErrorKind::from_tag(kind.key()), Some(kind));
    }
}

#[test]
fn the_words_reading_moves_the_controls_it_set_and_adds_its_chips_once() {
    use super::studio::LookPage;
    use super::wire::{
        ControlKind, LookControl, LookControls, LookDetail, LookDetails, LookOption,
    };
    let chip = |id: &str, options: &[&str]| LookControl {
        id: id.to_owned(),
        label: id.to_owned(),
        kind: ControlKind::Chip {
            options: options
                .iter()
                .map(|option| LookOption {
                    id: (*option).to_owned(),
                    label: (*option).to_owned(),
                    colour: None,
                })
                .collect(),
        },
        default: ControlValue::Choice(options[0].to_owned()),
    };
    let spectacles = LookDetail {
        kind: DetailKind::Other,
        place: BodyRegion::Face,
        what: "round wire-rimmed spectacles".to_owned(),
    };
    let mut page = LookPage {
        controls: Some(LookControls {
            hero: 8,
            frame: BodyFrame::Medium,
            controls: vec![
                chip("presentation", &["woman", "man"]),
                chip("hair_colour", &["brown", "white"]),
            ],
            hero_words: String::new(),
        }),
        ..LookPage::default()
    };
    page.draft.details.push(spectacles.clone());
    let read = LookDetails {
        values: [
            ("presentation", ControlValue::Choice("woman".to_owned())),
            ("hair_colour", ControlValue::Choice("white".to_owned())),
            // A control this hero is not shown stays out of the draft.
            ("horns", ControlValue::Choice("curled".to_owned())),
        ]
        .into_iter()
        .map(|(id, value)| (id.to_owned(), value))
        .collect(),
        details: vec![spectacles.clone()],
    };
    page.apply_details(read);
    assert_eq!(
        page.draft.values.get("presentation"),
        Some(&ControlValue::Choice("woman".to_owned()))
    );
    assert_eq!(
        page.draft.values.get("hair_colour"),
        Some(&ControlValue::Choice("white".to_owned()))
    );
    assert!(!page.draft.values.contains_key("horns"));
    assert_eq!(page.draft.details, vec![spectacles]);
}

#[test]
fn expression_manifest_view_deserializes_server_json_and_counts_ready_sets() {
    use super::wire::{ExpressionManifestView, ExpressionSetStatusView};

    let manifest: ExpressionManifestView = serde_json::from_str(
        r#"{
            "schema_version": 1,
            "actor_key": "hero-42",
            "portrait_revision": "abcdef0123456789",
            "tier1_complete": false,
            "tier2_complete": false,
            "sets": {
                "talking": {
                    "key": "talking",
                    "tier": 1,
                    "status": "ready",
                    "frames": [
                        "expressions/hero-42/talking-1.png",
                        "expressions/hero-42/talking-2.png",
                        "expressions/hero-42/talking-3.png"
                    ]
                },
                "joy": {
                    "key": "joy",
                    "tier": 1,
                    "status": "generating",
                    "frames": []
                },
                "fear": {
                    "key": "fear",
                    "tier": 1,
                    "status": "pending",
                    "frames": []
                },
                "trust": {
                    "key": "trust",
                    "tier": 2,
                    "status": "failed",
                    "frames": []
                },
                "sadness": {
                    "key": "sadness",
                    "tier": 1,
                    "status": "ready",
                    "frames": []
                }
            }
        }"#,
    )
    .expect("server expression manifest JSON deserializes");

    assert_eq!(manifest.schema_version, 1);
    assert_eq!(manifest.actor_key, "hero-42");
    assert_eq!(manifest.portrait_revision, "abcdef0123456789");
    assert!(!manifest.tier1_complete);
    assert!(!manifest.tier2_complete);
    assert_eq!(
        manifest.sets["talking"].status,
        ExpressionSetStatusView::Ready
    );
    assert_eq!(manifest.sets["talking"].tier, 1);
    assert_eq!(manifest.sets["talking"].frames.len(), 3);
    assert_eq!(
        manifest.sets["joy"].status,
        ExpressionSetStatusView::Generating
    );
    assert_eq!(
        manifest.sets["fear"].status,
        ExpressionSetStatusView::Pending
    );
    assert_eq!(
        manifest.sets["trust"].status,
        ExpressionSetStatusView::Failed
    );
    // Only sets with status == Ready and non-empty frames count as ready.
    assert_eq!(manifest.ready_counts(), (1, 5));
}
