//! TV CSS synchronization for storybook stage figures: nameplate toggle, silhouette placeholders,
//! per-figure height/scale and active-speaker z-order, arcane disguise shimmer, and scene lighting
//! filter custom properties.

use std::collections::BTreeMap;
use std::path::Path;

use df_roleplay_script::{UiStyleRule, UiSurface};

use super::types::{StagedFigurePlacement, normalize_scale_pct, storybook_element_id};
use crate::narrative::lua_runtime::{RoleplayLuaRuntime, UiCrudRequest};
use crate::narrative::prewarm::lighting_band_for_location;
use crate::narrative::story_spine::{LocationLightingMode, StorySpineState};

/// Reads `config.show_stage_nameplates` directly from the live [`RoleplayLuaRuntime`] VM
/// (default `false`), falling back to reading `config.lua` only when the VM is inactive, so
/// stage nameplates stay completely OFF unless explicitly enabled via live-editable Lua config.
#[must_use]
pub(crate) fn show_stage_nameplates_enabled(lua_runtime: &RoleplayLuaRuntime) -> bool {
    if let Some(enabled) = lua_runtime.show_stage_nameplates(None) {
        return enabled;
    }
    let status = lua_runtime.status();
    let scripts_dir = status.scripts_dir.trim();
    if scripts_dir.is_empty() {
        return false;
    }
    let config_path = Path::new(scripts_dir).join("config.lua");
    let Ok(contents) = std::fs::read_to_string(&config_path) else {
        return false;
    };
    parse_show_stage_nameplates_lua(&contents)
}

#[must_use]
pub(in crate::narrative) fn parse_show_stage_nameplates_lua(source: &str) -> bool {
    let mut enabled = false;
    for raw_line in source.lines() {
        let code = raw_line.split("--").next().unwrap_or("").trim();
        let Some((lhs, rhs)) = code.split_once('=') else {
            continue;
        };
        let key = lhs.trim();
        if key == "M.show_stage_nameplates" || key == "show_stage_nameplates" {
            let value = rhs.trim().trim_end_matches([',', ';']).trim();
            enabled = value == "true";
        }
    }
    enabled
}

struct StaticTvStyleSpec {
    id: &'static str,
    selector: &'static str,
    declarations: &'static [(&'static str, &'static str)],
}

const FIGURE_STYLE_PREFIXES: &[&str] = &["sb_scale_", "sb_disguise_", "sb_disguise_badge_"];

const NAMEPLATE_CLEARANCE_STYLE: StaticTvStyleSpec = StaticTvStyleSpec {
    id: "sb_nameplate_clearance",
    selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:has(.figure-portrait) .figure-label",
    declarations: &[
        ("top", "auto !important"),
        ("bottom", "-2.6cqw !important"),
        ("z-index", "var(--z-figure-label, 6) !important"),
        ("pointer-events", "none"),
    ],
};

const NAMEPLATE_HIDDEN_STYLE: StaticTvStyleSpec = StaticTvStyleSpec {
    id: "sb_nameplate_visibility",
    selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"] .figure-label",
    declarations: &[("display", "none !important")],
};

