//! The game launcher (#2021): the Play now tab and the settings on the session page.
//!
//! Play now and an adventure's Play open `/app/launcher/new` in a new tab, carrying a Play now key
//! the dashboard keeps on the device as it is clicked. The tab presses Play now by itself only
//! under that kept key (a link from anywhere else shows Start instead), so a reload repeats the
//! same press and never opens a second table; the address always holds the key (and the table a
//! replacement closes) of the press in progress. Then the tab replaces its address with the
//! session's launcher (or the lobby, while the host must still approve the price).
//!
//! On the session page the host sets the game up before opening the table. The settings come from
//! two reads, the campaign's settings (content rating, voices, pictures; spending is shown and
//! changed on its own pages) and the launcher's own (`LauncherSettings`); Save writes the first,
//! then the second, and says it saved only when both were saved.

use super::{Effect, Field, Form, History, Model, OperationSlot, Remote, Screen, Submit};
use crate::{
    api::{ApiCall, Reply},
    route::Route,
    wire::{ApiError, ErrorCode},
    wire_campaign::{
        CampaignRole, CampaignSettingsView, ContentRating, LauncherSettingsView, PictureDefault,
        PictureQuality, SaveDraftRequest, StoryTone, ViolenceDescription,
    },
};

/// The new tab that presses Play now (`Route::LauncherNew`). Sending and the answer are the model's
/// `play_now`, as everywhere Play now is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherNewScreen {
    /// The catalog adventure to start; the default when absent.
    pub adventure: Option<String>,
    /// The tab is asking the device whether its key is the one the dashboard kept. Otherwise,
    /// while nothing is sent or refused, the press waits for the host's Start.
    pub is_checking_key: bool,
    /// After `TableAlreadyOpen`: the host's open table, read from the dashboard, offered for
    /// resuming or (for a named adventure) closing; or the table a repeated replacement closes.
    pub open_table: Option<String>,
    /// The named adventure's name, for the words of the offer.
    pub adventure_name: Option<String>,
}

/// The settings form on the session page.
#[derive(Clone, PartialEq, Eq)]
pub struct LauncherForm {
    /// The session's campaign (hex), whose settings these are.
    pub campaign_id: String,
    /// The campaign's own settings (content rating, voices, pictures, spending).
    pub campaign: Remote<CampaignSettingsView>,
    /// The launcher's settings.
    pub launcher: Remote<LauncherSettingsView>,
    /// The lines as typed, one per row.
    pub lines: String,
    /// The veils as typed, one per row.
    pub veils: String,
    /// Save: idle, sending (the campaign part, then the launcher part) or refused.
    pub save: Submit,
    /// Both parts were saved and nothing was changed since.
    pub is_saved: bool,
    /// The generation the reads (or the save) were sent under: a reply sent under an older one is
    /// dropped by the model.
    asked_generation: u64,
}

impl std::fmt::Debug for LauncherForm {
    /// Lines and veils can be personal, so only whether any were typed is printed.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LauncherForm")
            .field("campaign_id", &self.campaign_id)
            .field("campaign", &self.campaign)
            .field("launcher", &self.launcher)
            .field("has_lines", &!self.lines.is_empty())
            .field("has_veils", &!self.veils.is_empty())
            .field("save", &self.save)
            .field("is_saved", &self.is_saved)
            .finish_non_exhaustive()
    }
}

/// The settings the host may still change once the game has started: sound and pictures (owner,
/// 2026-11-30, #2021). Everything else is set before the game. `LauncherSettings::with_live_from`
/// is the same set on the server.
pub const LIVE_FIELDS: [Field; 4] = [
    Field::NarrationVoices,
    Field::Music,
    Field::ScenePictures,
    Field::PictureQualityChoice,
];

impl LauncherForm {
    /// Whether this person may change settings at all: the host, with both parts loaded.
    pub fn can_edit(&self) -> bool {
        self.campaign.ready().is_some_and(|view| view.can_edit)
            && self.launcher.ready().is_some_and(|view| view.can_edit)
    }

    /// Whether every setting may change now: the host, before the game has started.
    pub fn is_editable(&self, has_started: bool) -> bool {
        !has_started && self.can_edit()
    }

    /// Whether `field` may change now: anything before the start, sound and pictures after it.
    pub fn may_change(&self, field: Field, has_started: bool) -> bool {
        self.can_edit() && (!has_started || LIVE_FIELDS.contains(&field))
    }
}

