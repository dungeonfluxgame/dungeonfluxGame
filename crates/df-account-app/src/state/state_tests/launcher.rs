//! The game launcher (`state/launcher_flow.rs`): the Play now tab and the settings on the session
//! page.

use super::*;
use crate::wire::{ApiError, ErrorCode, PacePreset};
use crate::wire_campaign::{
    CampaignDraft, CampaignSettingsView, ContentRating, FundingModel, FundingNote, GameLaunchView,
    HeroChoice, JoinMode, LauncherSettings, LauncherSettingsView, LobbyView, PictureDefault,
    PictureQuality, PlacementView, PlayNowView, StartView, StoryTone, ViolenceDescription,
    WizardCatalog,
};

fn opened_tab(operation: Option<&str>, replace: Option<&str>) -> (Model, Vec<Effect>) {
    let mut model = Model::default();
    model.update(Msg::Started {
        route: Route::launcher_new(
            Some("town-to-tomb".to_owned()),
            operation.map(str::to_owned),
            replace.map(str::to_owned),
        ),
        offset_east_minutes: 0,
    });
    let effects = deliver(&mut model, Reply::Session(Ok(signed_in(true))));
    (model, effects)
}

fn play_now_view() -> PlayNowView {
    PlayNowView {
        campaign_id: "0c".to_owned(),
        lobby: LobbyView {
            session_id: "5e".to_owned(),
            campaign_id: "0c".to_owned(),
            campaign_name: "Town to Tomb".to_owned(),
            can_manage: true,
            start_blockers: Vec::new(),
            members: Vec::new(),
            funding_note: FundingNote::NoChargeUntilHostStarts,
            has_started: false,
            poll_seconds: 3,
        },
    }
}

fn kept(model: &mut Model, operation: &str, is_kept: bool) -> Vec<Effect> {
    model.update(Msg::LauncherKeyChecked {
        operation: operation.to_owned(),
        is_kept,
    })
}

#[test]
fn the_launcher_tab_presses_play_now_by_itself_only_under_the_key_the_dashboard_kept() {
    let (mut model, effects) = opened_tab(Some("0a1b"), None);
    assert!(has_effect(
        &effects,
        &Effect::CheckLauncherKey("0a1b".to_owned())
    ));
    assert!(calls(&effects).is_empty());
    let effects = kept(&mut model, "0a1b", true);
    let Some(ApiCall::PlayNow(request)) = first_call(&effects) else {
        panic!("Play now is pressed: {effects:?}");
    };
    assert_eq!(request.operation, "0a1b");
    assert_eq!(request.adventure_id.as_deref(), Some("town-to-tomb"));
    // The price is approved in the lobby, never by this press.
    assert!(request.quote.is_none() && request.replace_session_id.is_none());
}

#[test]
fn a_launcher_link_from_anywhere_else_waits_for_the_hosts_start() {
    let (mut model, _) = opened_tab(Some("0a1b"), None);
    assert!(calls(&kept(&mut model, "0a1b", false)).is_empty());
    // An answer about another key changes nothing.
    assert!(calls(&kept(&mut model, "0c", true)).is_empty());
    let effects = click(&mut model, Intent::PlayAdventure("town-to-tomb".to_owned()));
    assert!(matches!(
        first_call(&effects),
        Some(ApiCall::PlayNow(request)) if request.operation == "0a1b"
    ));
}

#[test]
fn a_launcher_tab_without_a_key_keeps_the_one_it_is_given_in_its_address_and_waits() {
    let (mut model, effects) = opened_tab(None, None);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
    let generation = model.generation;
    let effects = model.update(Msg::OperationIssued {
        generation,
        slot: OperationSlot::Primary,
        result: Ok(crate::wire::OperationView {
            operation: "0c0d".to_owned(),
        }),
    });
    assert!(has_effect(
        &effects,
        &Effect::ReplaceUrl("/app/launcher/new?adventure=town-to-tomb&operation=0c0d".to_owned())
    ));
    assert!(calls(&effects).is_empty());
}

#[test]
fn a_launcher_tab_whose_key_could_not_be_issued_offers_to_try_again() {
    let (mut model, _) = opened_tab(None, None);
    let generation = model.generation;
    model.update(Msg::OperationIssued {
        generation,
        slot: OperationSlot::Primary,
        result: Err(ApiError::of(ErrorCode::Unavailable)),
    });
    let text = crate::view::view(&model).text_content();
    assert!(text.contains("Try again"), "{text}");
    assert!(!text.contains("Setting up your table"), "{text}");
}

