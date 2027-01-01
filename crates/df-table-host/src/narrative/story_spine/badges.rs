//! TV HUD badge projections (`world_clock_badge`, `world_updating_badge`) via Lua UI CRUD.

use std::collections::BTreeMap;

use df_roleplay_script::{UiBlockKind, UiCustomBlock, UiMountSlot, UiSurface};

use crate::narrative::lua_runtime::UiCrudRequest;
use crate::state::AppState;

use super::clock::WorldClock;

pub(crate) fn set_world_clock_badge(app: &AppState, clock: Option<&WorldClock>) {
    if let Some(clock) = clock {
        let hour_u = clock.hour % 24;
        let minute_u = clock.minute % 60;
        let minute_of_day = f64::from(hour_u) * 60.0 + f64::from(minute_u);
        let clock_deg = format!("{:.2}deg", (minute_of_day / 4.0) - 180.0);
        let hour_deg = f64::from(hour_u % 12) * 30.0 + f64::from(minute_u) * 0.5;
        let min_deg = f64::from(minute_u) * 6.0;
        let clock_hands = format!(
            "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 40 40'%3E\
            %3Cpath d='M20 10.5 L21.4 19.5 L20.8 23 L19.2 23 L18.6 19.5 Z' fill='%23f3d892' stroke='%233b270b' stroke-width='.65' stroke-linejoin='round' transform='rotate({hour_deg:.1} 20 20)'/%3E\
            %3Cpath d='M20 6.2 L20.9 19.5 L20.5 23.5 L19.5 23.5 L19.1 19.5 Z' fill='%23fff0c4' stroke='%233b270b' stroke-width='.55' stroke-linejoin='round' transform='rotate({min_deg:.1} 20 20)'/%3E\
            %3Ccircle cx='20' cy='20' r='2.1' fill='%23f3d892' stroke='%233b270b' stroke-width='.65'/%3E\
            %3Ccircle cx='20' cy='20' r='.85' fill='%235e4116'/%3E\
            %3C/svg%3E\")"
        );
        let meta = format!("\"Day {} · {}\"", clock.day.max(1), clock.period.title());
        let mut styles = BTreeMap::new();
        styles.insert("--df-clock-deg".to_owned(), clock_deg);
        styles.insert(
            "--df-clock-hour-deg".to_owned(),
            format!("{hour_deg:.2}deg"),
        );
        styles.insert("--df-clock-min-deg".to_owned(), format!("{min_deg:.2}deg"));
        styles.insert("--df-clock-hands".to_owned(), clock_hands);
        styles.insert("--df-clock-meta".to_owned(), meta);
        styles.insert(
            "--df-clock-sky".to_owned(),
            clock.period.badge_sky_color().to_owned(),
        );
        styles.insert("--df-clock-sun".to_owned(), "#ffd58a".to_owned());
        styles.insert("--df-clock-moon".to_owned(), "#e6ebf5".to_owned());
        app.narrative()
            .lua_runtime()
            .apply_ui_crud_batch(vec![UiCrudRequest::CreateBlock(UiCustomBlock {
                id: "world_clock_badge".to_owned(),
                surface: UiSurface::Tv,
                slot: UiMountSlot::TvHeading,
                kind: UiBlockKind::Badge,
                label: Some(clock.clock_display()),
                tone: Some(clock.period.key().to_owned()),
                order: 2,
                visible: true,
                styles,
                ..UiCustomBlock::default()
            })]);
    } else {
        app.narrative()
            .lua_runtime()
            .apply_ui_crud_batch(vec![UiCrudRequest::DeleteBlock {
                id: "world_clock_badge".to_owned(),
            }]);
    }
}

pub(crate) fn set_world_updating_badge(app: &AppState, active: bool, detail: Option<&str>) {
    if active {
        let label = match detail {
            Some(name) if !name.trim().is_empty() => format!("Updating the world — {name}…"),
            _ => "Updating the world…".to_owned(),
        };
        app.narrative()
            .lua_runtime()
            .apply_ui_crud_batch(vec![UiCrudRequest::CreateBlock(UiCustomBlock {
                id: "world_updating_badge".to_owned(),
                surface: UiSurface::Tv,
                slot: UiMountSlot::TvHeading,
                kind: UiBlockKind::Badge,
                label: Some(label.clone()),
                tone: Some("gold".to_owned()),
                order: 5,
                visible: true,
                ..UiCustomBlock::default()
            })]);
        app.record_line(format!(
            "NARRATIVE badge_state id=world_updating_badge visible=true label={label:?}"
        ));
    } else {
        app.narrative()
            .lua_runtime()
            .apply_ui_crud_batch(vec![UiCrudRequest::DeleteBlock {
                id: "world_updating_badge".to_owned(),
            }]);
        app.record_line(
            "NARRATIVE badge_state id=world_updating_badge visible=false label=\"\"".to_owned(),
        );
    }
}

/// Shows or clears a single non-spammy TV warning badge whenever the shared session compute pool
/// runs dry (`BL-02`), guarded by [`crate::narrative::NarrativeDirector::swap_pool_empty_badge`].
pub(crate) fn set_pool_empty_badge(app: &AppState, active: bool) {
    if !app.narrative().swap_pool_empty_badge(active) {
        return;
    }
    if active {
        let label = "Session credit empty — add credit on phone".to_owned();
        app.narrative()
            .lua_runtime()
            .apply_ui_crud_batch(vec![UiCrudRequest::CreateBlock(UiCustomBlock {
                id: "session_pool_badge".to_owned(),
                surface: UiSurface::Tv,
                slot: UiMountSlot::TvHeading,
                kind: UiBlockKind::Badge,
                label: Some(label.clone()),
                tone: Some("warn".to_owned()),
                order: 6,
                visible: true,
                ..UiCustomBlock::default()
            })]);
        app.record_line(format!(
            "NARRATIVE badge_state id=session_pool_badge visible=true label={label:?}"
        ));
    } else {
        app.narrative()
            .lua_runtime()
            .apply_ui_crud_batch(vec![UiCrudRequest::DeleteBlock {
                id: "session_pool_badge".to_owned(),
            }]);
        app.record_line(
            "NARRATIVE badge_state id=session_pool_badge visible=false label=\"\"".to_owned(),
        );
    }
}
