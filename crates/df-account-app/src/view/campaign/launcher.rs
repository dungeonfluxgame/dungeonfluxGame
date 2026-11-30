//! The game launcher (#2021): the Play now tab, and the settings the host sets before the game on
//! the session page. The server decides every value and permission; this only draws them.

use super::{actions, panel};
use crate::{
    copy, money,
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
pub(in crate::view) fn launcher_new(screen: &LauncherNewScreen, model: &Model) -> Node {
    let page = page_wide("Game launcher", None);
    if !model.account().is_some_and(|account| account.is_verified) {
        return page
            .child(
                el("p").text(
                    "Confirm your email address first: the link is in the email we sent you.",
                ),
            )
            .child(back_to_games())
            .into();
    }
    if let Remote::Failed(error) = &model.play_operation {
        return page
            .child(error_summary(Some(*error)))
            .child(actions(vec![
                button("Try again", Some(Intent::Retry), ButtonKind::Primary, false),
                back_link(),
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
        Submit::Sending => return page.child(loading("Setting up your table")).into(),
        _ if screen.is_checking_key => return page.child(loading("Setting up your table")).into(),
        Submit::Idle => {
            return page
                .child(start_panel(screen, model, again, is_busy))
                .into();
        }
        Submit::Refused(error) => error,
    };
    let mut choices: Vec<Node> = Vec::new();
    match error.refusal {
        Some(Refusal::TableAlreadyOpen | Refusal::TableRunning) => {
            if let Some(session_id) = &screen.open_table {
                choices.push(link(
                    "Resume your open table",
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
                    &format!("Close the open table and start {}", adventure_name(screen)),
                    Some(Intent::ReplaceTableWith(adventure.clone())),
                    ButtonKind::Destructive,
                    is_busy,
                ));
            }
        }
        Some(Refusal::InsufficientCredit) => {
            choices.push(link("Add credit", Route::AddCredit, "btn btn-gilt"));
            choices.push(button(
                "Try again",
                Some(again),
                ButtonKind::Secondary,
                is_busy,
            ));
        }
        Some(Refusal::AdventureUnavailable) => {}
        _ => choices.push(button(
            "Try again",
            Some(again),
            ButtonKind::Primary,
            is_busy,
        )),
    }
    choices.push(back_link());
    page.child(error_summary(Some(error)))
        .child(actions(choices))
        .into()
}

fn adventure_name(screen: &LauncherNewScreen) -> String {
    screen
        .adventure_name
        .clone()
        .unwrap_or_else(|| "this adventure".to_owned())
}

/// Nothing is pressed until the host says so: the tab was opened without the dashboard's key, or
/// a replacement whose answer was lost is repeated (under the same key, so nothing happens twice).
fn start_panel(screen: &LauncherNewScreen, model: &Model, start: Intent, is_busy: bool) -> Node {
    if model.play_replace.is_some()
        && let Some(adventure) = &screen.adventure
    {
        return panel("Finish closing your open table")
            .child(el("p").text(concat!(
                "We could not confirm whether your open table was closed. Repeat the same step ",
                "to finish it; nothing happens twice."
            )))
            .child(actions(vec![
                button(
                    &format!(
                        "Repeat: close the open table and start {}",
                        adventure_name(screen)
                    ),
                    Some(Intent::ReplaceTableWith(adventure.clone())),
                    ButtonKind::Destructive,
                    is_busy,
                ),
                back_link(),
            ]))
            .into();
    }
    panel("Start your table")
        .child(
            el("p").text(
                "Start opens your table here, where you set up the game before anyone joins.",
            ),
        )
        .child(actions(vec![
            button("Start", Some(start), ButtonKind::Primary, is_busy),
            back_link(),
        ]))
        .into()
}

fn back_link() -> Node {
    link("Back to your games", Route::Dashboard, "btn btn-outline")
}

fn back_to_games() -> Node {
    actions(vec![back_link()])
}

/// "Before you start": the host's settings while the game has not started, what was set once it
/// has (or for anyone else).
pub(super) fn settings_panel(launcher: Option<&LauncherForm>, has_started: bool) -> Node {
    let Some(launcher) = launcher else {
        return Node::Text(String::new());
    };
    let section = panel(if has_started {
        "Game settings"
    } else {
        "Before you start"
    })
    .attr("id", "game-settings");
    let (campaign, settings) = match (&launcher.campaign, &launcher.launcher) {
        (Remote::Ready(campaign), Remote::Ready(settings)) => (campaign, settings),
        (Remote::Failed(error), _) | (_, Remote::Failed(error)) => {
            return section.child(unavailable(*error)).into();
        }
        _ => return section.child(loading("Getting the game settings")).into(),
    };
    let honesty = el("p").class("hint").text(concat!(
        "Story, picture quality, video, session zero, and lines and veils are kept with your ",
        "campaign; tables do not use them yet."
    ));
    let error = launcher.save.error();
    if has_started && launcher.can_edit() {
        // Once the game has started, sound and pictures may still change; the rest is set.
        let mut live = form(Form::LauncherSettings, "Sound and pictures").child(live_settings(
            &campaign.draft,
            &settings.settings,
            error,
        ));
        if launcher.is_saved {
            live = live.child(status_line("Saved for this campaign."));
        }
        return section
            .child(error_summary(error))
            .child(live.child(submit_button(
                "Save sound and pictures",
                "Saving",
                launcher.save.is_sending(),
            )))
            .child(el("h3").text("Set before the game"))
            .child(honesty)
            .child(summary(&campaign.draft, &settings.settings, false))
            .child(spending(campaign, &launcher.campaign_id))
            .into();
    }
    if !launcher.is_editable(has_started) {
        return section
            .child(honesty)
            .child(summary(&campaign.draft, &settings.settings, true))
            .child(spending(campaign, &launcher.campaign_id))
            .into();
    }
    let mut body = form(Form::LauncherSettings, "Game settings")
        .child(honesty)
        .child(story_and_sound(campaign, &settings.settings, error))
        .child(pictures_and_video(
            &campaign.draft,
            &settings.settings,
            error,
        ))
        .child(session_zero(&settings.settings, error))
        .child(lines_and_veils(launcher, error))
        .child(spending(campaign, &launcher.campaign_id));
    if launcher.is_saved {
        body = body.child(status_line("Saved for this campaign."));
    }
    section
        .child(error_summary(error))
        .child(body.child(submit_button(
            "Save settings",
            "Saving settings",
            launcher.save.is_sending(),
        )))
        .into()
}

fn unavailable(error: ApiError) -> Node {
    el("p")
        .class("hint")
        .attr("role", "status")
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
        .child(el("h3").text("Story and sound"));
    if ratings.len() > 1 {
        group = group.child(radio_group(
            "Content rating",
            Field::ContentRatingChoice,
            ratings
                .iter()
                .map(|rating| match rating {
                    ContentRating::Teen => choice(
                        Field::ContentRatingChoice,
                        "teen",
                        "Teen",
                        "No gore or strong language, and flirting stays light.",
                        draft.content_rating == Some(ContentRating::Teen),
                    ),
                    ContentRating::Mature => choice(
                        Field::ContentRatingChoice,
                        "mature",
                        "Mature",
                        "For adults: gore, strong language and frank flirting can appear.",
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
            "Storyteller: an AI narrator tells the story in its own words",
            settings.storyteller,
            error,
        ))
        .child(checkbox(
            Field::StoryMemory,
            "Story memory: the storyteller remembers earlier scenes and characters",
            settings.story_memory,
            error,
        ))
        .child(voices_box(draft, error))
        .child(music_box(settings, error))
        .child(checkbox(
            Field::TalkToCharacters,
            "Talk to characters: players hold to speak on their phones",
            settings.talk_to_characters,
            error,
        ))
        .child(checkbox(
            Field::ChoiceHints,
            "Numbered choices on the TV",
            settings.choice_hints,
            error,
        ))
        .into()
}

fn pictures_and_video(
    draft: &CampaignDraft,
    settings: &LauncherSettings,
    error: Option<ApiError>,
) -> Node {
    el("section")
        .class("launcher-section")
        .child(el("h3").text("Pictures and video"))
        .child(scene_pictures_box(draft, error))
        .child(picture_quality_choice(settings, error))
        .child(checkbox(
            Field::SceneVideo,
            concat!(
                "Scene video: short clips for story moments and the last hit of a fight ",
                "(costs much more than pictures)"
            ),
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
) -> Node {
    el("section")
        .class("launcher-section")
        .child(el("h3").text("Sound and pictures"))
        .child(
            el("p")
                .class("hint")
                .text("These can change while the game runs."),
        )
        .child(voices_box(draft, error))
        .child(music_box(settings, error))
        .child(scene_pictures_box(draft, error))
        .child(picture_quality_choice(settings, error))
        .into()
}

fn voices_box(draft: &CampaignDraft, error: Option<ApiError>) -> Node {
    checkbox(
        Field::NarrationVoices,
        "Narration voices: the story and characters are spoken aloud on the TV",
        draft.has_voice,
        error,
    )
}

fn music_box(settings: &LauncherSettings, error: Option<ApiError>) -> Node {
    checkbox(
        Field::Music,
        "Music made for each place, on the TV",
        settings.music,
        error,
    )
}

fn scene_pictures_box(draft: &CampaignDraft, error: Option<ApiError>) -> Node {
    checkbox(
        Field::ScenePictures,
        "Scene pictures: new pictures of people and places as the story goes",
        draft.pictures == PictureDefault::Automatic,
        error,
    )
}

fn picture_quality_choice(settings: &LauncherSettings, error: Option<ApiError>) -> Node {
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
        "Picture quality",
        Field::PictureQualityChoice,
        vec![
            quality("low", "Low", "Fastest and cheapest.", PictureQuality::Low),
            quality(
                "medium",
                "Medium",
                "The usual balance.",
                PictureQuality::Medium,
            ),
            quality(
                "high",
                "High",
                "Sharper pictures that take longer and cost more.",
                PictureQuality::High,
            ),
        ],
        error,
    )
}

fn session_zero(settings: &LauncherSettings, error: Option<ApiError>) -> Node {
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
        .child(el("h3").text("Session zero"))
        .child(radio_group(
            "Tone",
            Field::ToneChoice,
            vec![
                tone(
                    "heroic",
                    "Heroic",
                    "Bold heroes, clear stakes, victories worth cheering.",
                    StoryTone::Heroic,
                ),
                tone(
                    "grim",
                    "Grim",
                    "Hard choices, real danger and a darker world.",
                    StoryTone::Grim,
                ),
                tone(
                    "whimsical",
                    "Whimsical",
                    "Light, strange and playful.",
                    StoryTone::Whimsical,
                ),
            ],
            error,
        ))
        .child(radio_group(
            "Humour",
            Field::Humour,
            vec![
                humour("0", "None", "The story plays it straight.", 0),
                humour("1", "A little", "A wry line now and then.", 1),
                humour(
                    "2",
                    "Some",
                    "Jokes in the flavour, never in the outcomes.",
                    2,
                ),
                humour("3", "Lots", "Plenty of comedy around the story.", 3),
            ],
            error,
        ))
        .child(radio_group(
            "Violence",
            Field::ViolenceChoice,
            vec![
                violence(
                    "implied",
                    "Implied",
                    "Told around, not shown.",
                    ViolenceDescription::Implied,
                ),
                violence(
                    "plain",
                    "Plain",
                    "Described plainly.",
                    ViolenceDescription::Plain,
                ),
            ],
            error,
        ))
        .child(checkbox(
            Field::NoviceHelp,
            "Novice help: fewer choices and a guided prompt on a new player's first turns",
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

fn lines_and_veils(launcher: &LauncherForm, error: Option<ApiError>) -> Node {
    el("section")
        .class("launcher-section")
        .child(el("h3").text("Lines and veils"))
        .child(safety_list(
            Field::Lines,
            "Lines",
            "Content the story never includes. One per row.",
            &launcher.lines,
            error,
        ))
        .child(safety_list(
            Field::Veils,
            "Veils",
            "Content that can happen, but off-screen. One per row.",
            &launcher.veils,
            error,
        ))
        .into()
}

/// What the table may spend and who pays: shown here, changed on their own pages (the spending
/// limits page keeps the pace and the limit with their own checks; the campaign page keeps who
/// pays).
fn spending(campaign: &CampaignSettingsView, campaign_id: &str) -> Node {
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
        FundingModel::Sponsor => "You sponsor this table",
        FundingModel::SharedPot => "A shared pot",
    };
    el("section")
        .class("launcher-section")
        .child(el("h3").text("Spending"))
        .child(facts(vec![
            fact(
                "Table pace",
                format!(
                    "{}: {}",
                    copy::preset_name(draft.pace),
                    copy::preset_description(draft.pace)
                ),
            ),
            fact(
                "Spending limit",
                ceiling.map_or_else(
                    || "Not set".to_owned(),
                    |cents| format!("{} per active hour", money::price(cents)),
                ),
            ),
            fact("Who pays", who_pays),
        ]))
        .child(actions(vec![
            link("Change pace and limit", Route::Funding, "btn btn-outline"),
            link(
                "Change who pays",
                Route::Campaign {
                    campaign_id: campaign_id.to_owned(),
                },
                "btn btn-outline",
            ),
        ]))
        .into()
}

fn on_off(is_on: bool) -> &'static str {
    if is_on { "On" } else { "Off" }
}

/// What was set, for a game that has started or a person who is not the host; sound and pictures
/// only with `include_live` (the host changes them in the form above once the game has started).
fn summary(draft: &CampaignDraft, settings: &LauncherSettings, include_live: bool) -> Node {
    let rating = match draft.content_rating {
        Some(ContentRating::Teen) => "Teen",
        Some(ContentRating::Mature) => "Mature",
        None => "Not chosen",
    };
    let tone = match settings.tone {
        StoryTone::Heroic => "Heroic",
        StoryTone::Grim => "Grim",
        StoryTone::Whimsical => "Whimsical",
    };
    let quality = match settings.picture_quality {
        PictureQuality::Low => "Low",
        PictureQuality::Medium => "Medium",
        PictureQuality::High => "High",
    };
    let mut rows = vec![
        fact("Content rating", rating),
        fact("Storyteller", on_off(settings.storyteller)),
    ];
    if include_live {
        rows.extend([
            fact("Narration voices", on_off(draft.has_voice)),
            fact("Music", on_off(settings.music)),
            fact(
                "Scene pictures",
                on_off(draft.pictures == PictureDefault::Automatic),
            ),
            fact("Picture quality", quality),
        ]);
    }
    rows.extend([
        fact("Scene video", on_off(settings.scene_video)),
        fact("Tone", tone),
        fact("Novice help", on_off(settings.novice_help)),
        fact("Lines", settings.lines.len().to_string()),
        fact("Veils", settings.veils.len().to_string()),
    ]);
    facts(rows)
}