#[test]
fn every_press_on_the_tab_writes_its_key_and_the_table_it_closes_into_the_address() {
    let mut model = launcher_tab(Some("town-to-tomb"), "0a");
    if let Screen::LauncherNew(screen) = &mut model.screen {
        screen.open_table = Some("5e".to_owned());
    }
    let effects = click(
        &mut model,
        Intent::ReplaceTableWith("town-to-tomb".to_owned()),
    );
    assert!(has_effect(
        &effects,
        &Effect::ReplaceUrl(
            "/app/launcher/new?adventure=town-to-tomb&operation=0a&replace=5e".to_owned()
        )
    ));
    let Some(ApiCall::PlayNow(request)) = first_call(&effects) else {
        panic!("the replacement is sent: {effects:?}");
    };
    assert_eq!(request.replace_session_id.as_deref(), Some("5e"));
}

#[test]
fn a_reloaded_replacement_is_repeated_only_on_the_hosts_word_under_the_same_key_and_table() {
    let (mut model, effects) = opened_tab(Some("0a"), Some("5e"));
    assert!(calls(&effects).is_empty());
    let text = crate::view::view(&model).text_content();
    assert!(text.contains("Repeat: close the open table"), "{text}");
    let effects = click(
        &mut model,
        Intent::ReplaceTableWith("town-to-tomb".to_owned()),
    );
    let Some(ApiCall::PlayNow(request)) = first_call(&effects) else {
        panic!("the replacement is repeated: {effects:?}");
    };
    assert_eq!(request.operation, "0a");
    assert_eq!(request.replace_session_id.as_deref(), Some("5e"));
}

#[test]
fn a_pressed_launcher_tab_replaces_its_address_with_the_session_launcher() {
    let mut model = launcher_tab(Some("town-to-tomb"), "0a1b");
    click(&mut model, Intent::PlayAdventure("town-to-tomb".to_owned()));
    let effects = deliver(&mut model, Reply::PlayNow(Ok(play_now_view())));
    assert!(has_effect(
        &effects,
        &Effect::ReplaceUrl("/app/sessions/5e/play".to_owned())
    ));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::PushUrl(_)))
    );
    assert!(matches!(model.screen, Screen::Play(_)));
}

#[test]
fn the_dashboard_never_presses_play_now_itself() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    issue(&mut model, OperationSlot::Primary, "0a");
    assert!(click(&mut model, Intent::PlayNow).is_empty());
    assert!(click(&mut model, Intent::PlayAdventure("explore".to_owned())).is_empty());
}

#[test]
fn opening_the_launcher_keeps_its_key_on_the_device_and_takes_a_fresh_one() {
    let mut model = booted(Route::Dashboard, signed_in(true));
    issue(&mut model, OperationSlot::Primary, "0a");
    let effects = click(&mut model, Intent::LauncherOpened("0a".to_owned()));
    assert!(has_effect(
        &effects,
        &Effect::KeepLauncherKey("0a".to_owned())
    ));
    assert_eq!(model.play_operation, Remote::Loading);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::IssueOperation {
            slot: OperationSlot::Primary,
            ..
        }
    )));
}

fn launch_view(has_started: bool) -> GameLaunchView {
    GameLaunchView {
        session_id: "5e".to_owned(),
        campaign_id: "0c".to_owned(),
        campaign_name: "Town to Tomb".to_owned(),
        has_started,
        can_manage: true,
        poll_seconds: 2,
        revision: 1,
        table: PlacementView::NotOpened,
        start: StartView::NotRequested,
        offered_action: None,
        change_in_progress: false,
        funding_needed: false,
        is_simulated: false,
        reports_seen: false,
        display_url: None,
        join_url: None,
        join_qr: None,
        room_code: None,
    }
}

fn campaign_settings() -> CampaignSettingsView {
    CampaignSettingsView {
        draft: CampaignDraft {
            name: "Town to Tomb".to_owned(),
            adventure_id: Some("town-to-tomb".to_owned()),
            content_rating: Some(ContentRating::Mature),
            seat_count: 4,
            hero_choice: HeroChoice::InLobby,
            has_voice: true,
            pictures: PictureDefault::Automatic,
            pace: PacePreset::Story,
            custom_ceiling_cents_per_hour: None,
            co_hosts_can_invite: false,
            co_hosts_can_start: true,
            co_hosts_can_export: false,
            join_mode: JoinMode::LinkOnly,
            funding: FundingModel::Sponsor,
        },
        catalog: WizardCatalog {
            adventures: Vec::new(),
            maximum_seats: 6,
            presets: Vec::new(),
            is_proposed_pricing: false,
            custom_minimum_cents_per_hour: 100,
            custom_maximum_cents_per_hour: 5_000,
        },
        can_edit: true,
    }
}

