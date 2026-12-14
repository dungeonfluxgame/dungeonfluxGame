//! The battle's rigged figures: `assets/battle/models/manifest.json`
//! (`df_battlefield::models::ModelManifest`) and the convention table, rigged models and standard
//! clips it names. The host serves only those files, so a request reaches nothing the manifest
//! does not list (planning/battle-models.md, "Serving"). It also times the modelled figures as the
//! page plays them ([`ModelTiming`]), so the paced ticks wait for their walks and actions
//! ([`MoveHold`]).
use std::collections::BTreeMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use df_battle_script::{BattleSnapshot, FeedEvent};
use df_battlefield::animator::{
    Role, action_ms_for, feed_acts, footing, hip_height_m, move_pace_for,
};
use df_battlefield::figures::heights;
use df_battlefield::models::{AnimProfile, ModelManifest};
use df_battlefield::sprites::SpriteManifest;
use df_battlefield::wire::{CombatantView, CombatantVisual, FeedLine, MODELS_MANIFEST_FILE};
use df_rig::{Conventions, RigProfile, RiggedModel, StandardClip};

use crate::custom_model::CustomModelStore;
use crate::dice::{DicePoll, HoldClock};
use crate::feed::{HIDDEN_EVENTS, actor_of, cue_of, path_of, target_of};
use crate::limits::SQUARE_M;
use crate::routes::{BattleHost, CachePolicy, sanitize_log_token, send_file_cached};
use crate::view::combatant_view;

/// The models' folder in the battle assets folder.
pub const MODELS_DIRECTORY: &str = "models";

/// The files of the models folder `manifest` names: itself, its convention table, every model
/// and every clip.
pub fn model_files(manifest: &ModelManifest) -> Vec<&str> {
    std::iter::once(MODELS_MANIFEST_FILE)
        .chain(manifest.files())
        .collect()
}

/// The models manifest in `assets_directory`, or why it cannot be read.
pub fn read_manifest(assets_directory: &FilePath) -> Result<ModelManifest, String> {
    let path = assets_directory
        .join(MODELS_DIRECTORY)
        .join(MODELS_MANIFEST_FILE);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: ModelManifest =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    manifest.validate().map_err(|error| error.to_string())?;
    Ok(manifest)
}

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// GET `wire::path::MODEL_FILE`: a file of the models folder, when its manifest lists it or the
/// motion database it names does (a database clip). The manifest revalidates via `ETag`; static
/// models, clips, and skeleton tables are cached.
pub async fn file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let assets = host.assets_directory().to_owned();
    let listed = tokio::task::spawn_blocking(move || {
        read_manifest(&assets).map(|manifest| {
            let listed = model_files(&manifest).contains(&file.as_str())
                || crate::motions::is_motion_clip(&assets, &manifest, &file);
            let index = manifest.motions.as_ref().is_some_and(|m| m.index == file);
            (manifest.characters.len(), file, listed, index)
        })
    })
    .await;
    let (characters, file, listed, index) = match listed {
        Ok(Ok(read)) => read,
        Ok(Err(error)) => {
            record(format!("BATTLE models manifest_unreadable error={error}"));
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if !listed {
        record(format!(
            "BATTLE models file_refused file={}",
            sanitize_log_token(&file)
        ));
        return StatusCode::NOT_FOUND.into_response();
    }
    if file == MODELS_MANIFEST_FILE {
        record(format!(
            "BATTLE models manifest served characters={characters}"
        ));
    }
    let policy = if file == MODELS_MANIFEST_FILE || index {
        CachePolicy::Revalidate
    } else {
        CachePolicy::StaticAsset
    };
    let root = host.assets_directory().join(MODELS_DIRECTORY);
    let path: PathBuf = root.join(&file);
    send_file_cached(root, path, &file, policy, &headers).await
}

/// How the page times the modelled figures, read once per battle from the models manifest, its
/// clips, each character's rigged model and the sprites' art lookup. Its sums come from the
/// same functions the page paces and plays them by (`df_battlefield::animator::move_pace` and
/// `action_ms`), so the host and the page agree on how long a walk or a cast lasts.
pub struct ModelTiming {
    manifest: ModelManifest,
    clips: BTreeMap<String, StandardClip>,
    /// Each character's hips' height on the battlefield, in metres; a character whose model
    /// cannot be read has none (the page draws it as its sprite).
    hip_heights: BTreeMap<String, f32>,
    sprites: SpriteManifest,
}

/// The longest acting out of a tick's events by one modelled figure.
#[derive(Debug, Clone, PartialEq)]
pub struct Acting {
    /// The combatant.
    pub who: String,
    /// How many squares it walked.
    pub squares: usize,
    /// How long its walks and actions play on the page, one after another.
    pub ms: u32,
}

/// Default share of total standing height where humanoid hips sit when a custom model URL is
/// configured without an entry in `CustomModelStore`.
const FALLBACK_HIP_HEIGHT_SHARE: f32 = 0.54;

/// Context for timing custom hero models and per-combatant animation profiles.
pub struct TimingContext<'a> {
    pub level: &'a str,
    pub visuals: &'a BTreeMap<String, CombatantVisual>,
    pub custom_models: Option<&'a CustomModelStore>,
}

