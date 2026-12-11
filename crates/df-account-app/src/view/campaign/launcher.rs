//! The game launcher (#2021): the Play now tab, and the settings the host sets before the game on
//! the session page. The server decides every value and permission; this only draws them.

use super::{actions, lit_panel, panel};
use crate::{
    copy::{self, launcher as words},
    money,
    node::{Node, el},
    route::Route,
    state::{Field, Form, Intent, LauncherForm, LauncherNewScreen, Model, Remote, Submit},
    view::{
        ButtonKind, RadioChoice, button, checkbox, error_summary, fact, facts, form, link, loading,
        page_wide, radio_group, status_line, submit_button,
    },
    wire::{ApiError, ErrorCode, Refusal},
    wire_campaign::{
        CampaignDraft, CampaignSettingsView, ContentRating, FundingModel, LauncherSettings,
        PictureDefault, PictureQuality, StoryTone, ViolenceDescription,
    },
};

/// The Play now tab: checking its key or pressing, waiting for the host's Start, or what stopped
/// the press and what the host can do next.
pub(in crate::view) fn launcher_new(
    screen: &LauncherNewScreen,
    model: &Model,
    lang: copy::Lang,
) -> Node {
    let page = page_wide(copy::shell::GAME_LAUNCHER.get(lang), None);
    if !model.account().is_some_and(|account| account.is_verified) {
        return page
            .child(el("p").text(words::CONFIRM_EMAIL_FIRST.get(lang)))
            .child(back_to_games(lang))
            .into();
    }
    if model.live_session_available() {
        if let Some(session) = &model.live_session {
            return page
                .child(lit_panel(words::TABLE_IS_READY.get(lang)).child(
                    crate::view::customer::live_session_links(session, model, lang),
                ))
                .child(back_to_games(lang))
                .into();
        }
        if model.starting_live_session.is_sending() || screen.is_checking_key {
            return page
                .child(loading(words::SETTING_UP_YOUR_TABLE.get(lang)))
                .into();
        }
        let start = Intent::StartLiveSession {
            session_id: None,
            adventure_id: screen.adventure.clone(),
        };
        if let Some(error) = model.starting_live_session.error() {
            return page
                .child(error_summary(Some(error)))
                .child(actions(vec![
                    button(
                        copy::shell::TRY_AGAIN.get(lang),
                        Some(start),
                        ButtonKind::Primary,
                        false,
                    ),
                    back_link(lang),
                ]))
                .into();
        }
        return page
            .child(start_panel(screen, model, start, false, lang))
            .into();
    }
    if let Remote::Failed(error) = &model.play_operation {
        return page
            .child(error_summary(Some(*error)))
            .child(actions(vec![
                button(
                    copy::shell::TRY_AGAIN.get(lang),
                    Some(Intent::Retry),
                    ButtonKind::Primary,
                    false,
                ),
                back_link(lang),
            ]))
            .into();
    }
    let is_busy = model.play_operation.ready().is_none();
    // The same press again: a replacement whose answer was lost is repeated as one.
    let again = match (&screen.adventure, &model.play_replace) {
        (Some(adventure), Some(_)) => Intent::ReplaceTableWith(adventure.clone()),
        (Some(adventure), None) => Intent::PlayAdventure(adventure.clone()),
        (None, _) => Intent::PlayNow,
    };
    let error = match model.play_now {
        Submit::Sending => {
            return page
                .child(loading(words::SETTING_UP_YOUR_TABLE.get(lang)))
                .into();
        }
        _ if screen.is_checking_key => {
            return page
                .child(loading(words::SETTING_UP_YOUR_TABLE.get(lang)))
                .into();
        }
        Submit::Idle => {
            return page
                .child(start_panel(screen, model, again, is_busy, lang))
                .into();
        }
        Submit::Refused(error) => error,
    };
    let mut choices: Vec<Node> = Vec::new();
    match error.refusal {
        Some(Refusal::TableAlreadyOpen | Refusal::TableRunning) => {
            if let Some(session_id) = &screen.open_table {
                choices.push(link(
                    words::RESUME_OPEN_TABLE.get(lang),
                    Route::Play {
                        session_id: session_id.clone(),
                    },
                    "btn btn-gilt",
                ));
            }
            if error.refusal == Some(Refusal::TableAlreadyOpen)
                && screen.open_table.is_some()
                && let Some(adventure) = &screen.adventure
            {
                choices.push(button(
                    &words::close_open_table_and_start(lang, &adventure_name(screen, lang)),
                    Some(Intent::ReplaceTableWith(adventure.clone())),
                    ButtonKind::Destructive,
                    is_busy,
                ));
            }
        }
        Some(Refusal::InsufficientCredit) => {
            choices.push(link(
                copy::shell::ADD_CREDIT.get(lang),
                Route::AddCredit,
                "btn btn-gilt",
            ));
            choices.push(button(
                copy::shell::TRY_AGAIN.get(lang),
                Some(again),
                ButtonKind::Secondary,
                is_busy,
            ));
        }
        Some(Refusal::AdventureUnavailable) => {}
        _ => choices.push(button(
            copy::shell::TRY_AGAIN.get(lang),
            Some(again),
            ButtonKind::Primary,
            is_busy,
        )),
    }
    choices.push(back_link(lang));
    page.child(error_summary(Some(error)))
        .child(actions(choices))
        .into()
}