const PLACEHOLDER_STYLE_SPECS: &[StaticTvStyleSpec] = &[
    StaticTvStyleSpec {
        id: "sb_placeholder_silhouette",
        selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait))",
        declarations: &[
            ("width", "14% !important"),
            ("height", "42% !important"),
            ("top", "auto !important"),
            ("bottom", "var(--stage-fg-bottom, 7.5%) !important"),
            ("border-radius", "1.1cqw 1.1cqw 0.6cqw 0.6cqw !important"),
            ("border", "1px solid rgba(228, 186, 108, 0.42) !important"),
            (
                "background",
                "linear-gradient(180deg, rgba(16, 22, 38, 0.72) 0%, rgba(10, 14, 26, 0.86) 100%) !important",
            ),
            (
                "box-shadow",
                "0 0.8cqw 2.2cqw rgba(0, 0, 0, 0.62), inset 0 0 1.4cqw rgba(228, 186, 108, 0.14) !important",
            ),
            ("animation", "none !important"),
        ],
    },
    StaticTvStyleSpec {
        id: "sb_placeholder_silhouette_icon",
        selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait))::before",
        declarations: &[
            ("content", "\"\" !important"),
            ("position", "absolute !important"),
            ("left", "50% !important"),
            ("bottom", "10% !important"),
            ("width", "76% !important"),
            ("height", "78% !important"),
            ("transform", "translateX(-50%) !important"),
            ("border-radius", "0 !important"),
            ("filter", "none !important"),
            ("mix-blend-mode", "normal !important"),
            ("animation", "none !important"),
            (
                "background",
                "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 120 180'%3E%3Ccircle cx='60' cy='42' r='22' fill='%23d8c39a' fill-opacity='0.74'/%3E%3Cpath d='M22 168 C22 114 36 82 60 82 C84 82 98 114 98 168 Z' fill='%23d8c39a' fill-opacity='0.64'/%3E%3C/svg%3E\") center bottom / contain no-repeat !important",
            ),
        ],
    },
    StaticTvStyleSpec {
        id: "sb_placeholder_status_badge",
        selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait))::after",
        declarations: &[
            ("content", "\"Art loading…\" !important"),
            ("position", "absolute !important"),
            ("left", "50% !important"),
            ("top", "0.7cqw !important"),
            ("bottom", "auto !important"),
            ("width", "auto !important"),
            ("height", "auto !important"),
            ("padding", "0.18cqw 0.65cqw !important"),
            ("transform", "translateX(-50%) !important"),
            ("border-radius", "999px !important"),
            ("background", "rgba(10, 14, 24, 0.86) !important"),
            ("border", "1px solid rgba(228, 186, 108, 0.38) !important"),
            ("color", "rgba(244, 226, 184, 0.90) !important"),
            (
                "font",
                "600 0.72cqw/1.2 var(--ui-font, sans-serif) !important",
            ),
            ("letter-spacing", "0.05em !important"),
            ("text-transform", "uppercase !important"),
            ("white-space", "nowrap !important"),
            ("filter", "none !important"),
            ("animation", "none !important"),
        ],
    },
];

const PLACEHOLDER_LABEL_STYLE: StaticTvStyleSpec = StaticTvStyleSpec {
    id: "sb_placeholder_label",
    selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait)) .figure-label",
    declarations: &[
        ("display", "block !important"),
        ("top", "auto !important"),
        ("bottom", "-2.6cqw !important"),
        ("left", "50% !important"),
        ("padding", "0.32cqw 1.0cqw !important"),
        ("border-radius", "999px !important"),
        ("border", "1px solid rgba(228, 186, 108, 0.58) !important"),
        (
            "background",
            "linear-gradient(180deg, rgba(12, 18, 34, 0.92), rgba(6, 10, 20, 0.96)) !important",
        ),
        ("color", "#f6eedc !important"),
        (
            "font",
            "600 1.05cqw/1.2 var(--pl-text, Georgia, serif) !important",
        ),
        ("white-space", "nowrap !important"),
        ("z-index", "var(--z-figure-label, 6) !important"),
    ],
};

const DISGUISE_FILTER_DECLARATIONS: &[(&str, &str)] = &[(
    "filter",
    "var(--df-figure-filter, var(--stage-light-filter)) hue-rotate(24deg) saturate(1.18) drop-shadow(0 0 0.75cqw rgba(146, 118, 255, 0.72)) drop-shadow(0 0 1.6cqw rgba(96, 188, 255, 0.42)) !important",
)];

