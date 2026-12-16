-- Live-editable runtime UI CRUD script for DungeonFlux roleplay (TV + Phone).
--
-- Edits saved to this file hot-reload immediately with zero Rust compilation.
-- During `compose_ui(context)`, the `rp_ui` host API exposes full CRUD over:
--   * CSS custom properties:  rp_ui.set_css_var(name, value), rp_ui.get_css_var(name)
--   * CSS style rules:        rp_ui.create_style(tbl), rp_ui.delete_style(id)
--   * Existing DOM overrides: rp_ui.create_override(tbl), rp_ui.get_override(id),
--                             rp_ui.list_overrides(), rp_ui.update_override(id, patch),
--                             rp_ui.delete_override(id),
--                             rp_ui.hide(selector, surface), rp_ui.show(selector, surface),
--                             rp_ui.set_text(selector, text, surface)
--   * Custom UI blocks:       rp_ui.create_block(tbl), rp_ui.get_block(id),
--                             rp_ui.list_blocks(), rp_ui.update_block(id, patch),
--                             rp_ui.delete_block(id)
--   * Selector deletion:      rp_ui.delete_selector(selector), rp_ui.clear_all()
--
-- Surfaces: "tv" | "phone" | "both"
-- Slots:    "header" | "main_top" | "main_bottom" | "footer" | "tv_heading" | "tv_stage" | "overlay"
-- Kinds:    "banner" | "card" | "paragraph" | "button" | "badge" | "divider"
--
-- Canonical CSS Design Token Registry (`assets/playground/theme.css` `:root`):
--   * Z-index scale:  --z-stage-bg (0), --z-figure-bg (1), --z-figure-fg (5), --z-tv-hud (8),
--                     --z-tv-heading (10), --z-tv-roll (15), --z-tv-clock (20), --z-tv-anchors (30),
--                     --z-tv-overlay (40), --z-tv-modal (50)
--   * Depth staging:  --stage-fg-width, --stage-fg-height, --stage-fg-bottom,
--                     --stage-bg-width, --stage-bg-height, --stage-bg-bottom,
--                     --stage-bg-filter, --stage-layer-transition, --df-figure-filter
--   * Palette/motion: --df-brass-hi, --df-brass, --df-brass-lo, --df-obsidian-top,
--                     --df-obsidian-mid, --df-obsidian-bot, --df-ease-out-expo, --df-ease-out-quart

local config = require("config")

local M = {}