fn adventure_name(screen: &LauncherNewScreen, lang: copy::Lang) -> String {
    screen
        .adventure_name
        .clone()
        .unwrap_or_else(|| words::THIS_ADVENTURE.get(lang).to_owned())
}

/// Nothing is pressed until the host says so: the tab was opened without the dashboard's key, or
/// a replacement whose answer was lost is repeated (under the same key, so nothing happens twice).
fn start_panel(
    screen: &LauncherNewScreen,
    model: &Model,
    start: Intent,
    is_busy: bool,
    lang: copy::Lang,
) -> Node {
    if model.play_replace.is_some()
        && let Some(adventure) = &screen.adventure
    {
        return panel(words::FINISH_CLOSING_TABLE.get(lang))
            .child(el("p").text(words::FINISH_CLOSING_TABLE_TEXT.get(lang)))
            .child(actions(vec![
                button(
                    &words::repeat_close_and_start(lang, &adventure_name(screen, lang)),
                    Some(Intent::ReplaceTableWith(adventure.clone())),
                    ButtonKind::Destructive,
                    is_busy,
                ),
                back_link(lang),
            ]))
            .into();
    }
    panel(words::START_YOUR_TABLE.get(lang))
        .child(el("p").text(words::START_YOUR_TABLE_TEXT.get(lang)))
        .child(actions(vec![
            button(
                words::START.get(lang),
                Some(start),
                ButtonKind::Primary,
                is_busy,
            ),
            back_link(lang),
        ]))
        .into()
}

fn back_link(lang: copy::Lang) -> Node {
    link(
        words::BACK_TO_GAMES.get(lang),
        Route::Dashboard,
        "btn btn-outline",
    )
}

fn back_to_games(lang: copy::Lang) -> Node {
    actions(vec![back_link(lang)])
}

/// "Before you start": the host's settings while the game has not started, what was set once it
/// has (or for anyone else).
pub(super) fn settings_panel(
    launcher: Option<&LauncherForm>,
    has_started: bool,
    lang: copy::Lang,
) -> Node {
    let Some(launcher) = launcher else {
        return Node::Text(String::new());
    };
    let section = panel(if has_started {
        words::GAME_SETTINGS.get(lang)
    } else {
        words::BEFORE_YOU_START.get(lang)
    })
    .attr("id", "game-settings");
    let (campaign, settings) = match (&launcher.campaign, &launcher.launcher) {
        (Remote::Ready(campaign), Remote::Ready(settings)) => (campaign, settings),
        (Remote::Failed(error), _) | (_, Remote::Failed(error)) => {
            return section.child(unavailable(*error)).into();
        }
        _ => {
            return section
                .child(loading(words::GETTING_GAME_SETTINGS.get(lang)))
                .into();
        }
    };
    let honesty = el("p")
        .class("hint")
        .text(words::SETTINGS_KEPT_WITH_CAMPAIGN.get(lang));
    let error = launcher.save.error();
    if has_started && launcher.can_edit() {
        // Once the game has started, sound and pictures may still change; the rest is set.
        let mut live = form(Form::LauncherSettings, words::SOUND_AND_PICTURES.get(lang)).child(
            live_settings(&campaign.draft, &settings.settings, error, lang),
        );
        if launcher.is_saved {
            live = live.child(status_line(words::SAVED_FOR_CAMPAIGN.get(lang)));
        }
        return section
            .child(error_summary(error))
            .child(live.child(submit_button(
                words::SAVE_SOUND_AND_PICTURES.get(lang),
                words::SAVING.get(lang),
                launcher.save.is_sending(),
            )))
            .child(el("h3").text(words::SET_BEFORE_THE_GAME.get(lang)))
            .child(honesty)
            .child(summary(&campaign.draft, &settings.settings, false, lang))
            .child(spending(campaign, &launcher.campaign_id, lang))
            .into();
    }
    if !launcher.is_editable(has_started) {
        return section
            .child(honesty)
            .child(summary(&campaign.draft, &settings.settings, true, lang))
            .child(spending(campaign, &launcher.campaign_id, lang))
            .into();
    }
    let mut body = form(Form::LauncherSettings, words::GAME_SETTINGS.get(lang))
        .child(honesty)
        .child(story_and_sound(campaign, &settings.settings, error, lang))
        .child(pictures_and_video(
            &campaign.draft,
            &settings.settings,
            error,
            lang,
        ))
        .child(session_zero(&settings.settings, error, lang))
        .child(lines_and_veils(launcher, error, lang))
        .child(spending(campaign, &launcher.campaign_id, lang));
    if launcher.is_saved {
        body = body.child(status_line(words::SAVED_FOR_CAMPAIGN.get(lang)));
    }
    section
        .child(error_summary(error))
        .child(body.child(submit_button(
            copy::shell::SAVE_SETTINGS.get(lang),
            words::SAVING_SETTINGS.get(lang),
            launcher.save.is_sending(),
        )))
        .into()
}

