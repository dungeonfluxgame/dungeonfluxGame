//! The battle's motion database on the host (planning/battle-lua.md, "Motion cues"): the
//! database named by `motions.index`, loaded once per revision and exposed to scripts
//! as `host.motion`; the weapons data that says which weapon class a combatant fights
//! with; the motion cues of a snapshot's feed as the page's lines carry them; and which files
//! of the models folder are the database's clips, so the models route serves them.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use serde_json::Value;

use df_battle_script::{BattleMotions, FeedEvent, MotionCue, WeaponClasses, motion_cues};
use df_battlefield::models::ModelManifest;
use df_battlefield::weapons::srd_weapon_spec;
use df_battlefield::wire::MotionCueView;
use df_rig::WeaponClass;

use crate::feed::HIDDEN_EVENTS;
use crate::models::{MODELS_DIRECTORY, read_manifest};
use crate::routes::sanitize_log_token;
use crate::view::loadout_of;

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// The weapon class of each combatant, from the SRD weapon table and the loadout the page
/// draws: the weapon in its main hand, else its ranged weapon, else its spellcasting focus.
#[derive(Debug, Clone, Copy, Default)]
pub struct SrdWeaponClasses;

impl WeaponClasses for SrdWeaponClasses {
    fn equipped(&self, stats: &Value) -> Option<WeaponClass> {
        let loadout = loadout_of(stats)?;
        [loadout.main_hand, loadout.ranged, loadout.focus]
            .into_iter()
            .flatten()
            .find_map(|weapon_id| self.of_weapon(&weapon_id))
    }

    fn of_weapon(&self, weapon_id: &str) -> Option<WeaponClass> {
        srd_weapon_spec(weapon_id).map(|spec| spec.class)
    }
}

/// A loaded database and the files of the models folder its index names.
struct Loaded {
    motions: BattleMotions,
    files: BTreeSet<String>,
    revision: (u64, std::time::SystemTime),
}

/// New battles and clip requests see an atomically published index without a
/// server restart. Running battles retain their own Arc and take numbering.
/// Publish clip files first, then replace the index, including for clip edits.
fn loaded(index: &Path) -> Result<Arc<Loaded>, String> {
    static LOADED: OnceLock<Mutex<BTreeMap<PathBuf, Arc<Loaded>>>> = OnceLock::new();
    let mut databases = LOADED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let meta = index.metadata().map_err(|error| error.to_string())?;
    let revision = (
        meta.len(),
        meta.modified().map_err(|error| error.to_string())?,
    );
    if let Some(found) = databases.get(index)
        && found.revision == revision
    {
        return Ok(Arc::clone(found));
    }
    let started = Instant::now();
    let motions = BattleMotions::load(index, Arc::new(SrdWeaponClasses))
        .map_err(|error| error.to_string())?;
    let files: BTreeSet<String> = motions.clip_files().map(str::to_owned).collect();
    record(format!(
        "BATTLE motions database_loaded files={} ms={}",
        files.len(),
        started.elapsed().as_millis()
    ));
    let found = Arc::new(Loaded {
        motions,
        files,
        revision,
    });
    databases.insert(index.to_path_buf(), Arc::clone(&found));
    Ok(found)
}

/// The index file of the motion database `assets_directory`'s models manifest names, if any.
fn index_path(assets_directory: &Path) -> Result<Option<PathBuf>, String> {
    let manifest = read_manifest(assets_directory)?;
    Ok(manifest
        .motions
        .map(|motions| assets_directory.join(MODELS_DIRECTORY).join(motions.index)))
}

/// What a battle's `host.motion` answers from: the motion database `assets_directory`'s models
/// manifest names, with the SRD weapons data. `None` when the manifest names none, or it cannot
/// be loaded (logged): the battle then runs without motion cues and the page plays its clips.
pub fn battle_motions(assets_directory: &Path) -> Option<BattleMotions> {
    let index = match index_path(assets_directory) {
        Ok(index) => index?,
        Err(error) => {
            record(format!(
                "BATTLE motions database_unreadable error={}",
                sanitize_log_token(&error)
            ));
            return None;
        }
    };
    match loaded(&index) {
        Ok(loaded) => Some(loaded.motions.clone()),
        Err(error) => {
            record(format!(
                "BATTLE motions database_unreadable error={}",
                sanitize_log_token(&error)
            ));
            None
        }
    }
}

/// Whether `file` of the models folder is a clip of the motion database `manifest` names.
pub fn is_motion_clip(assets_directory: &Path, manifest: &ModelManifest, file: &str) -> bool {
    let Some(motions) = &manifest.motions else {
        return false;
    };
    let index = assets_directory.join(MODELS_DIRECTORY).join(&motions.index);
    loaded(&index).is_ok_and(|loaded| loaded.files.contains(file))
}

fn cue_view(cue: MotionCue) -> MotionCueView {
    MotionCueView {
        id: cue.id,
        actor: cue.actor,
        motion: cue.motion,
        weapon_class: cue.weapon_class.map(|class| class.key().to_owned()),
        clip: cue.clip,
        variation: cue.variation,
        looped: cue.looped,
        stop: cue.stop,
        delay_ms: cue.delay_ms,
        duration_ms: cue.duration_ms,
        release_ms: cue.release_ms,
        target: cue.target,
    }
}

/// The motion cues of `feed` by the seq of the line that shows them: an event's own cues, and
/// those of each event the feed leaves out ([`HIDDEN_EVENTS`]) after it, on the line before.
pub fn cues_by_line(feed: &[FeedEvent]) -> BTreeMap<u64, Vec<MotionCueView>> {
    let mut by_line: BTreeMap<u64, Vec<MotionCueView>> = BTreeMap::new();
    let mut line = None;
    for event in feed {
        if !HIDDEN_EVENTS.contains(&event.name.as_str()) {
            line = Some(event.seq);
        }
        let cues = motion_cues(&event.payload);
        if let Some(seq) = line
            && !cues.is_empty()
        {
            by_line
                .entry(seq)
                .or_default()
                .extend(cues.into_iter().map(cue_view));
        }
    }
    by_line
}