const DISGUISE_BADGE_DECLARATIONS: &[(&str, &str)] = &[
    ("content", "\"✦ Disguised\" !important"),
    ("position", "absolute !important"),
    ("left", "50% !important"),
    ("top", "-2.2cqw !important"),
    ("transform", "translateX(-50%) !important"),
    ("padding", "0.22cqw 0.75cqw !important"),
    ("border-radius", "999px !important"),
    ("border", "1px solid rgba(178, 152, 255, 0.78) !important"),
    (
        "background",
        "linear-gradient(180deg, rgba(38, 24, 76, 0.90), rgba(20, 14, 46, 0.95)) !important",
    ),
    ("color", "#efe8ff !important"),
    (
        "font",
        "600 0.85cqw/1.2 var(--ui-font, sans-serif) !important",
    ),
    ("letter-spacing", "0.05em !important"),
    ("text-transform", "uppercase !important"),
    ("white-space", "nowrap !important"),
    (
        "box-shadow",
        "0 0.3cqw 1.0cqw rgba(0, 0, 0, 0.6), 0 0 0.9cqw rgba(146, 118, 255, 0.55) !important",
    ),
    ("z-index", "var(--z-figure-badge, 7) !important"),
    ("pointer-events", "none !important"),
];

fn push_tv_style(
    ops: &mut Vec<UiCrudRequest>,
    id: impl Into<String>,
    selector: impl Into<String>,
    declarations: &[(&str, &str)],
) {
    ops.push(UiCrudRequest::CreateStyle(UiStyleRule {
        id: id.into(),
        surface: UiSurface::Tv,
        selector: selector.into(),
        declarations: declarations
            .iter()
            .map(|(prop, val)| ((*prop).to_owned(), (*val).to_owned()))
            .collect(),
    }));
}

fn push_static_tv_style(ops: &mut Vec<UiCrudRequest>, spec: &StaticTvStyleSpec) {
    push_tv_style(ops, spec.id, spec.selector, spec.declarations);
}

fn push_delete_tv_styles(ops: &mut Vec<UiCrudRequest>, ids: impl IntoIterator<Item = String>) {
    for id in ids {
        ops.push(UiCrudRequest::DeleteStyle { id });
    }
}

fn push_purge_stale_figure_styles(ops: &mut Vec<UiCrudRequest>, stale_keys: &[String]) {
    for stale_key in stale_keys {
        push_delete_tv_styles(
            ops,
            FIGURE_STYLE_PREFIXES
                .iter()
                .map(|prefix| format!("{prefix}{stale_key}")),
        );
    }
}

fn push_figure_tv_styles(
    ops: &mut Vec<UiCrudRequest>,
    element_id: &str,
    placement: &StagedFigurePlacement,
) {
    let style_id = format!("sb_scale_{element_id}");
    let scale_pct = normalize_scale_pct(placement.scale_pct);
    let is_bg = placement.layer.eq_ignore_ascii_case("background");
    let needs_scale = scale_pct != 100 && !is_bg;
    let needs_speaker_z = placement.speaking && !is_bg;
    if needs_scale || needs_speaker_z {
        let mut declarations = BTreeMap::new();
        if needs_scale {
            let ratio = f32::from(scale_pct) / 100.0;
            declarations.insert(
                "width".to_owned(),
                format!("calc(var(--stage-fg-width) * {ratio:.3}) !important"),
            );
            declarations.insert(
                "height".to_owned(),
                format!("calc(var(--stage-fg-height) * {ratio:.3}) !important"),
            );
            declarations.insert(
                "bottom".to_owned(),
                "var(--stage-fg-bottom) !important".to_owned(),
            );
        }
        if needs_speaker_z {
            declarations.insert(
                "z-index".to_owned(),
                "calc(var(--z-figure-fg) + 2) !important".to_owned(),
            );
        }
        ops.push(UiCrudRequest::CreateStyle(UiStyleRule {
            id: style_id,
            surface: UiSurface::Tv,
            selector: format!(
                ".tv-figures .figure[data-id=\"{element_id}\"]:has(.figure-portrait)"
            ),
            declarations,
        }));
    } else {
        push_delete_tv_styles(ops, [style_id]);
    }

    let disguise_style_id = format!("sb_disguise_{element_id}");
    let disguise_badge_id = format!("sb_disguise_badge_{element_id}");
    if placement.disguised {
        push_tv_style(
            ops,
            disguise_style_id,
            format!(
                ".tv-stage .tv-figures .figure[data-id=\"{element_id}\"]:has(.figure-portrait) .figure-portrait"
            ),
            DISGUISE_FILTER_DECLARATIONS,
        );
        push_tv_style(
            ops,
            disguise_badge_id,
            format!(
                ".tv-stage .tv-figures .figure[data-id=\"{element_id}\"]:has(.figure-portrait)::before"
            ),
            DISGUISE_BADGE_DECLARATIONS,
        );
    } else {
        push_delete_tv_styles(ops, [disguise_style_id, disguise_badge_id]);
    }
}

