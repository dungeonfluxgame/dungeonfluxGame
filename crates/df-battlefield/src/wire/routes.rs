/// The routes of the battle dev host. Route patterns use axum's syntax; the page builds addresses
/// with [`level_file_address`] and [`state_address`].
pub mod path {
    /// GET: the battlefield page (`index.html` from the package directory).
    pub const PAGE: &str = "/";
    /// GET: one file of the page's package (its WebAssembly and generated glue).
    pub const PACKAGE_FILE: &str = "/pkg/{file}";
    /// GET: the level list, a [`crate::wire::LevelList`].
    pub const LEVELS: &str = "/battle/levels.json";
    /// GET: one file of a level from the catalog, by level id and the file's path in the level.
    pub const LEVEL_FILE: &str = "/battle/levels/{level}/{*file}";
    /// GET: the fight the host holds on a level, a [`crate::wire::BattleView`]. The first request
    /// for a level starts its battle.
    pub const STATE: &str = "/battle/state/{level}";
    /// GET `?col=<c>&row=<r>`: one square of a level's battle seen from its active combatant, an
    /// [`crate::wire::InspectView`].
    pub const INSPECT: &str = "/battle/inspect/{level}";
    /// POST `?level=<id>`: start that level's battle again from its seed (every running battle
    /// when `level` is not given). Answers a [`crate::wire::DevReply`].
    pub const RESET: &str = "/dev/battle/reset";
    /// POST `?level=<id>`: play one whole turn now (every running battle without `level`).
    pub const STEP: &str = "/dev/battle/step";
    /// POST `?level=<id>`: pause or resume the paced ticks (every running battle without
    /// `level`); `&paused=true|false` sets it, without it the pause toggles.
    pub const PAUSE: &str = "/dev/battle/pause";
    /// GET: one file of the battle's effect library (`assets/battle/vfx/`), by its path there:
    /// the manifest ([`crate::wire::VFX_MANIFEST_FILE`]) and the sprites it names.
    pub const VFX_FILE: &str = "/battle/vfx/{*file}";
    /// POST: the effects the page played on a level, a [`crate::wire::VfxLogReport`]; the host
    /// records each as a `BATTLE vfx` line.
    pub const VFX_LOG: &str = "/battle/vfx-log/{level}";
    /// GET: one music track by id ([`crate::wire::MusicCueView::track`],
    /// [`crate::wire::StingerView::track`]), from the battle music table or the composed pool.
    pub const MUSIC_FILE: &str = "/battle/music/{track}";
    /// GET: one voiced clip of the DM's narration by file name
    /// ([`crate::wire::NarrationView::clip`]), from the host's narration cache.
    pub const NARRATION_FILE: &str = "/battle/narration/{clip}";
    /// GET: one file of the battle's sound library (`assets/battle/audio/`): the manifest
    /// ([`crate::wire::AUDIO_MANIFEST_FILE`]) and the files it lists, by `<source>/<file>`.
    pub const AUDIO_FILE: &str = "/battle/audio/{*file}";
    /// POST: the sounds the page played on a level, an [`crate::wire::AudioLogReport`]; the host
    /// records each as a `BATTLE audio` line.
    pub const AUDIO_LOG: &str = "/battle/audio-log/{level}";
    /// POST (development): a level's sound mix, an [`crate::wire::AudioMix`], written into its
    /// scene manifest as `resources.battle.audio.mix`. Answers 204, or 400/404/409 with why as
    /// text.
    pub const AUDIO_MIX: &str = "/dev/battle/audio-mix/{level}";
    /// GET: one file of the battle's rigged figures (`assets/battle/models/`), by its path there:
    /// the manifest ([`crate::wire::MODELS_MANIFEST_FILE`]) and the convention table, models and
    /// clips it lists.
    pub const MODEL_FILE: &str = "/battle/models/{*file}";
    /// GET: one file of the battle's weapon library (`assets/battle/weapons/`), by its path there:
    /// the manifest ([`crate::wire::WEAPON_MANIFEST_FILE`]) and the normalized `.glb` meshes it
    /// lists.
    pub const WEAPON_FILE: &str = "/battle/weapons/{*file}";
    /// GET: one file of the battle's HDRI skybox library (`assets/battle/environments/`), by its
    /// path there: the manifest ([`crate::wire::ENVIRONMENT_MANIFEST_FILE`]) and the `.hdr`
    /// panoramas it lists.
    pub const ENVIRONMENT_FILE: &str = "/battle/environments/{*file}";
    /// GET/POST: a custom `256x384` RGBA standee cutout for one combatant (`ALPHA-153`).
    pub const STANDEE: &str = "/battle/standee/{level}/{combatant}";
    /// GET/POST: a custom Mixamo-rigged 3D `.glb` model for one combatant (`ALPHA-154`).
    pub const CUSTOM_MODEL: &str = "/battle/model/{level}/{combatant}";
    /// GET: the Character Creator & NeDO Cloth Sim demo page (`creator.html`).
    pub const CREATOR_PAGE: &str = "/creator";
    /// GET: lightweight splat stage list (floor point + look settings) for the Character Creator
    /// without starting any battle gameplay arena.
    pub const CREATOR_STAGE: &str = "/battle/creator/stage.json";
    /// GET: one file of the NeDO cloth assets (`assets/battle/cloth/`): manifest and packed
    /// WebGPU weights (`nedo-2026-12-08.bin`).
    pub const CLOTH_FILE: &str = "/battle/cloth/{*file}";
}

