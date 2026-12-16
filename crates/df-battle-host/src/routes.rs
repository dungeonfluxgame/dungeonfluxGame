//! The battle host's routes (`df_battlefield::wire::path`, `df_battle_hand::wire::path`) and the
//! state they read: [`play_router`] is what a table mounts (the pages, the battle's views and the
//! phones' requests), [`dev_router`] the development controls it does not mount (reset, step,
//! pause, seek, resume and loading a replay). [`BattleHost`] is also what the table calls to
//! start, read and stop a battle (planning/battle-integration.md).
mod assets;
mod battle;
mod control;
mod gauntlet;
mod helpers;
mod host;
mod lifecycle;
mod timeline;
mod views;

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::middleware;
use axum::routing::{get, post};

use df_battle_hand::wire::path as hand_path;
use df_battlefield::finisher::path as finisher_path;
use df_battlefield::timeline as battlefield_timeline;
use df_battlefield::wire::path;

use crate::audio;
use crate::environments;
use crate::finisher;
use crate::hand;
use crate::models;
use crate::vfx;
use crate::weapons;

pub use self::battle::ResetBody;
pub use self::host::{
    BattleHeroStatesView, BattleHost, BattleHostError, BattleOutcome, BattleSettings,
};

pub(crate) use self::assets::{CachePolicy, send_file_cached};
pub(crate) use self::helpers::sanitize_log_token;
pub(crate) use self::host::GrpcTunnelPermit;
pub(crate) use self::views::{BattleViewLogSummary, WatchJsonError};

#[cfg(test)]
pub(crate) use self::assets::{SendError, read_bounded_within};
#[cfg(test)]
pub(crate) use self::helpers::{
    BATTLE_CSP, BATTLE_CSP_LOCAL_HTTP, battle_csp_for_request, validate_mutating_request_headers,
};

fn apply_route_layers(router: Router<Arc<BattleHost>>, host: Arc<BattleHost>) -> Router {
    router
        .layer(DefaultBodyLimit::max(
            helpers::BATTLE_ROUTE_BODY_LIMIT_BYTES,
        ))
        .layer(middleware::from_fn(helpers::csrf_guard))
        .layer(middleware::from_fn(helpers::security_headers))
        .with_state(host)
}