fn launcher_settings() -> LauncherSettingsView {
    LauncherSettingsView {
        settings: LauncherSettings {
            storyteller: true,
            story_memory: true,
            music: true,
            talk_to_characters: true,
            choice_hints: true,
            picture_quality: PictureQuality::Medium,
            scene_video: false,
            tone: StoryTone::Heroic,
            humour: 1,
            violence: ViolenceDescription::Implied,
            novice_help: false,
            lines: Vec::new(),
            veils: Vec::new(),
        },
        can_edit: true,
    }
}

fn launcher_page(has_started: bool) -> (Model, Vec<Effect>) {
    let mut model = booted(
        Route::Play {
            session_id: "5e".to_owned(),
        },
        signed_in(true),
    );
    let effects = deliver(&mut model, Reply::GameLaunch(Ok(launch_view(has_started))));
    (model, effects)
}

fn loaded_launcher_page() -> Model {
    let (mut model, _) = launcher_page(false);
    deliver(&mut model, Reply::CampaignSettings(Ok(campaign_settings())));
    deliver(&mut model, Reply::LauncherSettings(Ok(launcher_settings())));
    model
}

fn form(model: &Model) -> &LauncherForm {
    match &model.screen {
        Screen::Play(screen) => screen.launcher.as_deref().expect("the settings form"),
        other => panic!("not the session page: {other:?}"),
    }
}

#[test]
fn the_session_page_reads_both_parts_of_the_settings_once_it_knows_its_campaign() {
    let (mut model, effects) = launcher_page(false);
    let reads = calls(&effects);
    assert!(reads.contains(&&ApiCall::CampaignSettings {
        campaign_id: "0c".to_owned()
    }));
    assert!(reads.contains(&&ApiCall::LauncherSettings {
        campaign_id: "0c".to_owned()
    }));
    // The next poll does not ask again while the reads are out under this generation.
    let again = deliver(&mut model, Reply::GameLaunch(Ok(launch_view(false))));
    assert!(
        !calls(&again)
            .iter()
            .any(|call| matches!(call, ApiCall::LauncherSettings { .. }))
    );
}

#[test]
fn save_writes_the_campaign_part_then_the_launcher_part_and_says_saved_only_after_both() {
    let mut model = loaded_launcher_page();
    tick(&mut model, Field::Music, false);
    tick(&mut model, Field::NarrationVoices, false);
    type_into(&mut model, Field::ToneChoice, "grim");
    type_into(&mut model, Field::Lines, "  spiders \n\nharm to children");
    let effects = submit(&mut model, Form::LauncherSettings);
    let Some(ApiCall::SaveCampaignSettings { request, .. }) = first_call(&effects) else {
        panic!("the campaign part first: {effects:?}");
    };
    assert!(!request.draft.has_voice);
    assert!(form(&model).save.is_sending() && !form(&model).is_saved);
    let mut saved_campaign = campaign_settings();
    saved_campaign.draft.has_voice = false;
    let effects = deliver(&mut model, Reply::CampaignSettings(Ok(saved_campaign)));
    let Some(ApiCall::SaveLauncherSettings { settings, .. }) = first_call(&effects) else {
        panic!("then the launcher part: {effects:?}");
    };
    assert!(!settings.music);
    assert_eq!(settings.tone, StoryTone::Grim);
    assert_eq!(settings.lines, vec!["spiders", "harm to children"]);
    assert!(!form(&model).is_saved);
    let mut saved = launcher_settings();
    saved.settings = settings.clone();
    deliver(&mut model, Reply::LauncherSettings(Ok(saved)));
    assert!(form(&model).is_saved && !form(&model).save.is_sending());
}

#[test]
fn a_save_whose_answer_was_dropped_is_not_confirmed_and_keeps_the_edits() {
    let mut model = loaded_launcher_page();
    type_into(&mut model, Field::ToneChoice, "grim");
    submit(&mut model, Form::LauncherSettings);
    // Something newer drops the replies still out (a navigation-free generation bump).
    model.generation += 1;
    deliver(&mut model, Reply::GameLaunch(Ok(launch_view(false))));
    assert_eq!(
        form(&model).save.error().map(|error| error.code),
        Some(ErrorCode::UnknownOutcome)
    );
    let Remote::Ready(view) = &form(&model).launcher else {
        panic!("kept");
    };
    assert_eq!(view.settings.tone, StoryTone::Grim);
}

