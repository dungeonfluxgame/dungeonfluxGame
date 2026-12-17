# DungeonFlux UI Component Library Spec & Usage Guide

**Stylesheet:** `assets/playground/components.css`  
**Design Tokens:** `assets/playground/theme.css` (`:root` Authoritative Design Token Registry)  
**Runtime Lua UI Hooks:** `assets/roleplay/scripts/ui.lua` (`rp_ui` API)

---

## Purpose

This library defines the canonical, token-driven HTML/CSS primitives shared across the DungeonFlux **TV** (`cqw`-scaled stage) and **Phone** (`px`-scaled touch controller) surfaces. New UI features MUST compose these primitives instead of adding one-off selectors to `theme.css` or `phone.css`.

---

## Component Catalog

### 1. Plaque / Badge Primitive

Hanging brass-and-obsidian header mounts for persistent stage readouts (world clock, location crest, chapter mount).

- **Classes:** `.df-plaque`, `.df-plaque--hanging`, `.df-plaque__icon`, `.df-plaque__meta`, `.df-plaque__value`
- **Modifiers:** `.df-plaque--dawn`, `.df-plaque--dusk`, `.df-plaque--night`
- **Tokens:** `--z-tv-clock`, `--df-brass`, `--df-brass-hi`, `--df-brass-lo`, `--df-brass-text`, `--df-brass-meta`, `--df-brass-glow`, `--df-obsidian-surface`, `--df-clock-dial`, `--df-clock-tone-*`, `--ui-font`, `--kit-display`

**HTML Structure**
```html
<div class="df-plaque df-plaque--hanging df-plaque--dusk">
  <span class="df-plaque__icon" aria-hidden="true"></span>
  <span class="df-plaque__meta">Dusk</span>
  <span class="df-plaque__value">18:45</span>
</div>
```

**Lua `rp_ui` / `ui.lua` Hook**
```lua
-- Drive the live clock dial & sky tokens in compose_ui(context):
rp_ui.set_css_var("--df-clock-deg", string.format("%.2fdeg", m / 4 - 180))
rp_ui.set_css_var("--df-clock-sky", skies[band] or skies.day)

-- Or mount a custom hanging badge in the TV heading slot:
rp_ui.create_block({
    id = "location_plaque",
    surface = "tv",
    slot = "tv_heading",
    kind = "badge",
    label = "Lantern Tavern",
    tone = "gold",
})
```

---

### 2. Status Banner Primitive

Chamfered smoked-glass bar fading to the right with a spinning open-arc gold ring (`world_updating_badge`, `npc_building_badge`, `.kit-banner-header`).

- **Classes:** `.df-banner`, `.df-banner__spinner`, `.df-banner__text`
- **Modifiers:** `.df-banner--danger`, `.df-banner--info`
- **Tokens:** `--z-tv-heading`, `--df-obsidian-banner`, `--df-brass-rim-soft`, `--df-brass-rim-fade`, `--df-brass-meta`, `--kit-gold-title`, `--kit-text-strong`, `--ui-text-strong`, `--ui-danger`, `--ui-info`, `--df-ease-out-expo`

**HTML Structure**
```html
<div class="df-banner" role="status" aria-live="polite">
  <span class="df-banner__spinner" aria-hidden="true"></span>
  <span class="df-banner__text">Updating world state…</span>
</div>
```

**Lua `rp_ui` / `ui.lua` Hook**
```lua
-- Show a transient TV status banner:
rp_ui.create_block({
    id = "world_updating_badge",
    surface = "tv",
    slot = "tv_heading",
    kind = "banner",
    text = "Summoning tavern patrons…",
})

-- Dismiss when complete:
rp_ui.delete_block("world_updating_badge")
```

---

### 3. Stage Depth Layer Primitive

Foreground and background actor staging scales, ground-contact shadows, atmospheric haze, and smooth depth-glide transitions for full-body staged figures (`sb_*`).

- **Classes:** `.df-layer-fg`, `.df-layer-bg`
- **Tokens:** `--z-figure-fg`, `--z-figure-bg`, `--z-behind`, `--stage-fg-width`, `--stage-fg-height`, `--stage-fg-bottom`, `--stage-fg-filter-default`, `--stage-bg-width`, `--stage-bg-height`, `--stage-bg-bottom`, `--stage-bg-filter`, `--stage-layer-transition`, `--df-figure-filter`

