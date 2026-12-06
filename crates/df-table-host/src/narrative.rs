//! Single shared Narrative Engine director (`NarrativeDirector`) for `df-table-host`.
//!
//! Coordinates story plotting (`crate::persona::story::plot_from_setup`), Session Zero + Lines &
//! Veils guardrails from the Game Launcher / Session Setup, opening-scene realization on `/tv`,
//! party persona binding + opening Act asks on `/play`, and typed musical impulses to
//! `crate::tempo::TempoDirector`.

use std::sync::{Arc, Mutex, PoisonError};

use df_playground::fixture::PlateKind;
use df_playground::overlay::{Edit, Glyph, Progress, StoryMark};
use df_playground::scene::{ImageSlot, SceneChange};
use df_playground::seat::wire::{AskKind, SuggestedLine};

/// Live status of the background narrative plotter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NarrativePlotStatus {
    #[default]
    Idle,
    Plotting,
    Ready {
        title: String,
        hook: String,
        scenes: usize,
        characters: usize,
    },
    Failed {
        reason: String,
    },
}

use crate::persona::story::{Story, StoryRequest, StoryScene};
use crate::seat::book::Book;
use crate::seat::talk::Asking;
use crate::state::AppState;
use crate::tempo::TempoSignal;
use crate::tempo::request::ImpulseRequest;

const OPENING_BACKDROP: &str = "tv-lobby-hall.png";
/// Default model for narrative story plotting and intro generation.
pub const NARRATIVE_PLOT_MODEL: &str = "gpt-6-luna";
/// Story stinger clip played on `/tv` when transitioning from the lobby into the story.
pub const STORY_STINGER_MEDIA: &str = "sting-reveal.mp3";
/// Default volume percent for the opening story stinger.
const STORY_STINGER_VOLUME: u8 = 85;

/// Session Zero and safety guardrails (mirrored from the Game Launcher's `LauncherSettings`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionZeroConstraints {
    /// 0 (none) to 3 (lots).
    pub humour: u8,
    /// e.g. `"Implied"` or `"Plain"`.
    pub violence: String,
    /// Guided prompts for newer players on their first turns.
    pub novice_help: bool,
    /// Content the story must never include.
    pub lines: Vec<String>,
    /// Content that may happen only off-screen.
    pub veils: Vec<String>,
}

/// Typed session-setup inputs handed to [`NarrativeDirector::build_premise`].
#[derive(Debug, Clone, Copy)]
pub struct StoryBrief<'a> {
    pub setting: &'a str,
    pub tone: &'a str,
    pub story_focus: &'a str,
    pub narration_style: &'a str,
    pub narrative_freedom: u8,
    pub exploration_depth: u8,
    pub story_direction: &'a str,
}

/// Typed musical impulses emitted by the narrative engine into [`crate::tempo::TempoDirector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrativeSignal {
    OpeningScene,
    SceneAdvance,
}

impl TempoSignal for NarrativeSignal {
    fn into_impulse(self) -> ImpulseRequest {
        let (kind, note) = match self {
            Self::OpeningScene => ("scene_change", "narrative:opening_scene"),
            Self::SceneAdvance => ("scene_change", "narrative:scene_advance"),
        };
        ImpulseRequest {
            kind: kind.to_owned(),
            intensity: None,
            note: Some(note.to_owned()),
        }
    }
}

#[derive(Debug, Default)]
struct DirectorState {
    status: NarrativePlotStatus,
    constraints: SessionZeroConstraints,
    active_scene_index: usize,
}

/// Single shared Narrative Engine facade owned by [`AppState`].
#[derive(Debug, Default)]
pub struct NarrativeDirector {
    state: Mutex<DirectorState>,
}

impl NarrativeDirector {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DirectorState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Current plotting status (`Idle`, `Plotting`, `Ready`, or `Failed`).
    pub fn status(&self) -> NarrativePlotStatus {
        self.lock().status.clone()
    }

    /// Updates Session Zero & Lines/Veils constraints from the Game Launcher or Session Setup.
    pub fn set_constraints(&self, constraints: SessionZeroConstraints) {
        self.lock().constraints = constraints;
    }

    /// Returns a copy of the active Session Zero constraints.
    pub fn constraints(&self) -> SessionZeroConstraints {
        self.lock().constraints.clone()
    }