#[test]
fn the_table_waits_while_the_settings_are_being_saved() {
    let mut model = loaded_launcher_page();
    submit(&mut model, Form::LauncherSettings);
    assert!(click(&mut model, Intent::OpenTable).is_empty());
    assert!(click(&mut model, Intent::CheckAgain).is_empty());
}

#[test]
fn a_refused_launcher_part_is_shown_and_not_called_saved() {
    let mut model = loaded_launcher_page();
    submit(&mut model, Form::LauncherSettings);
    deliver(&mut model, Reply::CampaignSettings(Ok(campaign_settings())));
    let refusal = ApiError::refused(crate::wire::Refusal::SafetyEntriesOutOfRange);
    deliver(&mut model, Reply::LauncherSettings(Err(refusal)));
    assert_eq!(form(&model).save.error(), Some(refusal));
    assert!(!form(&model).is_saved);
}

#[test]
fn settings_that_cannot_be_kept_here_say_so_instead_of_inventing_values() {
    let (mut model, _) = launcher_page(false);
    deliver(&mut model, Reply::CampaignSettings(Ok(campaign_settings())));
    deliver(
        &mut model,
        Reply::LauncherSettings(Err(ApiError::of(ErrorCode::Unavailable))),
    );
    assert!(matches!(form(&model).launcher, Remote::Failed(_)));
    // Nothing can be edited or saved without both parts.
    tick(&mut model, Field::Music, false);
    assert!(calls(&submit(&mut model, Form::LauncherSettings)).is_empty());
}

#[test]
fn a_game_that_has_started_changes_only_sound_and_pictures() {
    let (mut model, _) = launcher_page(true);
    deliver(&mut model, Reply::CampaignSettings(Ok(campaign_settings())));
    deliver(&mut model, Reply::LauncherSettings(Ok(launcher_settings())));
    tick(&mut model, Field::Music, false);
    tick(&mut model, Field::NarrationVoices, false);
    type_into(&mut model, Field::PictureQualityChoice, "high");
    // Set before the game: these do not change.
    type_into(&mut model, Field::ToneChoice, "grim");
    tick(&mut model, Field::NoviceHelp, true);
    type_into(&mut model, Field::Lines, "spiders");
    let effects = submit(&mut model, Form::LauncherSettings);
    let Some(ApiCall::SaveCampaignSettings { request, .. }) = first_call(&effects) else {
        panic!("sound and pictures are saved: {effects:?}");
    };
    assert!(!request.draft.has_voice);
    let effects = deliver(&mut model, Reply::CampaignSettings(Ok(campaign_settings())));
    let Some(ApiCall::SaveLauncherSettings { settings, .. }) = first_call(&effects) else {
        panic!("then the launcher part: {effects:?}");
    };
    assert!(!settings.music);
    assert_eq!(settings.picture_quality, PictureQuality::High);
    assert_eq!(settings.tone, StoryTone::Heroic);
    assert!(!settings.novice_help && settings.lines.is_empty());
    // The server's rule is the same set: only sound and pictures are taken from a request.
    let stored = launcher_settings().settings;
    assert_eq!(stored.with_live_from(settings), *settings);
    let mut grim = settings.clone();
    grim.tone = StoryTone::Grim;
    assert_ne!(stored.with_live_from(&grim), grim);
}

#[test]
fn a_started_game_shows_the_sound_and_pictures_form_and_the_rest_as_set() {
    let (mut model, _) = launcher_page(true);
    deliver(&mut model, Reply::CampaignSettings(Ok(campaign_settings())));
    deliver(&mut model, Reply::LauncherSettings(Ok(launcher_settings())));
    let tree = crate::view::view(&model);
    let text = tree.text_content();
    assert!(text.contains("Save sound and pictures"), "{text}");
    assert!(text.contains("Set before the game"), "{text}");
    let inputs: Vec<&str> = tree
        .elements()
        .into_iter()
        .filter(|element| matches!(element.tag, "input" | "textarea"))
        .filter_map(|element| element.attribute("name"))
        .collect();
    for live in [
        "narration-voices",
        "music",
        "scene-pictures",
        "picture-quality",
    ] {
        assert!(inputs.contains(&live), "{live} missing: {inputs:?}");
    }
    for set in [
        "tone",
        "humour",
        "violence",
        "novice-help",
        "lines",
        "veils",
        "storyteller",
    ] {
        assert!(!inputs.contains(&set), "{set} is editable mid-game");
    }
}