--- Compose live UI adjustments for the active surface and roleplay context.
---
--- @param context table `{ surface, screen, location_id, pov_id, active_speaker, hero_name, turn_index }`
function M.compose_ui(context)
    context = context or {}
    local surface = context.surface or "both"

    -- Subtle default theme tokens (extend canonical `:root` tokens in `assets/playground/theme.css`).
    rp_ui.set_css_var("--df-ui-accent", "var(--df-brass)")
    rp_ui.set_css_var("--df-ui-radius", "12px")

    if surface == "tv" then
        rp_ui.set_css_var("--df-tv-stage-vignette", "rgba(8, 10, 16, 0.35)")
        -- Drive the hanging brass 24-hour celestial dial (sun/moon orbit + sky tint + analog hands) from the live clock.
        local clock = type(rp) == "table" and type(rp.clock) == "function" and rp.clock() or nil
        -- Resolve active lighting_band ("dawn" | "morning" | "day" | "dusk" | "night" | "indoor_fixed")
        -- from context first, then live world clock, then config default.
        local band = (type(context.lighting_band) == "string" and context.lighting_band ~= "")
            and context.lighting_band
            or nil
        if band == nil and type(clock) == "table" then
            if type(clock.period) == "string" and clock.period ~= "" then
                band = clock.period
            elseif clock.total_minutes ~= nil then
                local m_band = math.floor(tonumber(clock.total_minutes) or 0) % 1440
                if m_band >= 1260 or m_band < 300 then
                    band = "night"
                elseif m_band >= 1080 then
                    band = "dusk"
                elseif m_band >= 600 then
                    band = "day"
                elseif m_band >= 420 then
                    band = "morning"
                else
                    band = "dawn"
                end
            end
        end
        band = band or config.default_lighting_band or "day"

        -- Scene-adaptive figure lighting filters & atmospheric tints so cutout figures adopt the
        -- scene's lighting mood instead of reading like studio-lit stickers.
        local filters = config.figure_filter_by_lighting_band or {}
        local band_filters = {
            dawn = filters.dawn
                or "saturate(0.86) contrast(0.93) brightness(0.92) sepia(0.12) drop-shadow(-0.4cqw 0.2cqw 0.85cqw rgba(16, 12, 24, 0.50))",
            morning = filters.morning
                or "saturate(0.88) contrast(0.93) brightness(0.95) sepia(0.08) drop-shadow(-0.35cqw 0.2cqw 0.8cqw rgba(12, 10, 18, 0.46))",
            day = filters.day
                or "saturate(0.84) contrast(0.92) brightness(0.94) sepia(0.06) drop-shadow(-0.4cqw 0.2cqw 0.8cqw rgba(4, 8, 16, 0.45))",
            dusk = filters.dusk
                or "saturate(0.90) contrast(0.95) brightness(0.86) sepia(0.18) drop-shadow(-0.5cqw 0.25cqw 0.95cqw rgba(18, 8, 12, 0.58))",
            night = filters.night
                or "saturate(0.74) contrast(0.96) brightness(0.75) hue-rotate(-10deg) drop-shadow(-0.4cqw 0.25cqw 1.0cqw rgba(2, 5, 14, 0.74))",
            indoor_fixed = filters.indoor_fixed
                or "saturate(0.88) contrast(0.94) brightness(0.90) sepia(0.12) drop-shadow(-0.35cqw 0.2cqw 0.85cqw rgba(12, 8, 6, 0.58))",
        }
        local band_tints = {
            dawn = "rgba(248, 174, 126, 0.10)",
            morning = "rgba(252, 228, 186, 0.06)",
            day = "rgba(216, 228, 244, 0.04)",
            dusk = "rgba(228, 118, 68, 0.14)",
            night = "rgba(22, 40, 86, 0.22)",
            indoor_fixed = "rgba(216, 148, 72, 0.11)",
        }
        local figure_filter = band_filters[band] or band_filters.day
        local light_tint = band_tints[band] or band_tints.day
        rp_ui.set_css_var("--stage-light-filter", figure_filter)
        rp_ui.set_css_var("--stage-light-tint", light_tint)
        rp_ui.set_css_var("--df-figure-filter", "var(--stage-light-filter)")

        local weather_key = context.weather or config.active_weather or "clear"
        local weather = (config.weather_presets or {})[weather_key]
        rp_ui.set_css_var("--df-weather-tint", (weather and weather.stage_tint) or light_tint)
        if type(clock) == "table" and clock.total_minutes then
            local m = math.floor(tonumber(clock.total_minutes) or 0) % 1440
            local hour = math.floor(m / 60) % 24
            local minute = m % 60
            local hour_deg = (hour % 12) * 30.0 + minute * 0.5
            local min_deg = minute * 6.0
            rp_ui.set_css_var("--df-clock-deg", string.format("%.2fdeg", m / 4 - 180))
            rp_ui.set_css_var("--df-clock-hour-deg", string.format("%.2fdeg", hour_deg))
            rp_ui.set_css_var("--df-clock-min-deg", string.format("%.2fdeg", min_deg))
            rp_ui.set_css_var(
                "--df-clock-hands",
                string.format(
                    "url(\"data:image/svg+xml,%%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 40 40'%%3E"
                        .. "%%3Cpath d='M20 10.5 L21.4 19.5 L20.8 23 L19.2 23 L18.6 19.5 Z' fill='%%23f3d892' stroke='%%233b270b' stroke-width='.65' stroke-linejoin='round' transform='rotate(%.1f 20 20)'/%%3E"
                        .. "%%3Cpath d='M20 6.2 L20.9 19.5 L20.5 23.5 L19.5 23.5 L19.1 19.5 Z' fill='%%23fff0c4' stroke='%%233b270b' stroke-width='.55' stroke-linejoin='round' transform='rotate(%.1f 20 20)'/%%3E"
                        .. "%%3Ccircle cx='20' cy='20' r='2.1' fill='%%23f3d892' stroke='%%233b270b' stroke-width='.65'/%%3E"
                        .. "%%3Ccircle cx='20' cy='20' r='.85' fill='%%235e4116'/%%3E"
                        .. "%%3C/svg%%3E\")",
                    hour_deg,
                    min_deg
                )
            )
            local skies = {
                dawn = "#a8706a",
                morning = "#7a97bc",
                day = "#5b7fae",
                dusk = "#7a3f3a",
                night = "#141c36",
            }
            rp_ui.set_css_var("--df-clock-sky", skies[band] or skies.day)
            rp_ui.set_css_var("--df-clock-sun", "#ffd58a")
            rp_ui.set_css_var("--df-clock-moon", "#e6ebf5")
        end
        -- Hide the scene progress pill (.kit-progress) by default; the component stays
        -- intact in the UI kit and can be shown again anytime via rp_ui.show(".kit-progress", "tv").
        rp_ui.hide(".kit-progress", "tv")
        -- Never show gameplay clues on the Home (.hm) or Lobby (.lb) screens.
        rp_ui.hide('.tv-stage:has(.hm, .lb) [data-part="tv-clues"]', "tv")
        rp_ui.hide('.tv-stage:has(.hm, .lb) [data-part="tv-shown-clue"]', "tv")

        -- Permanent owner rule: hide ALL floating stage figure name tags (heroes, NPCs, placeholders)
        -- unless explicitly enabled in `config.show_stage_nameplates`.
        if not config.show_stage_nameplates then
            rp_ui.hide('.tv-figures .figure .figure-label', "tv")
            rp_ui.hide('.tv-figures .figure-label', "tv")
        end

        -- Hot-reloadable classic brass horizontal timepiece at top-center (zero dead box space).
        local clk = config.clock_hud or {}
        rp_ui.set_css_var("--df-clock-dial", clk.dial_size or "3.0cqw")
        rp_ui.create_style({
            id = "world_clock_classic_brass",
            surface = "tv",
            selector = '[data-lua-ui-block="world_clock_badge"]',
            declarations = {
                ["position"] = "absolute !important",
                ["top"] = (clk.top_offset or "-1.35cqw") .. " !important",
                ["left"] = "calc(50cqw - 2.4cqw) !important",
                ["transform"] = "translateX(-50%) !important",
                ["display"] = "inline-flex !important",
                ["flex-direction"] = "row !important",
                ["flex-wrap"] = "nowrap !important",
                ["align-items"] = "center !important",
                ["justify-content"] = "center !important",
                ["gap"] = (clk.gap or "0.72cqw") .. " !important",
                ["width"] = "fit-content !important",
                ["min-width"] = "0 !important",
                ["max-width"] = "none !important",
                ["padding"] = (clk.padding or "0.42cqw 1.15cqw 0.42cqw 0.48cqw") .. " !important",
                ["border"] = "1px solid var(--df-brass) !important",
                ["border-top"] = "0 !important",
                ["border-radius"] = "0 0 1.65cqw 1.65cqw !important",
                ["background"] = "radial-gradient(110% 100% at 50% 0%, rgba(243, 216, 146, 0.16), transparent 62%), linear-gradient(180deg, rgba(16, 22, 36, 0.94), rgba(8, 11, 20, 0.96)) !important",
                ["box-shadow"] = "inset 0 -1px 0 rgba(243, 216, 146, 0.45), inset 0 0 0 2px rgba(7, 9, 16, 0.92), 0 0.45cqw 1.4cqw rgba(0, 0, 0, 0.72) !important",
                ["font-size"] = (clk.time_font_size or "1.52cqw") .. " !important",
                ["line-height"] = "1 !important",
                ["letter-spacing"] = "0.06em !important",
                ["white-space"] = "nowrap !important",
            },
        })
        rp_ui.create_style({
            id = "world_clock_classic_meta",
            surface = "tv",
            selector = '[data-lua-ui-block="world_clock_badge"]::after',
            declarations = {
                ["display"] = "inline-flex !important",
                ["align-items"] = "center !important",
                ["padding-left"] = "0.72cqw !important",
                ["border-left"] = "1px solid rgba(195, 154, 76, 0.38) !important",
                ["font-size"] = (clk.meta_font_size or "1.02cqw") .. " !important",
                ["line-height"] = "1 !important",
                ["letter-spacing"] = "0.14em !important",
                ["opacity"] = "0.92 !important",
            },
        })
    elseif surface == "phone" then
        rp_ui.set_css_var("--df-phone-card-gap", "10px")
    end

    -- ------------------------------------------------------------------------
    -- Live-editable recipes (uncomment and save to apply immediately)
    -- ------------------------------------------------------------------------

    -- 1. Create a custom card on the Phone UI:
    -- rp_ui.create_block({
    --     id = "scene_tip",
    --     surface = "phone",
    --     slot = "main_top",
    --     kind = "card",
    --     title = "Scene Hint",
    --     text = "Speak directly to any character in the room.",
    --     tone = "warm",
    --     order = 10,
    -- })

    -- 2. Create an interactive quick-action button on Phone:
    -- rp_ui.create_block({
    --     id = "quick_look",
    --     surface = "phone",
    --     slot = "main_bottom",
    --     kind = "button",
    --     label = "Look Around",
    --     action = "say:I take a careful look around the room.",
    --     order = 20,
    -- })

    -- 3. Add a subtle TV heading badge for the active speaker:
    -- if surface == "tv" and context.active_speaker then
    --     rp_ui.create_block({
    --         id = "speaker_badge",
    --         surface = "tv",
    --         slot = "tv_heading",
    --         kind = "badge",
    --         label = context.active_speaker,
    --         tone = "gold",
    --     })
    -- end

    -- 4. Override text, classes, or inline styles on any existing DOM element:
    -- rp_ui.set_text(".tv-subtitle", "Chapter I — The Lantern", "tv")
    -- rp_ui.create_override({
    --     id = "header_style",
    --     selector = ".phone-header",
    --     surface = "phone",
    --     styles = { ["letter-spacing"] = "0.04em" },
    -- })

    -- 5. Hide, show, or delete any existing DOM selector:
    -- rp_ui.hide(".debug-footer", "both")
    -- rp_ui.delete_selector(".legacy-banner")

    -- 6. Inject a custom CSS rule for TV or Phone:
    -- rp_ui.create_style({
    --     id = "tv_heading_glow",
    --     surface = "tv",
    --     selector = ".tv-heading",
    --     declarations = { ["text-shadow"] = "0 2px 12px rgba(0, 0, 0, 0.75)" },
    -- })
end

return M