/// The routes a table mounts: the TV page and its package, the levels and their files, the
/// battle's state, a square's inspection, the effects library and its timing log, the timeline
/// view, and the phone page with its view, claim, release and act requests (each checked against
/// the host's [`crate::hand::seats::HeroSeats`]).
pub fn play_router(host: Arc<BattleHost>) -> Router {
    apply_route_layers(
        Router::new()
            .route(path::PAGE, get(assets::page))
            .route(path::CREATOR_PAGE, get(assets::creator_page))
            .route(path::CREATOR_STAGE, get(assets::creator_stage))
            .route(path::PACKAGE_FILE, get(assets::package_file))
            .route(path::LEVELS, get(assets::levels))
            .route(path::LEVEL_FILE, get(assets::level_file))
            .route(path::STATE, get(battle::battle_state))
            .route("/battle/launch/{level}", post(battle::host_launch))
            .route(
                "/battle/hero-states/{level}",
                get(battle::battle_hero_states),
            )
            .route(path::INSPECT, get(battle::inspect))
            .route(path::VFX_FILE, get(vfx::file))
            .route(path::MODEL_FILE, get(models::file))
            .route(path::WEAPON_FILE, get(weapons::file))
            .route(path::ENVIRONMENT_FILE, get(environments::file))
            .route(path::CLOTH_FILE, get(crate::cloth::file))
            .route(
                path::STANDEE,
                get(crate::standee::get_standee)
                    .post(crate::standee::upload_standee)
                    .layer(DefaultBodyLimit::max(
                        crate::standee::MAXIMUM_STANDEE_SOURCE_BYTES,
                    )),
            )
            .route(
                path::CUSTOM_MODEL,
                get(crate::custom_model::get_model)
                    .post(crate::custom_model::upload_model)
                    .layer(DefaultBodyLimit::max(
                        crate::custom_model::MAXIMUM_CUSTOM_MODEL_BYTES,
                    )),
            )
            .route(path::VFX_LOG, post(vfx::log))
            .route(path::AUDIO_FILE, get(audio::file))
            .route(path::AUDIO_LOG, post(audio::log))
            .route(path::MUSIC_FILE, get(crate::tempo::music_file))
            .route(path::NARRATION_FILE, get(crate::narration::clip_file))
            .route(
                battlefield_timeline::path::TIMELINE,
                get(timeline::timeline_view),
            )
            .route(hand_path::PAGE, get(hand::routes::page))
            .route(hand_path::VIEW, get(hand::routes::view))
            .route(hand_path::CLAIM, post(hand::routes::claim))
            .route(hand_path::RELEASE, post(hand::routes::release))
            .route(hand_path::ACT, post(hand::routes::act))
            .route(hand_path::ROLL, post(hand::routes::roll))
            .route(finisher_path::LIST, get(finisher::routes::list))
            .route(finisher_path::CLIP, get(finisher::routes::clip))
            .route(finisher_path::LOG, post(finisher::routes::log))
            .route(finisher::routes::SPEND_PATH, get(finisher::routes::spend))
            .route(
                finisher::routes::POOL_PATH,
                post(finisher::routes::update_pool),
            )
            .route("/battle/gauntlet/{level}", get(gauntlet::gauntlet_status))
            .route(hand_path::NEXT_WAVE, post(gauntlet::gauntlet_play_next))
            .route(crate::grpc::GRPC_PATH, get(crate::grpc::ws_upgrade))
            .route(
                "/healthz",
                get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
            )
            .route(
                "/readyz",
                get(|State(host): State<Arc<BattleHost>>| async move {
                    axum::Json(serde_json::json!({
                        "status": "ready",
                        "levels": host.catalog().levels().len(),
                    }))
                }),
            ),
        host,
    )
}

/// The development controls a table does not mount: restart, one turn, pause, the replay list,
/// seeking, resuming, loading a saved replay, and the MCP control endpoint.
pub fn dev_router(host: Arc<BattleHost>) -> Router {
    apply_route_layers(
        Router::new()
            .route(crate::mcp::MCP_PATH, post(crate::mcp::handle_mcp))
            .route(path::RESET, post(control::dev_reset))
            .route(
                "/dev/battle/config",
                get(control::dev_config_get).post(control::dev_config_set),
            )
            .route(
                "/dev/battle/combatant/add",
                post(control::dev_combatant_add),
            )
            .route(
                "/dev/battle/combatant/remove",
                post(control::dev_combatant_remove),
            )
            .route(
                "/dev/battle/hero-states/{level}",
                get(control::dev_battle_hero_states),
            )
            .route(path::STEP, post(control::dev_step))
            .route(path::PAUSE, post(control::dev_pause))
            .route(path::AUDIO_MIX, post(audio::save_mix))
            .route(
                battlefield_timeline::path::SEEK,
                post(timeline::timeline_seek),
            )
            .route(
                battlefield_timeline::path::RESUME,
                post(timeline::timeline_resume),
            )
            .route(battlefield_timeline::path::REPLAYS, get(timeline::replays))
            .route(
                battlefield_timeline::path::LOAD,
                post(timeline::replay_load),
            )
            .route(
                "/dev/battle/gauntlet/{level}/start",
                post(gauntlet::gauntlet_start),
            )
            .route(
                "/dev/battle/gauntlet/{level}/next",
                post(gauntlet::gauntlet_next),
            )
            .route(
                finisher_path::DEV,
                get(finisher::routes::dev_view).post(finisher::routes::ask),
            ),
        host,
    )
}