**HTML Structure**
```html
<div class="figure df-layer-fg" style="left: 34%">
  <img class="figure-portrait" src="..." alt="Mara" />
</div>

<div class="figure df-layer-bg" style="left: 68%">
  <img class="figure-portrait" src="..." alt="Innkeeper" />
</div>
```

**Lua `rp_ui` / `ui.lua` Hook**
```lua
-- Apply scene-adaptive lighting filter to foreground figures in compose_ui(context):
local filters = config.figure_filter_by_lighting_band or {}
rp_ui.set_css_var("--df-figure-filter", filters[band] or filters.day)

-- Suppress floating nameplates on cutout art while preserving placeholder labels:
rp_ui.hide('.tv-figures .figure[data-id^="sb_"]:has(.figure-portrait) .figure-label', "tv")
```

---

### 4. Speech & Thought Bubble Primitives

Unified top-anchor elevation (`var(--z-tv-anchors)` — always above status banners and the clock plaque), crisp obsidian glass readability, and speaker-toned gold/rose/ally/mystic rims.

- **Classes:** `.df-bubble`, `.df-bubble__speaker`, `.df-bubble__text`, `.df-thought`
- **Modifiers:**
  - Speech: `.df-bubble--hero` (gold, default), `.df-bubble--npc` (rose), `.df-bubble--ally` (ice), `.df-bubble--mystic` (amethyst), `.df-bubble--narrator`, `.df-bubble--danger`
  - Thought: `.df-thought--above`, `.df-thought--hero`, `.df-thought--npc`, `.df-thought--mystic`
- **Tokens:** `--z-tv-anchors`, `--df-obsidian-surface`, `--df-obsidian-mid`, `--ui-tone-hero`, `--ui-tone-npc`, `--ui-tone-ally`, `--ui-tone-mystic`, `--ui-tone-narrator`, `--ui-tone-danger`, `--ui-text-strong`, `--ui-cut`, `--ui-r-chip`, `--df-ease-pop`

**HTML Structure**
```html
<div class="df-bubble df-bubble--npc">
  <span class="df-bubble__speaker">Elara</span>
  <p class="df-bubble__text">Keep your lantern low by the cellar door.</p>
</div>

<div class="df-thought df-thought--npc">
  <span>Considering her next move…</span>
</div>
```

**Lua `rp_ui` / `ui.lua` Hook**
```lua
-- Optional subtle styling override on the anchors layer without breaking z-order:
rp_ui.create_override({
    id = "bubble_focus",
    selector = ".df-bubble--hero",
    surface = "tv",
    styles = { ["max-width"] = "38cqw" },
})
```

---

### 5. Phone Action Card & Overflow Bar Primitives

Touch-ergonomic phone cards, the 70% / 30% ready + overflow dock bar, and single-border destructive buttons with clean typographic hierarchy and zero double borders.

- **Classes:**
  - Cards: `.df-action-card`, `.df-action-card--lit`, `.df-action-card__body`, `.df-action-card__title`, `.df-action-card__detail`
  - Split Bar: `.df-action-bar`, `.df-action-bar__primary`, `.df-action-bar__overflow`, `.df-action-bar__overflow-trigger`, `.df-action-bar__overflow-menu`, `.df-action-bar__menu-item`, `.df-action-bar__menu-sep`
  - Destructive: `.df-danger-btn`, `.df-danger-btn--ghost`, `.df-danger-btn--menu`
- **Tokens:** `--z-ph-dock-split`, `--z-ph-popover`, `--ui-brass`, `--ui-brass-hi`, `--ui-text-strong`, `--ui-muted-warm`, `--ui-font-sans`, `--ui-danger`, `--ph-danger-soft-ink`, `--df-obsidian-surface`, `--df-brass-glow`, `--df-brass-rim-fade`, `--df-phone-card-gap`, `--df-ease-out-expo`, `--df-ease-out-quart`