pub(super) fn sync_stage_tv_styles(
    lua_runtime: &RoleplayLuaRuntime,
    sanitized_figures: &[StagedFigurePlacement],
    despawned_ids: &[String],
    show_nameplates: bool,
) {
    let mut ops = Vec::with_capacity(
        despawned_ids.len() * FIGURE_STYLE_PREFIXES.len() + sanitized_figures.len() * 3 + 8,
    );

    // Purge per-figure TV CSS rules for any departed/stale `sb_*` figures (`V-ART03`) and sync
    // nameplate visibility (`config.show_stage_nameplates`, default OFF) + legible silhouette
    // placeholder rules (`V-ART01`).
    push_purge_stale_figure_styles(&mut ops, despawned_ids);

    // Reserve clean bottom viewport margin (`7.5%`).
    ops.push(UiCrudRequest::SetCssVar {
        name: "--stage-fg-bottom".to_owned(),
        value: "7.5%".to_owned(),
    });
    if show_nameplates {
        push_delete_tv_styles(&mut ops, [NAMEPLATE_HIDDEN_STYLE.id.to_owned()]);
        push_static_tv_style(&mut ops, &NAMEPLATE_CLEARANCE_STYLE);
    } else {
        push_delete_tv_styles(
            &mut ops,
            [
                NAMEPLATE_CLEARANCE_STYLE.id.to_owned(),
                PLACEHOLDER_LABEL_STYLE.id.to_owned(),
            ],
        );
        push_static_tv_style(&mut ops, &NAMEPLATE_HIDDEN_STYLE);
    }

    // Render staged figures awaiting cutout art as a clean, legible character silhouette card
    // with an `"Art loading…"` badge and visible nameplate instead of a bare glowing orb
    // (`V-ART01`).
    for spec in PLACEHOLDER_STYLE_SPECS {
        push_static_tv_style(&mut ops, spec);
    }
    if show_nameplates {
        push_static_tv_style(&mut ops, &PLACEHOLDER_LABEL_STYLE);
    }

    // Sync per-figure height/width scaling, active-speaker z-order (`V-ART04`), and arcane
    // disguise shimmer + badge (`V41`, `V46`) anchored to the shared ground line.
    for placement in sanitized_figures {
        let Some(element_id) = storybook_element_id(&placement.actor_key) else {
            continue;
        };
        push_figure_tv_styles(&mut ops, element_id.as_str(), placement);
    }

    lua_runtime.apply_ui_crud_batch(ops);
}

const DAYLIGHT_LIGHTING_CSS: (&str, &str) = (
    "saturate(0.84) contrast(0.92) brightness(0.94) sepia(0.06) drop-shadow(-0.4cqw 0.2cqw 0.8cqw rgba(4, 8, 16, 0.45))",
    "rgba(216, 228, 244, 0.04)",
);

#[must_use]
fn scene_lighting_css_for_band(band: &str) -> (&'static str, &'static str) {
    match band {
        "dawn" => Some((
            "saturate(0.86) contrast(0.93) brightness(0.92) sepia(0.12) drop-shadow(-0.4cqw 0.2cqw 0.85cqw rgba(16, 12, 24, 0.50))",
            "rgba(248, 174, 126, 0.10)",
        )),
        "morning" => Some((
            "saturate(0.88) contrast(0.93) brightness(0.95) sepia(0.08) drop-shadow(-0.35cqw 0.2cqw 0.8cqw rgba(12, 10, 18, 0.46))",
            "rgba(252, 228, 186, 0.06)",
        )),
        "midday" | "afternoon" | "day" => Some(DAYLIGHT_LIGHTING_CSS),
        "dusk" | "evening" => Some((
            "saturate(0.90) contrast(0.95) brightness(0.86) sepia(0.18) drop-shadow(-0.5cqw 0.25cqw 0.95cqw rgba(18, 8, 12, 0.58))",
            "rgba(228, 118, 68, 0.14)",
        )),
        "night" | "midnight" => Some((
            "saturate(0.74) contrast(0.96) brightness(0.75) hue-rotate(-10deg) drop-shadow(-0.4cqw 0.25cqw 1.0cqw rgba(2, 5, 14, 0.74))",
            "rgba(22, 40, 86, 0.22)",
        )),
        "indoor_fixed" => Some((
            "saturate(0.88) contrast(0.94) brightness(0.90) sepia(0.12) drop-shadow(-0.35cqw 0.2cqw 0.85cqw rgba(12, 8, 6, 0.58))",
            "rgba(216, 148, 72, 0.11)",
        )),
        _ => None,
    }
    .unwrap_or(DAYLIGHT_LIGHTING_CSS)
}