    /// Builds the structured storyteller premise combining setup choices with Session Zero &
    /// Lines/Veils guardrails.
    pub fn build_premise(&self, brief: StoryBrief<'_>) -> String {
        let constraints = self.constraints();
        let mut parts = vec![format!(
            "Setting: {}. Tone: {}. Story focus: {}. Narration style: {}. \
             Narrative freedom: {}%, Exploration depth: {}%.",
            brief.setting,
            brief.tone,
            brief.story_focus,
            brief.narration_style,
            brief.narrative_freedom,
            brief.exploration_depth,
        )];
        let humour_words = match constraints.humour {
            0 => "Humour: none (play it straight).",
            1 => "Humour: a little (an occasional wry line).",
            2 => "Humour: some (light flavour, never undercutting stakes).",
            _ => "Humour: plenty of wit around the story.",
        };
        parts.push(humour_words.to_owned());
        if !constraints.violence.trim().is_empty() {
            parts.push(format!("Violence: {}.", constraints.violence.trim()));
        }
        if constraints.novice_help {
            parts.push("Keep opening choices clear and welcoming for new players.".to_owned());
        }
        if !constraints.lines.is_empty() {
            parts.push(format!(
                "Hard lines (NEVER include): {}.",
                constraints.lines.join("; ")
            ));
        }
        if !constraints.veils.is_empty() {
            parts.push(format!(
                "Veils (keep strictly off-screen): {}.",
                constraints.veils.join("; ")
            ));
        }
        let custom = brief.story_direction.trim();
        if custom.is_empty() {
            parts.push(
                "Begin an unforgettable opening chapter with a clear hook, an intriguing mystery \
                 or threat, and memorable locals the party can immediately engage."
                    .to_owned(),
            );
        } else {
            parts.push(format!("Host story direction: {custom}"));
        }
        parts.join(" ")
    }

    /// Starts plotting a new 3-scene arc in the background through `persona::story::plot_from_setup`
    /// using [`NARRATIVE_PLOT_MODEL`] (`gpt-6-luna`).
    pub fn plot_in_background(&self, app: &Arc<AppState>, premise: String, fallback_title: String) {
        let Some(text) = app.text() else {
            self.lock().status = NarrativePlotStatus::Idle;
            return;
        };
        self.lock().status = NarrativePlotStatus::Plotting;
        let app_bg = Arc::clone(app);
        let request = StoryRequest {
            premise,
            cast: Vec::new(),
            scenes: vec![
                "opening".to_owned(),
                "investigation".to_owned(),
                "confrontation".to_owned(),
            ],
            model: Some(NARRATIVE_PLOT_MODEL.to_owned()),
        };
        tokio::spawn(async move {
            match crate::persona::story::plot_from_setup(Arc::clone(&app_bg), text, request).await {
                Ok(story) => {
                    let title = if story.title.trim().is_empty() {
                        fallback_title
                    } else {
                        story.title.clone()
                    };
                    let scenes = story.scenes.len();
                    let characters = story.characters.len();
                    app_bg.narrative().lock().status = NarrativePlotStatus::Ready {
                        title: title.clone(),
                        hook: story.hook.clone(),
                        scenes,
                        characters,
                    };
                    app_bg.record_line(format!(
                        "NARRATIVE plot_ready model={NARRATIVE_PLOT_MODEL} title={title} \
                         scenes={scenes} characters={characters}"
                    ));
                    if !story.hook.trim().is_empty() {
                        let mut changes = vec![
                            SceneChange::Home {
                                edit: df_playground::home::change::HomeEdit::Clear {},
                            },
                            SceneChange::Screen {
                                edit: df_playground::lobby::change::ScreenEdit::LobbyClear {},
                            },
                            SceneChange::Screen {
                                edit: df_playground::lobby::change::ScreenEdit::LoadingClear {},
                            },
                            SceneChange::Narration {
                                text: Some(story.hook.clone()),
                                speaker: Edit::Set("Dungeon Master".to_owned()),
                                badge: Edit::Set(Glyph::Star),
                                continue_label: Edit::Keep,
                                voice: None,
                                placement: None,
                                progress: Edit::Keep,
                            },
                        ];
                        if let Some(speech) = app_bg.speech()
                            && let Some(crate::speech::Voiced::Played { clip, .. }) =
                                speech.narrate(&story.hook).await
                        {
                            changes.push(crate::speech::sound_change(&clip));
                        }
                        let _ = crate::playground::apply_scene_changes(&app_bg, changes).await;
                    }
                }
                Err(reason) => {
                    app_bg.narrative().lock().status = NarrativePlotStatus::Failed {
                        reason: reason.clone(),
                    };
                    app_bg.record_line(format!("NARRATIVE plot_failed reason={reason}"));
                }
            }
        });
    }