fn unavailable(error: ApiError) -> Node {
    el("p")
        .class("hint")
        .attr("role", "status")
        .attr("lang", "en")
        .text(if error.code == ErrorCode::Unavailable {
            concat!(
                "Game settings can't be set here yet. ",
                "A game started now plays with its standard settings."
            )
        } else {
            "We couldn't load the game settings. Reload the page to try again."
        })
        .into()
}

fn choice<'a>(
    field: Field,
    value: &'a str,
    title: &str,
    detail: &str,
    is_checked: bool,
) -> RadioChoice<'a> {
    RadioChoice {
        field,
        value,
        title: title.to_owned(),
        detail: detail.to_owned(),
        is_checked,
    }
}

fn story_and_sound(
    campaign: &crate::wire_campaign::CampaignSettingsView,
    settings: &LauncherSettings,
    error: Option<ApiError>,
    lang: copy::Lang,
) -> Node {
    let draft = &campaign.draft;
    // Only the ratings the campaign's adventure is written for are offered.
    let ratings: Vec<ContentRating> = campaign
        .catalog
        .adventures
        .iter()
        .find(|adventure| Some(&adventure.adventure_id) == draft.adventure_id.as_ref())
        .map(|adventure| adventure.ratings.clone())
        .unwrap_or_default();
    let mut group = el("section")
        .class("launcher-section")
        .child(el("h3").text(words::STORY_AND_SOUND.get(lang)));
    if ratings.len() > 1 {
        group = group.child(radio_group(
            words::CONTENT_RATING.get(lang),
            Field::ContentRatingChoice,
            ratings
                .iter()
                .map(|rating| match rating {
                    ContentRating::Teen => choice(
                        Field::ContentRatingChoice,
                        "teen",
                        words::TEEN.get(lang),
                        words::TEEN_DETAIL.get(lang),
                        draft.content_rating == Some(ContentRating::Teen),
                    ),
                    ContentRating::Mature => choice(
                        Field::ContentRatingChoice,
                        "mature",
                        words::MATURE.get(lang),
                        words::MATURE_DETAIL.get(lang),
                        draft.content_rating == Some(ContentRating::Mature),
                    ),
                })
                .collect(),
            error,
        ));
    }
    group
        .child(checkbox(
            Field::Storyteller,
            words::STORYTELLER.get(lang),
            settings.storyteller,
            error,
        ))
        .child(checkbox(
            Field::StoryMemory,
            words::STORY_MEMORY.get(lang),
            settings.story_memory,
            error,
        ))
        .child(voices_box(draft, error, lang))
        .child(music_box(settings, error, lang))
        .child(checkbox(
            Field::TalkToCharacters,
            words::TALK_TO_CHARACTERS.get(lang),
            settings.talk_to_characters,
            error,
        ))
        .child(checkbox(
            Field::ChoiceHints,
            words::NUMBERED_CHOICES.get(lang),
            settings.choice_hints,
            error,
        ))
        .into()
}