impl ModelTiming {
    /// Reads the timing from `assets_directory`; a character whose model cannot be read is
    /// logged and left out.
    pub fn read(assets_directory: &FilePath) -> Result<Self, String> {
        let manifest = read_manifest(assets_directory)?;
        let folder = assets_directory.join(MODELS_DIRECTORY);
        let read = |file: &str| {
            let path = folder.join(file);
            std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
        };
        let conventions = Conventions::from_json(&read(&manifest.skeletons)?)
            .map_err(|error| error.to_string())?;
        let mut clips = BTreeMap::new();
        for (id, entry) in &manifest.clips {
            let clip = StandardClip::from_json(&read(&entry.file)?)
                .map_err(|error| format!("{id}: {error}"))?;
            clips.insert(id.clone(), clip);
        }
        let mut hip_heights = BTreeMap::new();
        for (id, entry) in &manifest.characters {
            let hip_height = read(&entry.model).and_then(|glb| {
                let model = RiggedModel::from_glb(&glb).map_err(|error| error.to_string())?;
                let convention = conventions
                    .get(&entry.convention)
                    .map_err(|error| error.to_string())?;
                let profile =
                    RigProfile::new(&model.rig, convention).map_err(|error| error.to_string())?;
                let height_m = entry.height_m().ok_or_else(|| {
                    format!(
                        "no height for species {}",
                        entry.species.as_deref().unwrap_or("<size>")
                    )
                })?;
                Ok(hip_height_m(&profile, &footing(&model, &profile), height_m))
            });
            match hip_height {
                Ok(hip_height) => {
                    hip_heights.insert(id.clone(), hip_height);
                }
                Err(error) => record(format!(
                    "BATTLE models model_unreadable character={id} error={error}"
                )),
            }
        }
        let sprites = crate::vfx::read_manifest(assets_directory)?.sprites;
        Ok(Self {
            manifest,
            clips,
            hip_heights,
            sprites,
        })
    }

    /// The hips' height and manifest character id of `combatant`'s built-in model, if drawn as one.
    fn built_in_character(&self, combatant: &CombatantView) -> Option<(&str, f32)> {
        let art = df_battlefield::models::battle_art(
            &combatant.id,
            &combatant.kind,
            self.sprites
                .art_for(&combatant.id, &combatant.kind, combatant.size),
        )?;
        let character = self.manifest.character_for_art(art)?;
        Some((character, *self.hip_heights.get(character)?))
    }