**HTML Structure**
```html
<button type="button" class="df-action-card df-action-card--lit">
  <span class="df-action-card__body">
    <span class="df-action-card__title">Inspect the Lantern</span>
    <span class="df-action-card__detail">Check the brass housing for hidden etchings.</span>
  </span>
</button>

<div class="df-action-bar">
  <div class="df-action-bar__primary">
    <button type="button" class="ph-btn ph-btn-primary">Ready</button>
  </div>
  <details class="df-action-bar__overflow">
    <summary class="df-action-bar__overflow-trigger">More</summary>
    <div class="df-action-bar__overflow-menu" role="menu">
      <button type="button" class="df-action-bar__menu-item" role="menuitem">Change Look</button>
      <div class="df-action-bar__menu-sep" role="separator"></div>
      <button type="button" class="df-danger-btn df-danger-btn--menu" role="menuitem">Leave Table</button>
    </div>
  </details>
</div>
```

**Lua `rp_ui` / `ui.lua` Hook**
```lua
-- Tune card spacing on Phone without editing CSS:
rp_ui.set_css_var("--df-phone-card-gap", "10px")

-- Add a quick-action card or button via rp_ui:
rp_ui.create_block({
    id = "quick_look",
    surface = "phone",
    slot = "main_bottom",
    kind = "button",
    label = "Look Around",
    action = "say:I take a careful look around the room.",
    order = 20,
})
```

---

### 6. Reusable Progress Pill Primitive

Compact opt-in progress capsule kept ready for future scenes (default-hidden when unused).

- **Classes:** `.df-progress-pill`, `.df-progress-pill--hidden`, `.df-progress-pill__label`, `.df-progress-pill__track`, `.df-progress-pill__fill`
- **Tokens:** `--z-tv-hud`, `--df-obsidian-surface`, `--df-brass`, `--df-brass-hi`, `--df-brass-text`, `--df-brass-rim-fade`, `--df-brass-glow`, `--ui-text-strong`, `--ui-t-small`, `--ui-r-chip`, `--df-ease-out-quart`, `--df-progress` (inline percentage `0%`–`100%`)

**HTML Structure**
```html
<div class="df-progress-pill" style="--df-progress: 60%">
  <span class="df-progress-pill__label">Chapter II · 3 / 5</span>
  <div class="df-progress-pill__track">
    <div class="df-progress-pill__fill"></div>
  </div>
</div>
```

**Lua `rp_ui` / `ui.lua` Hook**
```lua
-- Hidden by default in assets/roleplay/scripts/ui.lua:
rp_ui.hide(".kit-progress", "tv")

-- Opt in for a scene that tracks progress:
rp_ui.show(".kit-progress", "tv")
rp_ui.set_css_var("--df-progress", "60%")
```

---

## Strict "No Ad-Hoc CSS Sprawl" Rules

1. **Reuse before creating:** Before writing any new CSS selector, check this catalog and `assets/playground/components.css`. Extend an existing `.df-*` primitive with a small modifier rather than duplicating glass, border, spinner, or card rules.
2. **Zero magic `z-index` values:** Every `z-index` declaration MUST reference a `--z-*` token from the Authoritative Design Token Registry in `assets/playground/theme.css`.
3. **Zero hardcoded palette hexes in components:** Use `--df-brass*`, `--df-obsidian*`, `--ui-*`, `--kit-*`, and `--ph-*` tokens (or `color-mix()` against them).
4. **Zero double borders:** Cards and buttons get at most one outer hairline border (optionally paired with a left accent rule on `.df-action-card`). Never wrap a bordered control inside another bordered container.
5. **Respect surface units:** TV components scale in `cqw` (relative to `.tv-stage`). Phone components use `px` with `>= 44px` (`48px`–`58px` preferred) touch targets.
6. **Never add `prefers-reduced-motion`:** Enforced by `crates/df-playground/src/motion_style_tests/theme.rs` (owner decision: animations always run at full motion).
7. **Prefer Lua `rp_ui` for scene tuning:** Lighting filters, clock angles, temporary badges, and visibility toggles belong in `assets/roleplay/scripts/ui.lua` via `rp_ui.set_css_var` / `rp_ui.show` / `rp_ui.hide` — not hardcoded scene overrides in CSS.