    /// Kicks off the story transition from the lobby: clears Home/Lobby/Loading overlays on `/tv`,
    /// paints the clean intro backdrop, plays the opening story stinger (`sting-reveal.mp3`) on
    /// `/tv`, shows and voices the Dungeon Master's opening intro immediately (via ElevenLabs TTS
    /// on `Target::Tv` when started), signals [`crate::tempo::TempoDirector`], and starts creating
    /// the story plan concurrently using [`NARRATIVE_PLOT_MODEL`] (`gpt-6-luna`).
    pub async fn kickoff_story_and_intro(&self, app: &Arc<AppState>, party_summary: &str) {
        let opening_intro = self
            .load_story(app)
            .map(|story| story.hook)
            .filter(|hook| !hook.trim().is_empty())
            .unwrap_or_else(|| {
                "Morning mist clings to the cobblestones beyond the walled town gate. \
                 Somewhere behind those stone towers, a quiet reckoning is already underway \
                 as you step onto the market road and the first bells ring."
                    .to_owned()
            });

        let voiced = match app.speech() {
            Some(speech) => speech.narrate(&opening_intro).await,
            None => None,
        };

        // Switch to the clean scene fixture BEFORE placing the DM intro narration so the scenario
        // runner does not need to switch fixtures and wipe the DM box while the intro is speaking.
        let _ = crate::playground::go_fixture(app, "painters_day.json").await;

        let mut changes = vec![
            SceneChange::Home {
                edit: df_playground::home::change::HomeEdit::Clear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LobbyClear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LoadingClear {},
            },
            SceneChange::Narration {
                text: Some(opening_intro.clone()),
                speaker: Edit::Set("Dungeon Master".to_owned()),
                badge: Edit::Set(Glyph::Star),
                continue_label: Edit::Keep,
                voice: None,
                placement: None,
                progress: Edit::Keep,
            },
        ];
        let stinger_path = crate::media_library::media_directory(app.playground().files())
            .join(STORY_STINGER_MEDIA);
        let has_stinger = stinger_path.is_file();
        if has_stinger {
            changes.push(SceneChange::Sound {
                media: STORY_STINGER_MEDIA.to_owned(),
                target: df_playground::scene::Target::Tv,
                volume_percent: STORY_STINGER_VOLUME,
            });
        }
        if let Some(crate::speech::Voiced::Played { clip, .. }) = &voiced {
            changes.push(crate::speech::sound_change(clip));
        }
        let stinger_played = crate::playground::apply_scene_changes(app, changes)
            .await
            .is_ok()
            && has_stinger;
        let intro_clip = match &voiced {
            Some(crate::speech::Voiced::Played { clip, .. }) => Some(clip.clone()),
            _ => None,
        };
        app.schedule_dm_narration_clear(
            intro_clip,
            crate::persona::routes::rest_of_narration(&opening_intro),
        );

        app.seats().talk().hear(None, &opening_intro);

        if let Some(tempo) = app.tempo() {
            let _ = tempo.signal(NarrativeSignal::OpeningScene).await;
        }

        let npc_id_rule = "Create new plain snake_case NPC ids; never include the player hero id \
             in the story's characters list.";
        let direction = if party_summary.trim().is_empty() {
            format!(
                "Open on the road before the walled market town with an evocative intro hook and \
                 a three-scene arc. {npc_id_rule}"
            )
        } else {
            format!("{party_summary} {npc_id_rule}")
        };
        let premise = self.build_premise(StoryBrief {
            setting: "Fantasy Frontier Town & Market Road",
            tone: "Heroic & Atmospheric",
            story_focus: "Exploration, Mystery & Intrigue",
            narration_style: "Cinematic",
            narrative_freedom: 80,
            exploration_depth: 75,
            story_direction: &direction,
        });
        self.plot_in_background(app, premise, "The Road to Market".to_owned());

        app.record_line(format!(
            "NARRATIVE kickoff model={NARRATIVE_PLOT_MODEL} stinger={} played={stinger_played} \
             intro_voiced={}",
            STORY_STINGER_MEDIA,
            matches!(voiced, Some(crate::speech::Voiced::Played { .. }))
        ));
    }

