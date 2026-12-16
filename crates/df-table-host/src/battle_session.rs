//! Live Tabletop -> 3D Battle -> Tabletop session bridge.
//!
//! Launches a preset encounter on the running `df-battle` host (`DF_BATTLE_URL`, defaulting to
//! `http://127.0.0.1:7892`), overlays the 3D Gaussian-splat WebGPU battlefield on the shared TV
//! (`SceneChange::ActiveBattle`) and `df-battle-hand` on every seated player's phone
//! (`SeatView::active_battle`), polls the battle until `phase == "ended"`, records the outcome
//! back into `persona/story.json`, and tears down the overlays so tabletop play resumes seamlessly.

mod aftermath;
mod encounter;
mod http;
mod launch;
mod lifecycle;
mod sync;
#[cfg(test)]
mod tests;
pub mod view_control;
mod visuals;

pub use aftermath::finish_battle;
pub use encounter::{
    EncounterAllySpec, EncounterEnemySpec, EncounterLighting, EncounterSpec, EncounterSurprise,
    SettingArchetype, allowed_srd_monsters_for_party_level, fallback_encounter_from_atlas,
    validate_encounter_spec,
};
pub(crate) use http::parse_http_host_port;
pub use launch::{launch_battle, launch_quick_battle, resolve_quick_battle_request};
pub use lifecycle::{
    BattleSession, BattleSessionError, BattleStatusReply, BattleSummary, HeroBattleHp,
    LaunchBattleRequest, mint_battle_seat_grant, resolve_battle_url, routes,
    verify_battle_seat_grant,
};
pub use visuals::{CombatantVisualPayload, WeaponLoadoutPayload};

/// Default base URL for the local `df-battle` server when `DF_BATTLE_URL` is unset.
pub const DEFAULT_BATTLE_URL: &str = "http://127.0.0.1:7892";
/// Shared HMAC secret env var used to sign per-seat battle grants between `df-table-host` and
/// `df-battle-host` (64-char hex of 32 CSPRNG bytes if unset).
pub const BATTLE_SEAT_SECRET_ENV: &str = "DF_BATTLE_SEAT_SECRET";
/// Header carrying a server-minted HMAC-SHA256 battle seat grant to upstream `df-battle-host`.
pub const BATTLE_SEAT_GRANT_HEADER: &str = "x-dungeonflux-battle-seat-grant";
/// Role marker in the `<hero>` slot authorizing host-only routes (such as gauntlet wave advance)
/// and telemetry routes on `df-battle-host`, never hero hand control.
pub const BATTLE_ROLE_HOST: &str = "*host";
/// Role marker in the `<hero>` slot authorizing TV display routes (telemetry logs, battle reads,
/// and `/battle/grpc` `WatchBattle`) on `df-battle-host`, never host routes or hero hand control.
pub const BATTLE_ROLE_DISPLAY: &str = "*display";
/// Role marker in the `<hero>` slot authorizing seated phones without an active hero mapping on
/// telemetry logs and battle read routes (never `*display` privilege to cancel TV opening holds).
pub const BATTLE_ROLE_SEAT: &str = "*seat";
/// Wildcard level marker permitted only for role grants (`*host`, `*display`, `*seat`) when no
/// specific battle level is active; player hero grants must always bind an exact level id.
pub const BATTLE_LEVEL_WILDCARD: &str = "*";
/// Route to launch a 3D tactical battle from the tabletop.
pub const BATTLE_LAUNCH_PATH: &str = "/dev/battle/launch";
/// Route to inspect the active or most recently completed battle.
pub const BATTLE_STATUS_PATH: &str = "/dev/battle/status";
/// Route to manually close/abort an active battle overlay and return to the tabletop.
pub const BATTLE_FINISH_PATH: &str = "/dev/battle/finish";
/// Default 3D battlefield level id for the Church arena (`"church"`).
pub const CHURCH_LEVEL_ID: &str = "34eb266d";
/// 3D battlefield level id for the Barn arena (`"barn"`).
pub const BARN_LEVEL_ID: &str = "58d333ae";
/// 3D battlefield level id for the Ghost Town / Village Square arena (`"ghost_town"`).
pub const GHOST_TOWN_LEVEL_ID: &str = "fb3b5ed5";
/// Default encounter preset key forwarded to `df-battle-host` when none is supplied.
pub const DEFAULT_BATTLE_PRESET: &str = "bandit_captain";
/// Default banner title for an instant tactical skirmish.
pub const DEFAULT_BATTLE_TITLE: &str = "Tactical Skirmish";
