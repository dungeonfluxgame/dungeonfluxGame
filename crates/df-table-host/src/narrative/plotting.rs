//! Session Zero guardrails, premise composition, and background 3-scene lobby story plotting.

use std::sync::Arc;

use df_playground::seat::wire::StoryDraft;

use super::NarrativeDirector;
use super::story_spine::STORYTELLER_MODEL_VARIABLE;
use crate::persona::story::{Story, StoryRequest};
use crate::state::AppState;

/// Live status of the background narrative plotter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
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

/// Default model for narrative story plotting and intro generation.
pub const NARRATIVE_PLOT_MODEL: &str = "gpt-6-luna";

/// The id rule every plotted story's direction ends with: the storyteller invents the NPC ids.
pub(crate) const NPC_ID_RULE: &str = "Create new plain snake_case NPC ids; never include the \
     player hero id in the story's characters list.";

/// Session Zero and safety guardrails (mirrored from the Game Launcher's `LauncherSettings`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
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

impl NarrativeDirector {
    /// Current plotting status (`Idle`, `Plotting`, `Ready`, or `Failed`).
    pub fn status(&self) -> NarrativePlotStatus {
        self.lock().status.clone()
    }

    /// Preview draft of the most recently generated story, for the host's Review screen.
    pub fn draft(&self) -> Option<StoryDraft> {
        self.lock().draft.clone()
    }

    /// Sets the plot status, for a story kept without plotting (the host's predefined story) and
    /// for a free-roam adventure that has none.
    pub(crate) fn set_status(&self, status: NarrativePlotStatus) {
        let mut guard = self.lock();
        guard.status = status;
        if !matches!(guard.status, NarrativePlotStatus::Ready { .. }) {
            guard.draft = None;
        }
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
            parts.push(format!(
                "Host story direction and required plot points (honor every plot point across the \
                 scenes, beats, and cast): {custom}"
            ));
        }
        parts.join(" ")
    }

    /// Starts plotting a new 3-scene arc in the background via `persona::story::plot_from_setup`
    /// using [`NARRATIVE_PLOT_MODEL`] (`gpt-6-luna`), from the host's lobby: it sets the status
    /// (`Plotting`, then `Ready` or `Failed`), keeps the plot, logs `NARRATIVE plot_ready` or
    /// `plot_failed` and puts the lobby up again; it never touches the TV's scene. The plot is
    /// kept under its own story lock, not `StoryRoutes`' shared one.
    pub fn plot_in_background(&self, app: &Arc<AppState>, premise: String, fallback_title: String) {
        let Some(text) = app.text() else {
            let reason = "no_text_runtime".to_owned();
            app.record_line(format!("NARRATIVE plot_failed reason={reason}"));
            self.lock().status = NarrativePlotStatus::Failed { reason };
            return;
        };
        {
            let mut guard = self.lock();
            guard.status = NarrativePlotStatus::Plotting;
            guard.draft = None;
        }
        let app_bg = Arc::clone(app);
        let prompt_for_draft = premise.clone();
        let plot_model = crate::environment::text(STORYTELLER_MODEL_VARIABLE)
            .map(|raw| raw.trim().to_owned())
            .filter(|raw| !raw.is_empty())
            .unwrap_or_else(|| NARRATIVE_PLOT_MODEL.to_owned());
        let request = StoryRequest {
            premise,
            cast: Vec::new(),
            scenes: vec![
                "opening".to_owned(),
                "investigation".to_owned(),
                "confrontation".to_owned(),
            ],
            // The lobby's plot is for the seats: their heroes are its players, joined at Start.
            seated: true,
            two_pass: true,
            model: Some(plot_model.clone()),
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
                    let draft = StoryDraft {
                        prompt: prompt_for_draft,
                        title: title.clone(),
                        hook: story.hook.clone(),
                        scenes: story
                            .scenes
                            .iter()
                            .map(|scene| scene.place.clone())
                            .collect(),
                        plot_points: story
                            .beats
                            .iter()
                            .map(|beat| beat.turns_on.clone())
                            .collect(),
                        cast: story
                            .characters
                            .iter()
                            .filter(|character| !character.is_player())
                            .map(|character| format!("{} ({})", character.name, character.role))
                            .collect(),
                    };
                    {
                        let mut guard = app_bg.narrative().lock();
                        guard.status = NarrativePlotStatus::Ready {
                            title: title.clone(),
                            hook: story.hook.clone(),
                            scenes,
                            characters,
                        };
                        guard.draft = Some(draft);
                    }
                    app_bg.record_line(format!(
                        "NARRATIVE plot_ready model={plot_model} title={title} \
                         scenes={scenes} characters={characters}"
                    ));
                }
                Err(reason) => {
                    app_bg.narrative().lock().status = NarrativePlotStatus::Failed {
                        reason: reason.clone(),
                    };
                    app_bg.record_line(format!("NARRATIVE plot_failed reason={reason}"));
                }
            }
            if !crate::seat::adventure::reviewing(&app_bg) {
                let _ = crate::seat::lobby::show(&app_bg).await;
            }
        });
    }

    /// Reads the currently stored plotted story from disk, if one exists.
    pub fn load_story(&self, app: &AppState) -> Option<Story> {
        let path = crate::persona::story::story_path(app);
        crate::persona::story::read_story(&path).ok()
    }
}
