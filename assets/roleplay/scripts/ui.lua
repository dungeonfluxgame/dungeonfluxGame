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

local M = {}

--- Compose live UI adjustments for the active surface and roleplay context.
---
--- @param context table `{ surface, screen, location_id, pov_id, active_speaker, hero_name, turn_index }`
function M.compose_ui(context)
    context = context or {}
    local surface = context.surface or "both"

    -- Subtle default theme tokens (no intrusive banners or overlays by default).
    rp_ui.set_css_var("--df-ui-accent", "#d4a657")
    rp_ui.set_css_var("--df-ui-radius", "12px")

    if surface == "tv" then
        rp_ui.set_css_var("--df-tv-stage-vignette", "rgba(8, 10, 16, 0.35)")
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
