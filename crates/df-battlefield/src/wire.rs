//! What the battle dev host sends the battlefield page, and the addresses it answers.

mod audio_log;
mod battle;
mod level;
mod routes;
mod scene;

pub use audio_log::{
    AudioLogEntry, AudioLogReport, AudioMix, AudioVerb, MusicCueView, MusicPhase, MusicView,
    NarrationView, StingerView, VfxLogEntry, VfxLogReport, VfxPhase,
};
pub use battle::{
    AreaView, BattleView, CombatantView, CombatantVisual, CoverView, CreatureSize, CueKind,
    CueView, DataFailureView, DevReply, FeedLine, GauntletHudView, InspectView, MotionCueView,
    ReloadView, ShotView, Side, WeaponLoadout,
};
pub use level::{
    CreatorStageEntry, CreatorStageList, DRAPE_POINTS, GridSource, GridView, LevelEntry,
    LevelFormat, LevelList, VIS_EXPLORED, VIS_UNEXPLORED, VIS_VISIBLE, VisibilityView,
};
pub use routes::{
    AUDIO_MANIFEST_FILE, CLOTH_MANIFEST_FILE, CLOTH_WEIGHTS_FILE, ENVIRONMENT_MANIFEST_FILE,
    MODELS_MANIFEST_FILE, VFX_MANIFEST_FILE, WEAPON_MANIFEST_FILE, audio_file_address,
    audio_log_address, audio_mix_address, cloth_file_address, custom_model_address, dev_address,
    environment_file_address, inspect_address, level_file_address, model_file_address,
    music_address, narration_address, path, standee_address, state_address, vfx_file_address,
    vfx_log_address, weapon_file_address,
};
pub use scene::{
    CutawaySettings, FollowSettings, FootstepSettings, GradeSettings, PatinaSettings, SceneView,
    TiltShiftSettings, Tonemap,
};