    /// Reads the currently stored plotted story from disk, if one exists.
    pub fn load_story(&self, app: &AppState) -> Option<Story> {
        let path = crate::persona::story::story_path(app);
        crate::persona::story::read_story(&path).ok()
    }

    /// Transitions `/tv` and `/play` from the Lobby into the plotted opening scene:
    /// - Shows the story title, scene progress, backdrop, and opening narration on `/tv`.
    /// - Binds every seated hero to its persona so `/play` opens the live Play screen.
    /// - Records the opening narration on the Story log and sends 3 contextual opening Act cards
    ///   to every seated phone.
    /// - Posts a typed [`NarrativeSignal::OpeningScene`] impulse to [`crate::tempo::TempoDirector`].
    pub async fn begin_opening_scene(
        &self,
        app: &AppState,
        fallback_title: &str,
        fallback_blurb: &str,
    ) {
        let story = self.load_story(app);
        let (title, place, total_scenes, narration, asking) = match &story {
            Some(plotted) => {
                let title = if plotted.title.trim().is_empty() {
                    fallback_title.to_owned()
                } else {
                    plotted.title.clone()
                };
                let total = u16::try_from(plotted.scenes.len().max(1)).unwrap_or(1);
                let first_scene = plotted.scenes.first();
                let place = first_scene
                    .map(|scene| scene.place.clone())
                    .unwrap_or_else(|| "Opening Scene".to_owned());
                let narration = compose_opening_narration(plotted, first_scene);
                let asking = opening_ask_for_story(plotted, first_scene);
                (title, place, total, narration, asking)
            }
            None => {
                let title = fallback_title.to_owned();
                let place = "Opening Scene".to_owned();
                let narration = fallback_blurb.to_owned();
                let asking = fallback_opening_ask(&title);
                (title, place, 1, narration, asking)
            }
        };

        self.lock().active_scene_index = 0;

        // 1. Voice opening narration if TTS is started, then update TV with opening backdrop,
        //    story mark, opening narration, and synchronized voice clip.
        let voiced = match app.speech() {
            Some(speech) => speech.narrate(&narration).await,
            None => None,
        };
        let mut changes = vec![
            SceneChange::Image {
                slot: ImageSlot::TvBackdrop,
                media: OPENING_BACKDROP.to_owned(),
                caption: None,
                rotation_degrees: 0,
                slide: None,
                layout: None,
                plate: PlateKind::default(),
            },
            SceneChange::Story {
                mark: StoryMark {
                    title: title.clone(),
                    progress: Some(Progress {
                        index: 1,
                        total: total_scenes,
                        title: Some(place.clone()),
                    }),
                },
            },
            SceneChange::Narration {
                text: Some(narration.clone()),
                speaker: Edit::Set(place.clone()),
                badge: Edit::Set(Glyph::Star),
                continue_label: Edit::Keep,
                voice: None,
                placement: None,
                progress: Edit::Keep,
            },
        ];
        if let Some(crate::speech::Voiced::Played { clip, .. }) = &voiced {
            changes.push(crate::speech::sound_change(clip));
        }
        let _ = crate::playground::apply_scene_changes(app, changes).await;

        // 2. Bind each seated hero to a persona so `/play` switches to the live Play screen.
        let mut seat_ids = Vec::new();
        if let Ok(mut open) = app.seats().open().await {
            let bindings: Vec<(u64, String)> = open
                .books()
                .records()
                .iter()
                .map(|record| {
                    let persona = record.persona.clone().unwrap_or_else(|| {
                        record.hero.map_or_else(
                            || format!("seat-{}", record.seat),
                            |hero_id| format!("hero-{hero_id}"),
                        )
                    });
                    (record.seat, persona)
                })
                .collect();
            for (seat, persona) in bindings {
                let _ = open.books().bind_persona(seat, Some(&persona));
                seat_ids.push(seat);
            }
            let _ = open.save(Book::Seats).await;
        }

        // 3. Record opening narration on the Story log and post the first party Ask to `/play`.
        let ask_id = {
            let mut talk = app.seats().talk();
            talk.hear(None, &narration);
            if seat_ids.is_empty() {
                0
            } else {
                talk.ask(&seat_ids, asking)
            }
        };

        // 4. Signal TempoDirector (respecting creation_paused mute state).
        if let Some(tempo) = app.tempo() {
            let _ = tempo.signal(NarrativeSignal::OpeningScene).await;
        }

        app.record_line(format!(
            "NARRATIVE opening_scene title={title} place={place} seats={} ask={ask_id}",
            seat_ids.len()
        ));
    }
}