    /// Resolves `(hip_height_m, AnimProfile)` for a combatant that is drawn as a 3D model
    /// (custom Mixamo `.glb` or built-in character). Returns `None` for sprites/standees.
    fn modelled_combatant(
        &self,
        combatant: &CombatantView,
        context: Option<&TimingContext<'_>>,
    ) -> Option<(f32, AnimProfile)> {
        let visual = context.and_then(|ctx| ctx.visuals.get(&combatant.id));
        let mut profile = AnimProfile::from_combatant(&combatant.kind, visual);
        let has_custom_model_url = visual.and_then(|v| v.model_url.as_deref()).is_some();
        let has_stored_custom = context
            .and_then(|ctx| ctx.custom_models)
            .is_some_and(|store| store.has(context.map_or("", |c| c.level), &combatant.id));
        if has_custom_model_url || has_stored_custom {
            let hip_height = context
                .and_then(|ctx| {
                    ctx.custom_models?.hip_height_m(
                        ctx.level,
                        &combatant.id,
                        profile.species_id.as_deref(),
                        combatant.size,
                    )
                })
                .unwrap_or_else(|| {
                    let height_m = profile
                        .species_id
                        .as_deref()
                        .and_then(|species| heights().species_m(species, combatant.size))
                        .unwrap_or_else(|| heights().size_m(combatant.size));
                    height_m * FALLBACK_HIP_HEIGHT_SHARE
                });
            return Some((hip_height, profile));
        }
        let has_custom_2d =
            visual.is_some_and(|v| v.standee_url.is_some() || v.portrait_url.is_some());
        if has_custom_2d {
            return None;
        }
        if (combatant.kind == "fighter_longbow" || combatant.id == "hero_archer")
            && profile.anim_style.is_none()
        {
            profile.anim_style = Some("archer".into());
        }
        let (character, hip_height) = self.built_in_character(combatant)?;
        if profile.species_id.is_none()
            && let Some(species) = self
                .manifest
                .characters
                .get(character)
                .and_then(|entry| entry.species.as_deref())
        {
            profile = profile.with_species_fallback(species);
        }
        Some((hip_height, profile))
    }

    /// The longest acting out of `snapshot`'s events after `after_seq` by one modelled figure:
    /// each of its moves at its pace and each action it acts (a cast, a strike), one after
    /// another as the page plays them; `None` when no modelled figure moves or acts.
    pub fn acting(&self, snapshot: &BattleSnapshot, after_seq: u64) -> Option<Acting> {
        self.acting_with_context(snapshot, after_seq, None)
    }

    /// Like [`Self::acting`], using custom hero `.glb` hip heights and per-combatant animation
    /// profiles from `context` when present.
    pub fn acting_with_context(
        &self,
        snapshot: &BattleSnapshot,
        after_seq: u64,
        context: Option<&TimingContext<'_>>,
    ) -> Option<Acting> {
        let modelled: BTreeMap<String, (f32, AnimProfile)> = snapshot
            .combatants
            .iter()
            .filter_map(|combatant| combatant_view(combatant).ok())
            .filter_map(|view| {
                let info = self.modelled_combatant(&view, context)?;
                Some((view.id, info))
            })
            .collect();
        let shown: Vec<&FeedEvent> = snapshot
            .feed
            .iter()
            .filter(|event| !HIDDEN_EVENTS.contains(&event.name.as_str()))
            .collect();
        let mut acted: BTreeMap<String, (usize, f64)> = BTreeMap::new();
        for (index, event) in shown.iter().enumerate() {
            if event.seq <= after_seq {
                continue;
            }
            // The facts of the event `feed_acts` and the walk read, as the page's line has them.
            let line = FeedLine {
                seq: event.seq,
                kind: event.name.clone(),
                text: String::new(),
                actor: actor_of(&event.payload),
                target: target_of(&event.payload),
                path: path_of(&event.payload),
                shots: Vec::new(),
                area: None,
                cue: cue_of(&event.name, &event.payload, &shown[index + 1..]),
                // The page fits a cued motion to the act's own time, so the cues change no sum.
                motions: Vec::new(),
            };
            if let Some(actor) = &line.actor
                && !line.path.is_empty()
                && let Some((hip_height, profile)) = modelled.get(actor)
                && let Some(pace) = move_pace_for(
                    &self.manifest,
                    &self.clips,
                    profile,
                    *hip_height,
                    line.path.len(),
                    SQUARE_M,
                )
            {
                let (squares, ms) = acted.entry(actor.clone()).or_default();
                *squares += line.path.len();
                // A diagonal covers more ground even if it costs the
                // same movement points. Match Walk::travel_on_grid.
                let start = event.payload.get("from").and_then(|from| {
                    Some([
                        u16::try_from(from.get("col")?.as_u64()?).ok()?,
                        u16::try_from(from.get("row")?.as_u64()?).ok()?,
                    ])
                });
                let mut previous = start;
                let mut units = 0.;
                for &at in &line.path {
                    units += previous.map_or(1., |[x, z]| {
                        f64::from(x.abs_diff(at[0])).hypot(f64::from(z.abs_diff(at[1])))
                    });
                    previous = Some(at);
                }
                let mut timed = pace;
                timed.step_ms *=
                    (units / line.path.len() as f64).clamp(1., std::f64::consts::SQRT_2);
                *ms += timed.walk_ms(line.path.len());
            }
            for act in feed_acts(&line) {
                if act.role == Role::Actor
                    && let Some((_, profile)) = modelled.get(&act.id)
                    && let Some(action_ms) =
                        action_ms_for(&self.manifest, &self.clips, profile, act.state, line.seq)
                {
                    acted.entry(act.id).or_default().1 += action_ms;
                }
            }
        }
        acted
            .into_iter()
            .max_by(|(_, (_, one)), (_, (_, other))| one.total_cmp(other))
            .map(|(who, (squares, ms))| Acting {
                who,
                squares,
                ms: ms.ceil() as u32,
            })
    }
}