/// Syncs the active scene lighting band into TV CSS custom properties (`--stage-light-filter`,
/// `--stage-light-tint`, `--df-figure-filter`) so cutout figures adopt the scene's lighting mood
/// instead of reading like studio-lit stickers.
pub(super) fn sync_scene_lighting_css(
    lua_runtime: &RoleplayLuaRuntime,
    spine: &StorySpineState,
    location_id: &str,
) {
    let lighting_mode = spine
        .location_plan(location_id)
        .map_or(LocationLightingMode::OutdoorWindowed, |p| p.lighting_mode);
    let raw_band = lighting_band_for_location(lighting_mode, spine.world_clock.timestamp());
    let effective_band = if raw_band == "day" && (7..10).contains(&(spine.world_clock.hour % 24)) {
        "morning"
    } else {
        raw_band
    };
    let (stage_light_filter, stage_light_tint) = scene_lighting_css_for_band(effective_band);
    lua_runtime.apply_ui_crud_batch(vec![
        UiCrudRequest::SetCssVar {
            name: "--stage-light-filter".to_owned(),
            value: stage_light_filter.to_owned(),
        },
        UiCrudRequest::SetCssVar {
            name: "--stage-light-tint".to_owned(),
            value: stage_light_tint.to_owned(),
        },
        UiCrudRequest::SetCssVar {
            name: "--df-figure-filter".to_owned(),
            value: "var(--stage-light-filter)".to_owned(),
        },
    ]);
}

#[cfg(test)]
mod tests {
    use super::{DAYLIGHT_LIGHTING_CSS, scene_lighting_css_for_band};
    use crate::narrative::story_spine::DayPeriod;

    #[test]
    fn evening_and_midnight_never_fall_through_to_daylight() {
        assert_eq!(
            scene_lighting_css_for_band(DayPeriod::Evening.key()),
            scene_lighting_css_for_band(DayPeriod::Dusk.key())
        );
        assert_ne!(
            scene_lighting_css_for_band(DayPeriod::Evening.key()),
            DAYLIGHT_LIGHTING_CSS
        );

        assert_eq!(
            scene_lighting_css_for_band(DayPeriod::Midnight.key()),
            scene_lighting_css_for_band(DayPeriod::Night.key())
        );
        assert_ne!(
            scene_lighting_css_for_band(DayPeriod::Midnight.key()),
            DAYLIGHT_LIGHTING_CSS
        );

        assert_eq!(
            scene_lighting_css_for_band(DayPeriod::Midday.key()),
            DAYLIGHT_LIGHTING_CSS
        );
        assert_eq!(
            scene_lighting_css_for_band(DayPeriod::Afternoon.key()),
            DAYLIGHT_LIGHTING_CSS
        );
        assert_eq!(scene_lighting_css_for_band("day"), DAYLIGHT_LIGHTING_CSS);
        assert_ne!(
            scene_lighting_css_for_band(DayPeriod::Morning.key()),
            DAYLIGHT_LIGHTING_CSS
        );
        assert_ne!(
            scene_lighting_css_for_band(DayPeriod::Dawn.key()),
            DAYLIGHT_LIGHTING_CSS
        );
        assert_ne!(
            scene_lighting_css_for_band("indoor_fixed"),
            DAYLIGHT_LIGHTING_CSS
        );
    }
}