/// The address of dev action `route` (one of [`path::RESET`], [`path::STEP`], [`path::PAUSE`])
/// for `level`.
pub fn dev_address(route: &str, level: &str) -> String {
    format!("{route}?level={level}")
}

/// The address of `file` (a path inside the level, such as `0_0/means_l.webp`) of `level`.
pub fn level_file_address(level: &str, file: &str) -> String {
    format!("/battle/levels/{level}/{file}")
}

/// The address of the fight the host holds on `level`.
pub fn state_address(level: &str) -> String {
    format!("/battle/state/{level}")
}

/// The address of square (`col`, `row`) of `level`'s battle, seen from its active combatant.
pub fn inspect_address(level: &str, col: u16, row: u16) -> String {
    format!("/battle/inspect/{level}?col={col}&row={row}")
}

/// The effect library's manifest, the one file of it the page asks for by name: every recipe,
/// projectile and sprite is found through it by id.
pub const VFX_MANIFEST_FILE: &str = "manifest.json";

/// The rigged figures' manifest (`models::ModelManifest`), the one file of them the page asks for
/// by name: every model, clip and the convention table are found through it.
pub const MODELS_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` (a path inside the models folder, such as `manifest.json`).
pub fn model_file_address(file: &str) -> String {
    format!("/battle/models/{file}")
}

/// The HDRI skybox library's manifest (`assets/battle/environments/manifest.json`).
pub const ENVIRONMENT_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` (a path inside the environments folder, such as `manifest.json` or an
/// `.hdr` skybox).
pub fn environment_file_address(file: &str) -> String {
    format!("/battle/environments/{file}")
}

/// The weapon library's manifest (`weapons::WeaponManifest`), the one file of it the page asks for
/// by name: every starter mesh and SRD 5.2.1 weapon alias is found through it.
pub const WEAPON_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` (a path inside the weapons folder, such as `manifest.json`).
pub fn weapon_file_address(file: &str) -> String {
    format!("/battle/weapons/{file}")
}

/// The NeDO cloth assets manifest (`assets/battle/cloth/manifest.json`).
pub const CLOTH_MANIFEST_FILE: &str = "manifest.json";

/// Default converted NeDO WebGPU weight binary (`assets/battle/cloth/nedo-2026-12-08.bin`).
pub const CLOTH_WEIGHTS_FILE: &str = "nedo-2026-12-08.bin";

/// The address of `file` inside the cloth assets folder (`assets/battle/cloth/`).
pub fn cloth_file_address(file: &str) -> String {
    format!("/battle/cloth/{file}")
}

/// The address of a custom `256x384` RGBA standee PNG for `combatant` on `level`.
pub fn standee_address(level: &str, combatant: &str) -> String {
    format!("/battle/standee/{level}/{combatant}.png")
}

/// The address of a custom Mixamo-rigged 3D `.glb` model for `combatant` on `level`.
pub fn custom_model_address(level: &str, combatant: &str) -> String {
    format!("/battle/model/{level}/{combatant}.glb")
}

/// The address of `file` (a path inside the effect library, such as `manifest.json`).
pub fn vfx_file_address(file: &str) -> String {
    format!("/battle/vfx/{file}")
}

/// The address the page reports `level`'s played effects to.
pub fn vfx_log_address(level: &str) -> String {
    format!("/battle/vfx-log/{level}")
}

/// The address of music track `track`.
pub fn music_address(track: &str) -> String {
    format!("/battle/music/{track}")
}

/// Where the page fetches narration clip `clip` (`path::NARRATION_FILE`).
pub fn narration_address(clip: &str) -> String {
    format!("/battle/narration/{clip}")
}

/// The sound library's manifest, the one file of it the page asks for by name: every sound is
/// found through it by id.
pub const AUDIO_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` of the sound library (`manifest.json`, or a manifest's
/// `<source>/<file>`).
pub fn audio_file_address(file: &str) -> String {
    format!("/battle/audio/{file}")
}

/// The address the page reports `level`'s played sounds to.
pub fn audio_log_address(level: &str) -> String {
    format!("/battle/audio-log/{level}")
}

/// The address the page saves `level`'s sound mix to (development).
pub fn audio_mix_address(level: &str) -> String {
    format!("/dev/battle/audio-mix/{level}")
}