fn pictures_and_video(
    draft: &CampaignDraft,
    settings: &LauncherSettings,
    error: Option<ApiError>,
    lang: copy::Lang,
) -> Node {
    el("section")
        .class("launcher-section")
        .child(el("h3").text(words::PICTURES_AND_VIDEO.get(lang)))
        .child(scene_pictures_box(draft, error, lang))
        .child(picture_quality_choice(settings, error, lang))
        .child(checkbox(
            Field::SceneVideo,
            words::SCENE_VIDEO.get(lang),
            settings.scene_video,
            error,
        ))
        .into()
}

/// Sound and pictures, the settings that may change once the game has started
/// (`state::LIVE_FIELDS`).
fn live_settings(
    draft: &CampaignDraft,
    settings: &LauncherSettings,
    error: Option<ApiError>,
    lang: copy::Lang,
) -> Node {
    el("section")
        .class("launcher-section")
        .child(el("h3").text(words::SOUND_AND_PICTURES.get(lang)))
        .child(
            el("p")
                .class("hint")
                .text(words::CAN_CHANGE_WHILE_RUNNING.get(lang)),
        )
        .child(voices_box(draft, error, lang))
        .child(music_box(settings, error, lang))
        .child(scene_pictures_box(draft, error, lang))
        .child(picture_quality_choice(settings, error, lang))
        .into()
}

fn voices_box(draft: &CampaignDraft, error: Option<ApiError>, lang: copy::Lang) -> Node {
    checkbox(
        Field::NarrationVoices,
        words::NARRATION_VOICES.get(lang),
        draft.has_voice,
        error,
    )
}

fn music_box(settings: &LauncherSettings, error: Option<ApiError>, lang: copy::Lang) -> Node {
    checkbox(Field::Music, words::MUSIC.get(lang), settings.music, error)
}

fn scene_pictures_box(draft: &CampaignDraft, error: Option<ApiError>, lang: copy::Lang) -> Node {
    checkbox(
        Field::ScenePictures,
        words::SCENE_PICTURES.get(lang),
        draft.pictures == PictureDefault::Automatic,
        error,
    )
}

fn picture_quality_choice(
    settings: &LauncherSettings,
    error: Option<ApiError>,
    lang: copy::Lang,
) -> Node {
    let quality = |value, title, detail, level| {
        choice(
            Field::PictureQualityChoice,
            value,
            title,
            detail,
            settings.picture_quality == level,
        )
    };
    radio_group(
        words::PICTURE_QUALITY.get(lang),
        Field::PictureQualityChoice,
        vec![
            quality(
                "low",
                words::LOW.get(lang),
                words::LOW_DETAIL.get(lang),
                PictureQuality::Low,
            ),
            quality(
                "medium",
                words::MEDIUM.get(lang),
                words::MEDIUM_DETAIL.get(lang),
                PictureQuality::Medium,
            ),
            quality(
                "high",
                words::HIGH.get(lang),
                words::HIGH_DETAIL.get(lang),
                PictureQuality::High,
            ),
        ],
        error,
    )
}