fn rows(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Model {
    pub(super) fn enter_launcher_new(
        &mut self,
        adventure: Option<String>,
        operation: Option<String>,
        replace: Option<String>,
    ) -> Vec<Effect> {
        self.play_now = Submit::Idle;
        self.play_adventure.clone_from(&adventure);
        self.play_replace.clone_from(&replace);
        let is_checking_key = operation.is_some() && replace.is_none();
        self.screen = Screen::LauncherNew(LauncherNewScreen {
            adventure,
            is_checking_key,
            open_table: replace,
            adventure_name: None,
        });
        match operation {
            Some(operation) => {
                self.play_operation = Remote::Ready(operation.clone());
                if is_checking_key {
                    vec![Effect::CheckLauncherKey(operation)]
                } else {
                    Vec::new()
                }
            }
            None => {
                self.play_operation = Remote::Loading;
                vec![self.issue_operation(OperationSlot::Primary)]
            }
        }
    }

    /// The device answered whether the tab's key is the dashboard's: only then is Play now pressed
    /// without the host pressing Start.
    pub(super) fn launcher_key_checked(&mut self, operation: &str, is_kept: bool) -> Vec<Effect> {
        let is_this_key = self.play_operation.ready().map(String::as_str) == Some(operation);
        let Screen::LauncherNew(screen) = &mut self.screen else {
            return Vec::new();
        };
        if !screen.is_checking_key || !is_this_key {
            return Vec::new();
        }
        screen.is_checking_key = false;
        if !is_kept {
            return Vec::new();
        }
        let adventure = screen.adventure.clone();
        self.press_play_now(adventure, false)
    }

    /// Play now, an adventure's Play or a replacement, pressed on the launcher tab: the address is
    /// updated to the press's key (and the table it closes): a reload repeats exactly this press.
    /// When standalone live sessions are active, launches directly via `POST /app/api/live-session`
    /// instead of stalling on multi-host placement/funding approval.
    pub(super) fn press_play_now(
        &mut self,
        adventure: Option<String>,
        replace_open_table: bool,
    ) -> Vec<Effect> {
        if self.live_session_available() {
            if !self.account().is_some_and(|account| account.is_verified) {
                return Vec::new();
            }
            return self.start_live_session(None, adventure);
        }
        let mut effects = self.play_now_intent(adventure, replace_open_table);
        // Only a press that was sent now: a second press while one is out sends nothing.
        let was_sent = effects.iter().any(|effect| {
            matches!(
                effect,
                Effect::Api {
                    call: ApiCall::PlayNow(_),
                    ..
                }
            )
        });
        if was_sent && matches!(self.screen, Screen::LauncherNew(_)) {
            effects.push(Effect::ReplaceUrl(
                Route::launcher_new(
                    self.play_adventure.clone(),
                    self.play_operation.ready().cloned(),
                    self.play_replace.clone(),
                )
                .path(),
            ));
        }
        effects
    }

    /// A key issued on the launcher tab (opened without one, or after a definite refusal): the
    /// address keeps it, and the host presses Start or the offered choice under it.
    pub(super) fn launcher_key_issued(&mut self) -> Vec<Effect> {
        let Screen::LauncherNew(screen) = &self.screen else {
            return Vec::new();
        };
        let Some(operation) = self.play_operation.ready().cloned() else {
            return Vec::new();
        };
        vec![Effect::ReplaceUrl(
            Route::launcher_new(screen.adventure.clone(), Some(operation), None).path(),
        )]
    }

    /// A link to the launcher tab was used: its key is kept on the device for that tab, and the
    /// next link gets a fresh one.
    pub(super) fn launcher_opened(&mut self, operation: String) -> Vec<Effect> {
        if !matches!(self.screen, Screen::Dashboard(_) | Screen::PlaySessions(_)) {
            return Vec::new();
        }
        self.play_operation = Remote::Loading;
        vec![
            Effect::KeepLauncherKey(operation),
            self.issue_operation(OperationSlot::Primary),
        ]
    }

    /// Where a Play now that succeeded goes: in the launcher tab the address is replaced, so Back
    /// does not press Play now again.
    pub(super) fn play_now_history(&self) -> History {
        if matches!(self.screen, Screen::LauncherNew(_)) {
            History::Replace
        } else {
            History::Push
        }
    }

    /// The dashboard read after a refusal: on the launcher tab it names the host's open table.
    pub(super) fn launcher_dashboard(
        &mut self,
        result: Result<crate::wire_campaign::DashboardView, ApiError>,
    ) -> Vec<Effect> {
        let Screen::LauncherNew(screen) = &mut self.screen else {
            return Vec::new();
        };
        let Ok(view) = result else {
            return Vec::new();
        };
        screen.open_table = view
            .campaigns
            .iter()
            .find(|campaign| {
                campaign.role == CampaignRole::Host
                    && !campaign.is_archived
                    && campaign.live_session_id.is_some()
            })
            .and_then(|campaign| campaign.live_session_id.clone());
        screen.adventure_name = screen.adventure.as_ref().and_then(|adventure| {
            view.adventures
                .iter()
                .find(|offered| &offered.adventure_id == adventure)
                .map(|offered| offered.name.clone())
        });
        Vec::new()
    }

    /// On the launcher tab, the open table offered for closing after `TableAlreadyOpen`.
    pub(super) fn launcher_open_table(&self) -> Option<String> {
        match &self.screen {
            Screen::LauncherNew(screen) => screen.open_table.clone(),
            _ => None,
        }
    }

    /// Asks for the settings once the session page knows its campaign. A newer generation drops
    /// replies still out: reads are asked again, and a save whose answer was dropped is shown as
    /// not confirmed, with the host's edits kept.
    pub(super) fn load_launcher_settings(&mut self) -> Vec<Effect> {
        let generation = self.generation;
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let Some(view) = screen.launch.ready() else {
            return Vec::new();
        };
        let campaign_id = view.campaign_id.clone();
        let form = screen.launcher.get_or_insert_with(|| {
            Box::new(LauncherForm {
                campaign_id: campaign_id.clone(),
                campaign: Remote::Loading,
                launcher: Remote::Loading,
                lines: String::new(),
                veils: String::new(),
                save: Submit::Idle,
                is_saved: false,
                // Never sent yet: asked below.
                asked_generation: generation.wrapping_sub(1),
            })
        });
        if form.asked_generation == generation {
            return Vec::new();
        }
        if form.save.is_sending() {
            form.save = Submit::Refused(ApiError::of(ErrorCode::UnknownOutcome));
            return Vec::new();
        }
        if !matches!(form.campaign, Remote::Loading) && !matches!(form.launcher, Remote::Loading) {
            return Vec::new();
        }
        form.asked_generation = generation;
        form.campaign = Remote::Loading;
        form.launcher = Remote::Loading;
        vec![
            Effect::Api {
                generation,
                call: ApiCall::CampaignSettings {
                    campaign_id: campaign_id.clone(),
                },
            },
            Effect::Api {
                generation,
                call: ApiCall::LauncherSettings { campaign_id },
            },
        ]
    }

    /// Whether the session page's settings are being saved (the table waits until they are).
    pub(super) fn is_saving_launcher(&self) -> bool {
        matches!(&self.screen, Screen::Play(screen)
            if screen.launcher.as_ref().is_some_and(|form| form.save.is_sending()))
    }

    /// The form, while nothing is being saved and the host may change `field` now (any field the
    /// host may change, for Save).
    fn launcher_form(&mut self, field: Option<Field>) -> Option<&mut LauncherForm> {
        let Screen::Play(screen) = &mut self.screen else {
            return None;
        };
        let has_started = screen.launch.ready().is_none_or(|view| view.has_started);
        let form = screen.launcher.as_deref_mut()?;
        let may_change = match field {
            Some(field) => form.may_change(field, has_started),
            None => form.can_edit(),
        };
        (may_change && !form.save.is_sending()).then_some(form)
    }

    pub(super) fn edit_launcher(&mut self, field: Field, value: &str) -> bool {
        let Some(form) = self.launcher_form(Some(field)) else {
            return false;
        };
        let (Remote::Ready(campaign), Remote::Ready(launcher)) =
            (&mut form.campaign, &mut form.launcher)
        else {
            return false;
        };
        let draft = &mut campaign.draft;
        let settings = &mut launcher.settings;
        match (field, value) {
            (Field::ContentRatingChoice, "teen") => {
                draft.content_rating = Some(ContentRating::Teen);
            }
            (Field::ContentRatingChoice, "mature") => {
                draft.content_rating = Some(ContentRating::Mature);
            }
            (Field::PictureQualityChoice, "low") => settings.picture_quality = PictureQuality::Low,
            (Field::PictureQualityChoice, "medium") => {
                settings.picture_quality = PictureQuality::Medium;
            }
            (Field::PictureQualityChoice, "high") => {
                settings.picture_quality = PictureQuality::High;
            }
            (Field::ToneChoice, "heroic") => settings.tone = StoryTone::Heroic,
            (Field::ToneChoice, "grim") => settings.tone = StoryTone::Grim,
            (Field::ToneChoice, "whimsical") => settings.tone = StoryTone::Whimsical,
            (Field::ViolenceChoice, "implied") => settings.violence = ViolenceDescription::Implied,
            (Field::ViolenceChoice, "plain") => settings.violence = ViolenceDescription::Plain,
            (Field::Humour, level) => match level.parse() {
                Ok(level) => settings.humour = level,
                Err(_) => return false,
            },
            (Field::Lines, text) => text.clone_into(&mut form.lines),
            (Field::Veils, text) => text.clone_into(&mut form.veils),
            _ => return false,
        }
        form.is_saved = false;
        true
    }

    pub(super) fn toggle_launcher(&mut self, field: Field, is_on: bool) -> bool {
        let Some(form) = self.launcher_form(Some(field)) else {
            return false;
        };
        let (Remote::Ready(campaign), Remote::Ready(launcher)) =
            (&mut form.campaign, &mut form.launcher)
        else {
            return false;
        };
        let draft = &mut campaign.draft;
        let settings = &mut launcher.settings;
        match field {
            Field::Storyteller => settings.storyteller = is_on,
            Field::StoryMemory => settings.story_memory = is_on,
            Field::NarrationVoices => draft.has_voice = is_on,
            Field::Music => settings.music = is_on,
            Field::TalkToCharacters => settings.talk_to_characters = is_on,
            Field::ChoiceHints => settings.choice_hints = is_on,
            Field::ScenePictures => {
                draft.pictures = if is_on {
                    PictureDefault::Automatic
                } else {
                    PictureDefault::ExistingArtOnly
                };
            }
            Field::SceneVideo => settings.scene_video = is_on,
            Field::NoviceHelp => settings.novice_help = is_on,
            _ => return false,
        }
        form.is_saved = false;
        true
    }

    /// Save: the campaign's part first; its answer sends the launcher's part.
    pub(super) fn submit_launcher(&mut self, form_kind: Form) -> Vec<Effect> {
        if form_kind != Form::LauncherSettings {
            return Vec::new();
        }
        let generation = self.generation;
        let Some(form) = self.launcher_form(None) else {
            return Vec::new();
        };
        let Remote::Ready(campaign) = &form.campaign else {
            return Vec::new();
        };
        let draft = campaign.draft.clone();
        form.save = Submit::Sending;
        form.is_saved = false;
        form.asked_generation = generation;
        vec![Effect::Api {
            generation,
            call: ApiCall::SaveCampaignSettings {
                campaign_id: form.campaign_id.clone(),
                request: SaveDraftRequest { draft },
            },
        }]
    }

    /// A settings answer on the session page: a read, or a step of Save.
    pub(super) fn launcher_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let Some(form) = screen.launcher.as_deref_mut() else {
            return Vec::new();
        };
        match reply {
            Reply::CampaignSettings(result) => {
                let is_saving = form.save.is_sending();
                match result {
                    Ok(view) => form.campaign = Remote::Ready(view),
                    Err(error) if is_saving => {
                        form.save = Submit::Refused(error);
                        return vec![Effect::Focus(super::FocusTarget::ErrorSummary)];
                    }
                    Err(error) => form.campaign = Remote::Failed(error),
                }
                if !is_saving {
                    return Vec::new();
                }
                let Remote::Ready(launcher) = &form.launcher else {
                    form.save = Submit::Refused(ApiError::of(ErrorCode::Unavailable));
                    return Vec::new();
                };
                let mut settings = launcher.settings.clone();
                settings.lines = rows(&form.lines);
                settings.veils = rows(&form.veils);
                vec![Effect::Api {
                    generation,
                    call: ApiCall::SaveLauncherSettings {
                        campaign_id: form.campaign_id.clone(),
                        settings,
                    },
                }]
            }
            Reply::LauncherSettings(result) => {
                let is_saving = form.save.is_sending();
                match result {
                    Ok(view) => {
                        form.lines = view.settings.lines.join("\n");
                        form.veils = view.settings.veils.join("\n");
                        form.launcher = Remote::Ready(view);
                        if is_saving {
                            form.save = Submit::Idle;
                            form.is_saved = true;
                        }
                        Vec::new()
                    }
                    Err(error) if is_saving => {
                        form.save = Submit::Refused(error);
                        vec![Effect::Focus(super::FocusTarget::ErrorSummary)]
                    }
                    Err(error) => {
                        form.launcher = Remote::Failed(error);
                        Vec::new()
                    }
                }
            }
            _ => Vec::new(),
        }
    }
}