fn compose_opening_narration(story: &Story, first_scene: Option<&StoryScene>) -> String {
    let mut lines = Vec::new();
    if let Some(scene) = first_scene {
        if scene.dressing.is_empty() {
            lines.push(format!("You arrive at the {}.", scene.place));
        } else {
            let props = scene
                .dressing
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("At the {}, you take in {props}.", scene.place));
        }
    }
    if !story.hook.trim().is_empty() {
        lines.push(story.hook.trim().to_owned());
    }
    lines.join(" ")
}

fn opening_ask_for_story(story: &Story, first_scene: Option<&StoryScene>) -> Asking {
    let place = first_scene
        .map(|scene| scene.place.as_str())
        .unwrap_or("the square");
    let first_prop = first_scene
        .and_then(|scene| scene.dressing.first())
        .map(String::as_str)
        .unwrap_or("your surroundings");
    let lead_npc = story.characters.first();

    let mut cards = Vec::with_capacity(3);
    if let Some(npc) = lead_npc {
        cards.push(SuggestedLine {
            label: format!("Speak with {}", npc.name),
            line: format!(
                "I step up to {} and ask what really happened here.",
                npc.name
            ),
            thing: None,
        });
    }
    cards.push(SuggestedLine {
        label: format!("Inspect the {first_prop}"),
        line: format!("I move closer to examine the {first_prop} for anything out of place."),
        thing: None,
    });
    cards.push(SuggestedLine {
        label: "Scan the crowd for trouble".to_owned(),
        line: format!(
            "I hang back at the edge of the {place} and watch who seems too eager or too quiet."
        ),
        thing: None,
    });

    Asking {
        kind: AskKind::Line,
        prompt: format!("You stand in the {place}. What do you do first?"),
        cards,
        note: first_scene.map(|scene| scene.danger.clone()),
    }
}

fn fallback_opening_ask(title: &str) -> Asking {
    Asking {
        kind: AskKind::Line,
        prompt: format!("{title} begins. What do you do first?"),
        cards: vec![
            SuggestedLine {
                label: "Survey the scene".to_owned(),
                line: "I take a careful look around and note the nearest exits and faces."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Ask a local what's happening".to_owned(),
                line: "I approach the nearest bystander and ask what has everyone on edge."
                    .to_owned(),
                thing: None,
            },
            SuggestedLine {
                label: "Keep watch".to_owned(),
                line: "I keep a hand near my gear and watch the shadows for trouble.".to_owned(),
                thing: None,
            },
        ],
        note: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_premise_embeds_session_zero_and_lines_veils() {
        let director = NarrativeDirector::new();
        director.set_constraints(SessionZeroConstraints {
            humour: 1,
            violence: "Implied".to_owned(),
            novice_help: true,
            lines: vec!["spiders".to_owned()],
            veils: vec!["torture".to_owned()],
        });
        let premise = director.build_premise(StoryBrief {
            setting: "Medieval Fantasy",
            tone: "Heroic",
            story_focus: "Mystery & Intrigue",
            narration_style: "Cinematic",
            narrative_freedom: 80,
            exploration_depth: 75,
            story_direction: "Find the missing floodgate key.",
        });
        assert!(premise.contains("Medieval Fantasy"));
        assert!(premise.contains("Humour: a little"));
        assert!(premise.contains("Violence: Implied."));
        assert!(premise.contains("Hard lines (NEVER include): spiders."));
        assert!(premise.contains("Veils (keep strictly off-screen): torture."));
        assert!(premise.contains("Find the missing floodgate key."));
    }

    #[test]
    fn fallback_opening_ask_offers_three_cards() {
        let ask = fallback_opening_ask("The Key Beneath the Current");
        assert_eq!(ask.kind, AskKind::Line);
        assert_eq!(ask.cards.len(), 3);
        assert!(ask.prompt.contains("The Key Beneath the Current"));
    }
}