/// The paced ticks' wait for the modelled figures: a figure drawn as its model walks at its
/// clip's pace and plays its cast in full, which can outlast a tick, so the next paced tick
/// waits for the longest acting out of the last tick's events ([`ModelTiming::acting`]) and no
/// turn starts while a figure still walks or casts. Sprites keep the ticks' own pace.
#[derive(Debug, Default)]
pub struct MoveHold {
    clock: HoldClock,
    /// The newest event already counted.
    seen_seq: u64,
}

impl MoveHold {
    /// Holds for the acting out of `snapshot`'s events not counted before, from `now`; returns
    /// it when there was any.
    pub fn note(
        &mut self,
        timing: &ModelTiming,
        snapshot: &BattleSnapshot,
        now: Instant,
    ) -> Option<Acting> {
        self.note_with_dice_hold(timing, snapshot, 0, now)
    }

    /// Like [`Self::note`], suppressing redundant stationary (`squares == 0`) move holds when
    /// this tick already started a `dice_hold_ms > 0` dice hold covering the attack animation.
    pub fn note_with_dice_hold(
        &mut self,
        timing: &ModelTiming,
        snapshot: &BattleSnapshot,
        dice_hold_ms: u32,
        now: Instant,
    ) -> Option<Acting> {
        self.note_with_context(timing, snapshot, None, dice_hold_ms, now)
    }

    /// Like [`Self::note_with_dice_hold`], resolving custom hero `.glb` models and per-combatant
    /// animation profiles from `context`.
    pub fn note_with_context(
        &mut self,
        timing: &ModelTiming,
        snapshot: &BattleSnapshot,
        context: Option<&TimingContext<'_>>,
        dice_hold_ms: u32,
        now: Instant,
    ) -> Option<Acting> {
        let newest = snapshot.feed.iter().map(|event| event.seq).max()?;
        if newest < self.seen_seq {
            // The battle began again: its sequence numbers start over.
            self.seen_seq = 0;
        }
        let seen = self.seen_seq;
        self.seen_seq = newest;
        let acting = timing
            .acting_with_context(snapshot, seen, context)
            .filter(|acting| acting.ms > 0)?;
        if acting.squares == 0 && dice_hold_ms > 0 {
            return None;
        }
        self.clock.extend(acting.ms, now);
        Some(acting)
    }

    /// Whether the figures still act at `now`; the poll that finds them done says so once.
    pub fn poll(&mut self, now: Instant) -> DicePoll {
        self.clock.poll(now)
    }

    /// Forgets the hold and the events counted (the battle began again or was moved).
    pub fn clear(&mut self) {
        self.clear_to(0);
    }

    /// Stops the hold while the battle is paused (`HoldClock::freeze`).
    pub fn freeze(&mut self, now: Instant) {
        self.clock.freeze(now);
    }

    /// Starts the hold again at `now` (`HoldClock::thaw`).
    pub fn thaw(&mut self, now: Instant) -> std::time::Duration {
        self.clock.thaw(now)
    }

    /// Forgets the hold and counts every event up to `seq` as seen: the battle was moved (a
    /// replay seek) to a point whose feed ends at `seq`, and only what plays from there holds.
    pub fn clear_to(&mut self, seq: u64) {
        *self = Self {
            clock: self.clock.emptied(),
            seen_seq: seq,
        };
    }
}