fn session_zero(settings: &LauncherSettings, error: Option<ApiError>, lang: copy::Lang) -> Node {
    let tone = |value, title, detail, level| {
        choice(
            Field::ToneChoice,
            value,
            title,
            detail,
            settings.tone == level,
        )
    };
    let humour = |value, title, detail, level: u8| {
        choice(
            Field::Humour,
            value,
            title,
            detail,
            settings.humour == level,
        )
    };
    let violence = |value, title, detail, level| {
        choice(
            Field::ViolenceChoice,
            value,
            title,
            detail,
            settings.violence == level,
        )
    };
    el("section")
        .class("launcher-section")
        .child(el("h3").text(words::SESSION_ZERO.get(lang)))
        .child(radio_group(
            words::TONE.get(lang),
            Field::ToneChoice,
            vec![
                tone(
                    "heroic",
                    words::HEROIC.get(lang),
                    words::HEROIC_DETAIL.get(lang),
                    StoryTone::Heroic,
                ),
                tone(
                    "grim",
                    words::GRIM.get(lang),
                    words::GRIM_DETAIL.get(lang),
                    StoryTone::Grim,
                ),
                tone(
                    "whimsical",
                    words::WHIMSICAL.get(lang),
                    words::WHIMSICAL_DETAIL.get(lang),
                    StoryTone::Whimsical,
                ),
            ],
            error,
        ))
        .child(radio_group(
            words::HUMOUR.get(lang),
            Field::Humour,
            vec![
                humour(
                    "0",
                    words::HUMOUR_NONE.get(lang),
                    words::HUMOUR_NONE_DETAIL.get(lang),
                    0,
                ),
                humour(
                    "1",
                    words::HUMOUR_A_LITTLE.get(lang),
                    words::HUMOUR_A_LITTLE_DETAIL.get(lang),
                    1,
                ),
                humour(
                    "2",
                    words::HUMOUR_SOME.get(lang),
                    words::HUMOUR_SOME_DETAIL.get(lang),
                    2,
                ),
                humour(
                    "3",
                    words::HUMOUR_LOTS.get(lang),
                    words::HUMOUR_LOTS_DETAIL.get(lang),
                    3,
                ),
            ],
            error,
        ))
        .child(radio_group(
            words::VIOLENCE.get(lang),
            Field::ViolenceChoice,
            vec![
                violence(
                    "implied",
                    words::IMPLIED.get(lang),
                    words::IMPLIED_DETAIL.get(lang),
                    ViolenceDescription::Implied,
                ),
                violence(
                    "plain",
                    words::PLAIN.get(lang),
                    words::PLAIN_DETAIL.get(lang),
                    ViolenceDescription::Plain,
                ),
            ],
            error,
        ))
        .child(checkbox(
            Field::NoviceHelp,
            words::NOVICE_HELP.get(lang),
            settings.novice_help,
            error,
        ))
        .into()
}

fn safety_list(
    field: Field,
    label: &str,
    hint: &str,
    value: &str,
    error: Option<ApiError>,
) -> Node {
    let id = field.name();
    let message = error
        .and_then(|error| error.refusal)
        .filter(|refusal| copy::refusal_field(*refusal) == Some(field))
        .map(copy::refusal_message);
    let mut described = format!("{id}-hint");
    let mut wrapper = el("div")
        .class(if message.is_some() {
            "field has-error"
        } else {
            "field"
        })
        .child(el("label").attr("for", id).text(label))
        .child(
            el("p")
                .class("hint")
                .attr("id", format!("{id}-hint"))
                .text(hint),
        );
    let mut input = el("textarea")
        .attr("id", id)
        .attr("name", id)
        .attr("rows", "4");
    if let Some(message) = message {
        wrapper = wrapper.child(
            el("p")
                .class("field-error")
                .attr("id", format!("{id}-error"))
                .attr("lang", "en")
                .text(message),
        );
        described.push_str(&format!(" {id}-error"));
        input = input.attr("aria-invalid", "true");
    }
    wrapper
        .child(
            input
                .attr("aria-describedby", described)
                .attr("value", value)
                .bind(field),
        )
        .into()
}

fn lines_and_veils(launcher: &LauncherForm, error: Option<ApiError>, lang: copy::Lang) -> Node {
    el("section")
        .class("launcher-section")
        .child(el("h3").text(words::LINES_AND_VEILS.get(lang)))
        .child(safety_list(
            Field::Lines,
            words::LINES.get(lang),
            words::LINES_HINT.get(lang),
            &launcher.lines,
            error,
        ))
        .child(safety_list(
            Field::Veils,
            words::VEILS.get(lang),
            words::VEILS_HINT.get(lang),
            &launcher.veils,
            error,
        ))
        .into()
}

/// What the table may spend and who pays: shown here, changed on their own pages (the spending
/// limits page keeps the pace and the limit with their own checks; the campaign page keeps who
/// pays).
fn spending(campaign: &CampaignSettingsView, campaign_id: &str, lang: copy::Lang) -> Node {
    let draft = &campaign.draft;
    let ceiling = draft.custom_ceiling_cents_per_hour.or_else(|| {
        campaign
            .catalog
            .presets
            .iter()
            .find(|offer| offer.preset == draft.pace)
            .and_then(|offer| offer.ceiling_cents_per_hour)
    });
    let who_pays = match draft.funding {
        FundingModel::Sponsor => words::SPONSOR_THIS_TABLE.get(lang),
        FundingModel::SharedPot => words::SHARED_POT.get(lang),
    };
    el("section")
        .class("launcher-section")
        .child(el("h3").text(words::SPENDING.get(lang)))
        .child(facts(vec![
            fact(
                words::TABLE_PACE.get(lang),
                words::table_pace(
                    lang,
                    crate::copy::credit::preset_name(lang, draft.pace),
                    crate::copy::credit::preset_description(lang, draft.pace),
                ),
            ),
            fact(
                words::SPENDING_LIMIT.get(lang),
                ceiling.map_or_else(
                    || words::NOT_SET.get(lang).to_owned(),
                    |cents| words::per_active_hour(lang, &money::price(cents)),
                ),
            ),
            fact(words::WHO_PAYS.get(lang), who_pays),
        ]))
        .child(actions(vec![
            link(
                words::CHANGE_PACE_AND_LIMIT.get(lang),
                Route::Funding,
                "btn btn-outline",
            ),
            link(
                words::CHANGE_WHO_PAYS.get(lang),
                Route::Campaign {
                    campaign_id: campaign_id.to_owned(),
                },
                "btn btn-outline",
            ),
        ]))
        .into()
}

fn on_off(is_on: bool, lang: copy::Lang) -> &'static str {
    if is_on {
        words::ON.get(lang)
    } else {
        words::OFF.get(lang)
    }
}

/// What was set, for a game that has started or a person who is not the host; sound and pictures
/// only with `include_live` (the host changes them in the form above once the game has started).
fn summary(
    draft: &CampaignDraft,
    settings: &LauncherSettings,
    include_live: bool,
    lang: copy::Lang,
) -> Node {
    let rating = match draft.content_rating {
        Some(ContentRating::Teen) => words::TEEN.get(lang),
        Some(ContentRating::Mature) => words::MATURE.get(lang),
        None => words::NOT_CHOSEN.get(lang),
    };
    let tone = match settings.tone {
        StoryTone::Heroic => words::HEROIC.get(lang),
        StoryTone::Grim => words::GRIM.get(lang),
        StoryTone::Whimsical => words::WHIMSICAL.get(lang),
    };
    let quality = match settings.picture_quality {
        PictureQuality::Low => words::LOW.get(lang),
        PictureQuality::Medium => words::MEDIUM.get(lang),
        PictureQuality::High => words::HIGH.get(lang),
    };
    let mut rows = vec![
        fact(words::CONTENT_RATING.get(lang), rating),
        fact(
            words::FACT_STORYTELLER.get(lang),
            on_off(settings.storyteller, lang),
        ),
    ];
    if include_live {
        rows.extend([
            fact(
                words::FACT_NARRATION_VOICES.get(lang),
                on_off(draft.has_voice, lang),
            ),
            fact(words::FACT_MUSIC.get(lang), on_off(settings.music, lang)),
            fact(
                words::FACT_SCENE_PICTURES.get(lang),
                on_off(draft.pictures == PictureDefault::Automatic, lang),
            ),
            fact(words::PICTURE_QUALITY.get(lang), quality),
        ]);
    }
    rows.extend([
        fact(
            words::FACT_SCENE_VIDEO.get(lang),
            on_off(settings.scene_video, lang),
        ),
        fact(words::TONE.get(lang), tone),
        fact(
            words::FACT_NOVICE_HELP.get(lang),
            on_off(settings.novice_help, lang),
        ),
        fact(words::LINES.get(lang), settings.lines.len().to_string()),
        fact(words::VEILS.get(lang), settings.veils.len().to_string()),
    ]);
    facts(rows)
}

#[cfg(test)]
mod i18n_tests {
    use super::*;
    use crate::{
        state::Model,
        wire::{AccountView, SessionView},
    };

    #[test]
    fn the_game_launcher_start_screen_speaks_the_language_it_is_asked_in() {
        let mut model = Model::default();
        model.session = Remote::Ready(SessionView {
            google_enabled: false,
            csrf: "csrf".to_owned(),
            account: Some(AccountView {
                email: "ana@example.com".to_owned(),
                id: "00ab".to_owned(),
                display_name: Some("Ana".to_owned()),
                is_verified: true,
                operator: None,
            }),
            dev_sign_in: None,
            live_session_available: false,
        });
        let screen = LauncherNewScreen {
            adventure: None,
            is_checking_key: false,
            open_table: None,
            adventure_name: None,
        };
        let text = launcher_new(&screen, &model, copy::Lang::Es).text_content();
        assert!(text.contains("Abre tu mesa"), "{text}");
        assert!(text.contains("Empezar"), "{text}");
        assert!(!text.contains("Start your table"), "{text}");
    }
}
