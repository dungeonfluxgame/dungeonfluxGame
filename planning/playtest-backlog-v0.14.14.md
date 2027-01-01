# Live Playtest Backlog (`v0.14.14` — Free Roam on OpenAI API)

Captured during live living-room TV + phone playtesting on `https://dungeonfluxdnd.com` (`v0.14.14`, OpenAI Responses + Image API, ElevenLabs TTS, Collage/Composition mode).

Status legend: `[x]` verified root cause / ready to implement · `[~]` subagent audit in progress · `[ ]` open

---

## P0 — First-15-Minutes Experience & Showstoppers

### BL-01 · Curate the First 15 Minutes & Eliminate Ugly/Slow First-Start Loading `[x]`
- **Reported:** *"character loading is slow and ugly in first start we need to curate the first 15 minutes better"* (TV photo `42737.jpg`)
- **Verified Root Causes:**
  1. **Giant `ART LOADING...` silhouette cards override the CSS fire-spirit wisp with `!important`:** [css_sync.rs:77-148,350-358](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/storybook_stage/css_sync.rs#L77-L148) injects `width: 14% !important; height: 42% !important;` dark-navy cards with generic head-and-shoulders SVG (`::before`) and `content: "Art loading…" !important;` (`::after`). Meanwhile [live_sync.rs:565-570,614-618](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/storybook_stage/live_sync.rs#L565-L570) hardcodes `fallback_picture = None` for heroes and NPCs, and fresh `/s/<sid>/players/expressions/` sessions start with zero seeded `manifest.json` files.
  2. **Left `ART LOADING...` cards overlap Might Gai's legs:** [staging.lua:274-278](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/staging.lua#L274-L278) clamps `max_x` to `34.0` (ignoring `config.lua:27-28`'s `42.0`), squeezing 3 heroes into `16%`, `25%`, `34%` (only 9% apart) while foreground cutouts use `--stage-fg-width: 34%` ([theme.css:230,4281](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/theme.css#L230)) and placeholder boxes are `14%` wide (`±7%`), so Kaelen and Bram sit directly across Might Gai's cutout.
  3. **Flat blue opening backdrop:** [session_lifecycle.rs:489-511](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/session_lifecycle.rs#L489-L511) calls `ClearImage { slot: ImageSlot::TvBackdrop }` when no cached opening plate exists on disk, leaving a solid blue screen for 20–40s (or forever if the pool dries up). No pre-baked `Salt-Rib Pier` backdrop or `Orrin Pike` cutout exists yet for the default Free Roam world ([forge_fallback.rs:42-43,622,792](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/engine_v2/forge_fallback.rs#L42-L43)).
- **Surgical Plan (Curating the First 15 Minutes):**
  1. **Zero-overlap staging (`staging.lua:274-278` + `theme.css:230`):** Widen multi-hero band (`11%`–`47%` for 3 heroes = 18% center-to-center) and scale `--stage-fg-width` down when 3+ figures share a side.
  2. **Retire `ART LOADING…` navy rectangles (`css_sync.rs:77-148`):** Hide unready cutouts until their first frame is ready or render a clean compact portrait medallion (`head-*.png` / `portrait-*.png`) — never developer `"Art loading…"` cards on the living-room TV.
  3. **Ship curated Marrowharbor opening pack in `assets/playground/media/`:** Pre-baked 16:9 `plate-curated-salt-rib-pier.webp`, transparent `Orrin Pike` cutout, and seeded transparent idle/talking manifests for all 6 starter heroes ([dev.rs:597-619](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/seat/routes/dev.rs#L597-L619)) so Turn 1 opens instantaneously at `$0.00`. For custom worlds without a cached plate, hold a tasteful fallback establishing plate instead of `ClearImage` to bare blue.
  4. **Strict startup priority ordering:** Opening backdrop + Opening TTS first → 1 idle + 1 talking pose per custom hero/NPC → defer Tier-2 expression packs & 3D rigs until pool headroom ≥ `$1.50`.

### BL-02 · Session Compute Pool Exhaustion Silently Breaks TTS, Narration & Art `[x]`
- **Reported:** *"I hear no tts"* (live DO logs showed `SPEND refused kind=image|text|speech reason=InsufficientPool` once initial `$2.00` pool hit `$0.00` during `Might Gai` creation `$0.66` + background expression/3D jobs).
- **Verified Root Causes:**
  1. **Silent `InsufficientPool` swallowing:** [tts.rs:101-120,376](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/speech/service/tts.rs#L101-L120) maps `InsufficientPool` → `BudgetExceeded` → `None`; [render.rs:445-459,650-725](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/scene_plate/render.rs#L445-L459) silently drops scene plates & NPC portraits. Only text turn failure surfaces `INSUFFICIENT_POOL_NOTICE`.
  2. **Background expression strips drain the `$2.00` pool without headroom guards or short-circuiting:** [join.rs:42](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/seat/routes/join.rs#L42) (`$2.00` auto-open) vs [pipeline.rs:304-435](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/creation/expressions/pipeline.rs#L304-L435) & [npc_stage.rs:149-220](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/creation/expressions/npc_stage.rs#L149-L220), which spawn all 14 strips per hero and keep firing remaining strips + Tier 2 even after `insufficient_pool`.
  3. **UI lacks a visible banner despite already streaming `SeatView.session_pool` and having `MoreConfirm::ComputeAuth`.**
- **Surgical Fix:**
  1. Reserve live-play headroom (`$0.75` for Tier 1, `$1.50` for Tier 2) and short-circuit immediately on `insufficient_pool` (leaving unrun sets `Pending`, not `Failed`) in [pipeline.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/creation/expressions/pipeline.rs), [npc_stage.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/creation/expressions/npc_stage.rs), and [render.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/scene_plate/render.rs).
  2. Add a single non-spammy TV warn badge (`session_pool_badge`) in [badges.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/story_spine/badges.rs), auto-cleared on pool top-up in [pool_routes.rs:120](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/seat/routes/pool_routes.rs#L120).
  3. Render a slim `.ph-pool-banner` above `.ph-dock` in [nav.rs:400-440](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/phone_kit/draw/nav.rs#L400-L440) with a 1-tap `Add credit` button (`CONFIRM_COMPUTE_ACTION`) when empty (all players) or `< $0.50` (Host), plus a lobby warning in [lobby.rs:446-466](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/seat/screen/lobby.rs#L446-L466).
  4. **Amount selector in `Shared Session Compute Authorization` modal:** Currently hardcoded to `$5.00` only — add quick preset buttons (`$5` / `$10` / `$25` / `$50`) so hosts/players can authorize larger playtest/campaign sessions in one tap.
- **Live telemetry note:** On `gpt-image-2.6-flare` (`~$0.21`/image), background hero/NPC expression strips burned **`$7.88`** before Turn 1 completed (draining both the initial `$2.00` auto-open and the first `$5.00` top-up). Curating starter assets (`BL-01`) + headroom-gating background strips (`BL-02`) is critical for unit economics as well as UX.

### BL-03 · Expression Pose Thumbnails Return `HTTP 404` `[x]`
- **Reported:** *"the images are failing to link"* (`42732.jpg`)
- **Verified Root Cause:**
  - [media_links.rs:88-90](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/media_links.rs#L88-L90): `MEDIA_FIELDS` omits `"frames"`, so `GET /play/look/expressions` returns unsigned `/playground/media/expr-hero-*.png` URLs that `signed_media_file` rejects with `404`.
- **Fix:** Add `"frames"` to `MEDIA_FIELDS` and add a unit test in [media_links_tests.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/media_links_tests.rs).

### BL-04 · Look Studio Stuck on `"Opening the look studio…"` `[x]`
- **Reported:** *"Why is it stuck here"* (`42730.jpg`)
- **Verified Root Cause:**
  - [look.rs:266-275](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/app/look.rs#L266-L275): `load_controls()` swallows errors silently; `LookTap::Start` (`line 429`) discards its `bool` return; `refresh()` (`lines 181-202`) polls `GET /play/look` forever without retrying `GET /play/look/controls`; `open()` (`lines 248-251`) falls back to `start_form()` on transient error; `enter()` lacks a `POLL_EPOCH` guard.
- **Fix:** Retry/recover `load_controls()` cleanly, surface actionable retry state on failure, and guard `enter()` with `POLL_EPOCH`.

### BL-13 · Battle Minimap Renders Full-Sized Unscaled Character Reference Images `[x]`
- **Reported:** *"The full sized character references are rendering on the minimap"* (`42740.jpg`, phone tactical `Move` grid)
- **Verified Root Causes (2 compounding bugs):**
  1. **Zero CSS rules for `.bh-token-portrait` / `.bh-token-img` + unclipped `.bh-cell`:** [draw.rs:1321-1330](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battle-hand/src/draw.rs#L1321-L1330) renders `<span class="bh-token bh-token-portrait"><img class="bh-token-img">`, but [hand.css:286-309](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battle-hand/static/hand.css#L286-L309) defines no rules for either class and lacks `overflow: hidden` on `.bh-cell` / `.bh-map` and `overflow-x: hidden` on `.bh-main-slot` (`line 183`). Every token image renders at raw `1024×1024` / `1536×1024`, blowing out the grid vertically and pushing `"Move"` off-screen (`"ove"`).
  2. **Turnaround reference sheets (`ref-*.png`) selected as `portrait_url`:** [visuals.rs:903-916](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/battle_session/visuals.rs#L903-L916) skips `hero.portrait` (`look-*.png`) and falls back directly to `pack_sheet` / `num_ref` / `id_ref` (3-view turnaround sheets) whenever `head-*.png` isn't ready yet.
- **Surgical Fix:**
  1. In [hand.css](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battle-hand/static/hand.css): add `overflow-x: hidden` on `.bh-main-slot` (`L183`), `width: 100%; max-width: 100%; overflow: hidden;` on `.bh-map` (`L287`), `overflow: hidden; min-height: 0;` on `.bh-cell` (`L288-291`), and absolute-inset `100% × 100%` `object-fit: cover; object-position: 50% 18%` styling for `.bh-token-portrait` / `.bh-token-img` (`L308`).
  2. In [visuals.rs:886-916,954](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/battle_session/visuals.rs#L886-L916): include approved `hero.portrait` before fallback, remove `pack_sheet` / `num_ref` / `id_ref` from `portrait_file` (keep strictly for `turnaround_file`), and append `&w=256` to `portrait_url` for fast ~10 KB mobile thumbnails.

### BL-14 · Battle Hand `POST /battle/hand/<level>/act` Returns Silent `HTTP 403` for Seated Player `[x]`
- **Caught Live:** Controlling **Bram Ironheart** (`seat=4`, `hero=hero-1`) on Round 1 — `WatchHand` connected and displayed Bram's full turn UI, but every `Move to tile (30 ft)` commit sent `POST /s/<sid>/battle/hand/58d333ae/act` and received `HTTP 403`, silently clearing the button selection with zero player feedback.
- **Verified Root Causes:**
  1. [df-battle-hand/src/fetch.rs:96-107](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battle-hand/src/fetch.rs#L96-L107): hardcoded unscoped `localStorage["df-phone-seat-key"]` instead of session-scoped `"df-phone-seat-key:<sid>"` under `/s/<sid>/...`, poisoning `x-df-seat-key` with a stale legacy key from an earlier session.
  2. [state/auth.rs:113-123,196-204](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/state/auth.rs#L113-L123) & [battle_proxy/auth.rs:353-362](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/battle_proxy/auth.rs#L353-L362): `seat_of_headers` / `seat_and_hash_of_headers` tested only the header key and returned `None` without falling back to the valid session-scoped `df_seat_key` cookie.
  3. [df-battlefield/src/fetch.rs:84-104,167-185](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battlefield/src/fetch.rs#L84-L104): omitted session-scoped `x-df-seat-key` fallback when `tv_display_token` was absent (causing `403` on `/battle/audio-log/*`).
  4. [df-battle-hand/src/app.rs:333-341,646-667](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battle-hand/src/app.rs#L333-L341) & [hand.css:175-180](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battle-hand/static/hand.css#L175-L180): discarded `403` JSON `"message"`, cleared selection on error, and let `.bh-note` collapse inside flex layout.
- **Fix Applied:** Session-scoped `seat_key_storage_name(pathname)` + `RequestCredentials::SameOrigin` + `FetchError::Status(u16, Option<String>)` + high-contrast `.bh-note[data-tone="error"]` in `df-battle-hand`; cookie fallback via `seat_key_candidates` + refusal logs in `df-table-host`; seat-key telemetry fallback in `df-battlefield`.

### BL-16 · Fresh Portal Room Starts With `$0.00` Compute Pool When Players Join as Guests Before Host Handset Opens `[~]`
- **Reported:** *"session compute pool is empty again wtf, add funds"* (live session `2a05b42318aea1040cbd60bdbcf5b9c4`: both players joined via QR/Guest while the TV was open, and Look Studio immediately refused `details`/`refine` with `InsufficientPool { balance_micro_usd: 0 }` because no `#account_token` host handset had opened yet).
- **Goals / Acceptance Criteria:**
  1. When a verified host launches a live room from the portal (opens TV / `create_live_session` or `POST /tv/auth` with a host display grant), automatically seed the host's initial Shared Session Compute Authorization (`HOST_AUTO_OPEN_POOL_MICRO_USD`, bumped to a practical opening amount like `$5.00` so 2–4 players can build heroes + start Turn 1 without hitting `$0.00`) even if everyone at the table joins via the TV QR code as Guests!
  2. Never block Look Studio portrait creation with a cryptic empty-pool failure on a brand-new room opened by a funded host.
- **Audit & Fix:** Dispatched to review-and-fix subagent (in progress).

### BL-17 · Character Creation / Look Studio Prompting Fails (`error=nothing_changed` / Prompt Ignored) `[x]`
- **Reported:** *"the prompting isnt working for character creation"* (live DO log on `session=2a05b423`: `LOOK refine seat=2 version=1 parent=none changes=0 category=general` followed by `LOOK refused route=refine error=nothing_changed`).
- **Verified Root Causes & Fixes Applied:**
  1. [app/look.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/app/look.rs): `ask(LookTap::Refine)` triggered optimistic `pending_action` redraws *before* reading `#ph-look-refine-prompt`, unmounting the textarea from the DOM right before `field_value()` read it (`None`). Fixed by capturing DOM inputs and building the ask *before* `change(...)`, persisting `LookPage::prompt` via `on_input` across `<textarea>` redraws, and preserving caret selection.
  2. [planning.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/look/studio/planning.rs): Baseline randomly-rolled trait constraints & negative `avoid` terms fought player custom prompts; now omitted on custom-prompt initial renders and scoped strictly to explicitly changed traits on custom-prompt refinements.
  3. Verified: `41/41` `df-playground` look tests + `38/38` `df-table-host` look tests passed.

### BL-18 · Comprehensive Local Player Client UX & Bug Audit `[~]`
- **Reported:** *"spawn a subagent to locally review teh player client ux, lots of dogshit design and bugs"*
- **Scope:** End-to-end local mobile UX + functional bug audit across Join/Room Code → Hero Picker → Concept/Look Studio → Character Build/Review → Lobby → Live Free Roam (`Story / Talk / Act / Roll / More`) → Battle Hand (`df-battle-hand`), inspecting live renders against `http://127.0.0.1:7878` and `crates/df-playground` / `crates/df-battle-hand` source.
- **Audit:** Dispatched to dedicated local UX & bug audit subagent (in progress).

### BL-19 · First Player to Join a Room Is Not Host (`host=false` on ALL Seats — Game Cannot Start!) `[~]`
- **Reported:** *"the first player should always be teh fucking host wtf, who is teh host?"*
- **Live DO Log Evidence (`session=2a05b423`):**
  - `seat=1` (`host=false`), `seat=2` (`host=false`), `seat=3` (`host=false`) — **zero hosts in the room**, so nobody has the Start Game button!
  - Subsequent `SEAT join_requested kind=account` (clicking "Open player handset" later) failed with `SEAT refused reason=not_applied`.
- **Goals / Acceptance Criteria:**
  1. Whenever `state.seats().host_seat()` is `None`, the **first player to join** (whether Guest, Friend, or Account) MUST automatically become Host (`host=true`), so a room with seated players is NEVER hostless.
  2. Investigate why `SEAT join_requested kind=account` returned `not_applied` on an existing room (e.g. expired 15-min `DFACCT1:` token or engine join error) and ensure clear recovery.
- **Audit & Fix:** Dispatched to subagent (in progress).

### BL-20 · Ad-Hoc Live Session Host Link Expires After 15 Minutes With No Re-Mint Path `[ ]`
- **Caught Live (`session=2a05b423`):** `POST /app/api/live-session` mints a 15-minute `DFACCT1:` host link (`DEFAULT_GRANT_TTL_MS`), and `POST /app/api/table-token` / `create_live_session(session_id)` reject re-minting for ad-hoc live sessions not in `placement().table(...)`. Once 15 minutes pass, nobody can claim Host on that room.
- **Fix:** Fixed primarily by `BL-19` (first seated player is always Host) + lengthen `DEFAULT_GRANT_TTL_MS` or allow host re-mint for live sessions owned by the caller.

---

## P1 — Player-Facing UI, HUD & Lobby Flow

### BL-05 · TV Top-Left Status / Update Labels Crowding Each Other `[x]`
- **Reported:** *"Update labels are crowding eachother"* (TV photo `42738.jpg`)
- **Verified Root Cause:**
  - Two separate status ribbons mount simultaneously in `.tv-heading` ([theme.css:1165,4565-4580](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/theme.css#L4565-L4580)):
    1. `[spinner] Might Gai is acting...` from [play_routes.rs:140-148](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/seat/routes/play_routes.rs#L140-L148) (`show_player_action_indicator` → `.kit-banner-header`).
    2. `[spinner] Updating the world — Storyteller...` milliseconds later from [fast_path.rs:273](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/turn_loop/fast_path.rs#L273) (`set_world_updating_badge` → `world_updating_badge`).
  - `--df-status-stack-gap` ([theme.css:268](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/theme.css#L268)) is only `0.4cqw` (~7.5px on 1080p), causing outer rim borders to touch while displaying duplicate spinners for the same turn.
- **Surgical Fix:**
  1. Remove the duplicate `set_world_updating_badge` during Pass 1 in [fast_path.rs:272-273,394](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/turn_loop/fast_path.rs#L272-L273); reuse the single player-action ribbon (reserving `world_updating_badge` strictly for background dossier/boot updates).
  2. Add a CSS guard hiding `world_updating_badge` whenever `[data-part="tv-status"] .kit-banner-header` is active, and bump `--df-status-stack-gap` in [theme.css:268](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/theme.css#L268) from `0.4cqw` → `0.85cqw` (~16px) so distinct stacked badges never collide.

### BL-06 · Broken 4-Step Character Creation Checklist Component `[x]`
- **Reported:** *"the check list component is dogshit"* (`42730.jpg`: vertical `1. ✓Concept / 2. 2Look / 3. 3Build / 4. 4Lobby`)
- **Verified Root Cause:**
  - [creator.rs:29](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/phone_kit/draw/creator.rs#L29) uses `.ph-cr-stepper`, colliding with the ability-score `- 12 +` stepper at [creator.rs:508](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/phone_kit/draw/creator.rs#L508) / [phone.css:2593](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/phone.css#L2593).
  - No CSS rules exist for `.ph-cr-stepper-{count,steps,step,num,label}`, so `<ol>` renders browser-default vertical numbered bullets next to custom step numbers.
- **Fix:** Rename progress bar classes to `.ph-cr-steps*` and add compact 4-column horizontal mobile CSS in [phone.css](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/phone.css) (no `prefers-reduced-motion`).

### BL-07 · Wordy Copy & Internal Jargon Leaked in Character / Look UI `[x]`
- **Reported:** *"You don't need to tell the player you're creating any references sheets or leak any of the internals"* + *"Too wordy, keep it short but sweet"* (`42731.jpg`, `42732.jpg`)
- **Verified Root Cause:**
  - Leaks `"Building turnaround reference sheet… (~20–35s)"`, `"Expressions & Talking Pack: 4/14 sets ready (Tier 1 core + talking)"`, `"3D figure"`, `"skeleton"` across:
    - [studio.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/look/studio.rs) (`L242-295`, `L414-438`, `L874`, `L1149-1170`, `L1274`, `L1352`)
    - [look.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/app/look.rs) (`L465-517`)
    - [review.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/pages/build/review.rs) (`L398`, `L437`)
    - [model.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/seat/screen/model.rs) (`L146`)
- **Fix:** Replace with brief, atmospheric, in-world status copy and update matching tests in [look_tests.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/look/look_tests.rs).

### BL-08 · Lobby `Options …` Dock Button Shifts Left & Stretches When Ready `[x]`
- **Reported:** *"Remember the options button is right aligned and 30 percent width"* (`42734.jpg`)
- **Verified Root Cause:**
  - [phone.css:2972-2985](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/phone.css#L2972-L2985): `.ph-dock-lobby-split > *` sets `grid-column: auto !important;`, so when the primary `I'm ready` CTA hides, `.ph-dock-overflow` collapses into column 1 (`7fr`, left-aligned ~70% width).
- **Fix:** Add `.ph-dock-lobby-split > .ph-dock-overflow { grid-column: 2 !important; }` so `Options …` stays right-aligned at 30% width.

### BL-09 · Ghost Draft Hero (`Lyra Vance`) in Lobby + Missing `Leave Table` / Host Kick UX `[x]`
- **Reported:** *"There is no Kyra Vance, not sure is this is a big or stale player, research guard/fix"* (`42733.jpg`)
- **Verified Root Cause:**
  - [view_builder.rs:74-89,123-149,329](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/seat/routes/view_builder.rs#L74-L89): exposes unlocked draft heroes to other players' lobby cards (`Tap to view`), unlike TV lobby which checks `facts.locked`.
  - [heroes.rs:74-127](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/seat/screen/heroes.rs#L74-L127) & [seat.rs:569-580,621-638](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/seat.rs#L569-L580): no `Leave Table` action while in `ChooseHero` or `Creation`.
  - [view/seat.rs:580-605](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/view/seat.rs#L580-L605): hides Host remove/kick controls when `showcase.is_none()` and buries them inside `<details>`.
- **Fix:** Hide unlocked draft heroes from other seats' cards, wire `Leave Table` in `ChooseHero` / `Creation`, and surface Host seat-removal reliably even before a seat locks a hero.

### BL-10 · Duplicate Seat When Same Account Joins From Second Browser `[x]`
- **Reported:** Observed during Chrome Beta + preview session join (`Adventurer` seated twice).
- **Verified Root Cause:**
  - [join.rs:529-545](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/seat/routes/join.rs#L529-L545): `seat_account` only checks `books.seat_of(key)` instead of existing seat by `account_id`.
- **Fix:** Add `seat_of_account` & `rebind_account_seat` in [seats.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/seat/book/seats.rs) preserving `joined_ms`, `hero`, `persona`, and `host_seat`.

---

## P2 — Audio & Visual Polish

### BL-11 · TV Autoplay / Lobby Music Discoverability & Volume `[ ]`
- **Reported:** *"I don't hear lobby music."* (resolved once TV tab received a user click; volume also quiet at `volume=30` × `80%`).
- **Fix:** Add a clean, non-intrusive `"Tap anywhere / Click for Table Audio"` TV banner whenever `AudioContext` / media playback is blocked by browser autoplay policy, and review default lobby music gain.

### BL-12 · Hero Portrait Top-Headroom Framing in Lobby Cards `[x]`
- **Reported:** Tall standing pose (`Might Gai`) cropped slightly tight at top when card is scrolled (`42733.jpg`).
- **Fix:** Tuned [phone.css:1354](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/phone.css#L1354) from `object-position: 50% 15%` to `50% 6%` for generous head clearance on full-body portraits.

### BL-15 · Phone UI Mobile Stability & Visual Unification (Claude Code Review) `[x]`
- **Verified across 360px, 390px, and 430px mobile viewports** in [phone.css](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/phone.css):
  1. Long `.ph-status .ph-pill` validation warnings wrap cleanly on multiple lines (`white-space: normal`, `text-wrap: pretty`, 12px radius, icon aligned to first line) instead of overflowing past the card edge.
  2. `.ph-join-room-picture` uses `object-position: 50% 14%` so portrait banners no longer crop faces.
  3. Recording `Cancel` button meets 44px minimum touch height and composer `×` clear button gets a 44×44 `::after` hit target with 46px text clearance.
  4. Added shared `:where(.ph-screen) button:focus-visible` ring and disabled grey tap flash to match Battle Hand (`hand.css`).

---

## Round 2 Live Playtest Findings (v0.14.15 Target)

### BL-16 · TV Auth Auto-Seeds `$5.00` Compute Pool From Host `DFDISP1:` Grant `[x]`
- **Reported:** *"session compute pool is empty again wtf, add funds"* when launching TV + joining phones via QR.
- **Root Cause:** Auto-opening the initial session pool only fired when the Host joined `/play` via `#account_token=DFACCT1:...`, not when the TV opened via `#display_token=DFDISP1:...` and players joined via QR as guests.
- **Fix:** Extended `DFDISP1:` display grants (`df-campaign`, `df-portal`) with host `account_id` + balance and auto-opened `$5.00` (`HOST_AUTO_OPEN_POOL_MICRO_USD = 5_000_000`) idempotently on `/tv/auth` (`df-table-host`).

### BL-17 · Character Creation Look Studio Prompting Broken `[x]`
- **Reported:** *"the prompting isnt working for character creation"*
- **Root Cause:** `crates/df-playground/src/app/look.rs` triggered an optimistic redraw that unmounted `#ph-look-refine-prompt` *before* reading `field_value`, and `crates/df-table-host/src/look/studio/planning.rs` injected contradicting baseline `constraints_clause`/`avoid` terms.
- **Fix:** Persisted `LookPage::prompt` via live `on_input` (with caret preservation), captured prompt before redraw, and relaxed contradicting baseline constraints when user prompt overrides them.

### BL-18 · Local Player Client UX & Bug Audit (P0s & P2 Quick Wins) `[x]`
- **Reported:** *"spawn a subagent to locally review the player client ux, lots of dogshit design and bugs"*
- **Fixed P0s & P2s:**
  - `#1` Fixed `view/seat.rs` host drawer regression so Host Menu / New Adventure / Story / Review buttons stay visible in the dock while Lobby host management stays cleanly tucked.
  - `#3` Removed duplicate Look Studio stage when `pinned_portrait` is shown and styled `.ph-look-pinned-*` as a compact 56×56 preview row.
  - `#4` Fixed `SeatMachine::joined` (`seat.rs`) so `Sign in` transitions cleanly instead of sticking on `"Asking the table"`.
  - `#6` Surfaced `page.seat_load_error` (`app/seat/render.rs`) with danger notice + `Try again` / `Leave table` instead of an infinite `"Taking your seat"` spinner.
  - `#7` Wired `schedule_roll_reveal(app)` in `df-battle-hand/src/app.rs` (`refresh` and `finish`) so dice rolls never stick on `"Rolling on the table..."`.
  - `#20–#24` Styled `.composer-who-picker` / `.composer-who-chip`, wrapped 3+ Look dock buttons on 390px, spanned `.ph-join-dock > .ph-dock-notice` full-width, and raised `.ph-pool-banner .ph-btn` / `.ph-confirm-presets .ph-btn` to 44px touch height.

### BL-19 · First Player to Join Must Always Be Host `[x]`
- **Reported:** *"the first player should always be the host wtf, who is the host?"*
- **Root Cause:** `crates/df-table-host/src/seat/routes/join.rs` gated first-guest `claim_host(seat)` behind `#[cfg(feature = "dev-surfaces")]`, leaving production Docker tables hostless whenever players joined as guests or non-host accounts.
- **Fix:** Removed `#[cfg(feature = "dev-surfaces")]` on first-player host claim in `seat_guest` and added hostless first-player fallback in `seat_account`.

### BL-20 · Shared Session Compute Authorization Amount Selector (`$5 / $10 / $25 / $50 / $100`) `[x]`
- **Reported:** *"add session compute is limited to 5 at a time, that retarded"*
- **Fix:** Added selectable `$5 / $10 / $25 / $50 / $100` preset chips (`SESSION_COMPUTE_PRESET_CENTS`, `NavAction::SelectComputeCents`) in `phone_kit/nav.rs`, `phone_kit/draw/nav.rs`, and `app/seat/events.rs` that update the authorization summary and single `"Authorize $XX.XX"` confirmation CTA in both Lobby and Live Play.

### BL-21 · Frequent Connection Drops & Missing Disconnect Telemetry Logs `[x]`
- **Reported:** *"i keep losing connection"* + *"add more logs so these are evident"*
- **Fix:** Bumped `MAX_GRPC_TUNNELS_PER_PRINCIPAL` `4 -> 12` (`grpc.rs`), raised `BROWSER_PROBE_TIMEOUT_MS` `2s -> 5s` & `CONNECTION_TIMEOUT_MS` `5s -> 10s` (`browser.rs`), registered `watch_seat_grpc()` probe & separated `wake_waiters()` vs `wake()`, synced `seat::on_link_changed()` + `seat_link_back()`, retried `ensure_tv_display_cookie()` on `PermissionDenied`, and added structured zero-secret server + client disconnect/refusal/close/reconnect logs (`GRPC ws_*`, `BATTLE ws_*`, `[df-rpc-bridge]`, `[df-frames]`, `[df-seat]`).

### BL-22 · Shift Art Direction From Painterly to Photorealistic Live-Action Dark-Fantasy Cinema `[x]`
- **Reported:** *"The art style is too painterly and not realistic enough"* (`42794.jpg`).
- **Fix:** Shifted all 15 prompt sources (scene plates, Look Studio portraits/packs, hero/NPC cutouts & expression strips, T-pose sheets, story-spine `style_anchor`, and hot-reloadable Lua `prompts.lua`/`config.lua`) to photorealistic 35mm live-action dark-fantasy cinema photography with explicit anti-painterly/anti-illustration negatives (`check-imagery-boundary.py --strict`, `df-imagery`, `df-roleplay-script` all PASS).

### BL-23 · Speaking Character Brought to Front on TV Stage (`z-index`) `[x]`
- **Reported:** *"When the character speak they should be brought to the front"* (`42795.jpg` showing Mynica speaking behind the neighboring figure).
- **Fix:** Added `[data-speaking="true"]` and `[data-cue-speaking="true"]` foreground z-index elevation (`calc(var(--z-figure-fg) + 4) !important`) in [theme.css](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/theme.css) and synced `data-cue-speaking="true"` on active speaking `.figure` nodes in [tv.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/view/tv.rs).


### BL-24 · SAM3 Speaking Outlines Out of Sync With Generated Images / Staged Cutouts `[x]`
- **Reported:** *"sam3 outlines are out of sync with the image gen"* (`42795.jpg`: golden silhouette mask misaligned and stretched above Mynica's actual staged cutout).
- **Root Cause:** Full-stage synthetic `storybook-sam` masks were positioned via `PlateFit` (16:9 cover crop) while `.figure[data-id^="sb_"]` cutouts are positioned in raw `%` of `.tv-stage`, AND `sam_mask.rs` ignored horizontal `facing == "left"` flips.
- **Fix:** Skipped redundant full-stage `.rp-outline` masks for `sb_*` staged cutouts in [roleplay.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/view/roleplay.rs), traced the warm golden speaking rim directly from each live transparent `.figure-portrait` alpha channel in [theme.css](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/playground/theme.css), and fixed `facing == "left"` horizontal flip sampling in [sam_mask.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/storybook_stage/sam_mask.rs) so head anchors stay aligned.

### BL-25 · Player Options Inconsistency — Explicit State Machine Architecture `[~]`
- **Reported:** *"the player options are inconsistent use state machines to manage better"*
- **Audit Complete (Exact Root Causes Found):**
  - **Phone UI (`df-playground`):** Duplicate `"Leave the table"` / `"Leave Table"` (`lobby.rs:372,392`), heuristic `showcase.is_some()` dock partitioning & dead `Unready` overflow branch (`view/seat.rs:529,580`), conflicting `is_host` checks (`queries.rs:12` vs `115`), missing `in_game` guards (`more.rs:163,192`), dual confirm machines (`SeatMachine.confirm` vs `PhoneNav.confirm`) with `Back` precedence leak (`seat.rs:391,427,579`), one-way Voice STT toggle, and Battle overlay blocking non-host Sound/Credits/Leave.
  - **Server Turn/Choice Lifecycle (`df-table-host`):** 7 unsynchronized stores (`view_builder.rs`), `turn_apply.rs:979` posting asks even when `battle_launched == true`, `battle_session/aftermath.rs` never posting a fresh post-battle ask, simultaneous `SeatAsk` + `PendingRoll` (`TableWaits` masks roll), mid-read second `post_seat_asks` rug-pull, `Talk`/`Cast` bypassing ask closure & resolving lock, and 6 scattered fallback-card lists.
- **Target Architecture (2 minimal pure state machines):**
  1. `PlayerSurface` + `PhoneOverlay` + exhaustive `project_player_options(surface, ctx)` in `df-playground`.
  2. `TableTurnPhase` + `TurnPhaseEvent` + wire `SeatTurnGate` in `df-table-host` / `df-playground`.

### BL-26 · Player Action Suggestions Are Generic / Lame `[x]`
- **Reported:** *"the player suggestion are kinda lame"*
- **Fix:** Upgraded hot-reloadable `prompts.lua`, Pass-1/Pass-2 Rust prompts (`turn_loop/prompts.rs`), opening cards (`opening.rs`), fallback templates (`asks.rs`, `epistemic.rs`, `fast_path.rs`, `recovery.rs`), Pass-1 anti-repetition history (`facts.rs`), and 4-card wire cap (`MAXIMUM_SUGGESTED_CHOICES = 4`) to produce sharp, high-agency, scene-grounded, 2–4 word verb-first tabletop choices with zero generic filler.

### BL-27 · Clarifying / Generic World Knowledge Questions to the DM (e.g. "what is a skiff?") `[x]`
- **Reported:** *"ask questions lika what is a skiff should dm responses"* + *"ask specfic question questiuoins to the DM for generic world knowledge"*
- **Fix:** Extended hot-reloadable `director.lua::decide_dialogue_routing` (`is_storyteller_clarification_question`) + `prompts.lua` + wired fail-closed Storyteller clarification routing across `dispatch.rs`, `fast_path.rs`, `lua_policy.rs`, `turn_apply.rs`, `world_sync.rs`, and `epistemic_turn.rs` so definitions, world-knowledge questions, `"what is happening?"`, `"explain..."`, and `/dm ...` always route directly to the Storyteller with zero NPC hijack, zero clock advance, and zero stall escalation.

### BL-28 · Script Writing & Turn Latency Too Slow — Async Pipelining Where Feasible `[~]`
- **Reported:** *"the script wiritng latency is stiill a little slow, refine to script writing can be async where feasible"*
- **Implemented for v0.14.15 (Biggest Immediate Win):** Wired explicit OpenAI `/v1/responses` `reasoning.effort` (`"low"` for Storyteller/Forge, `"none"` for fast GPT-6 Pass-2 NPC/Harvester/Verifier calls, configurable via `DF_TEXT_RESPONSES_REASONING_EFFORT`) in [responses_text.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/text/responses_text.rs), cutting ~7–14s off every LLM call, and capped speculative Pass-2 candidates (`2 -> 1`).
- **Tracked Follow-Up Refactors:** Pass-1 narration + TTS pipelining ahead of Pass-2 NPC generation, progressive async Free Roam opening Forge + stinger/TTS overlap, post-roll 4.5s dice-tumble LLM overlap, and background clue/SAM offloading.

### BL-29 · Character Pose Picker Emotional Resonance Needs Contextual Intelligence `[x]`
- **Reported:** *"the emotional resonances for the character pose picker needs to be contextually smart, refine it"*
- **Fix (Phase A Live Lua Fixes):** Fixed `director.lua::resolve_figure_picture` so `fig.frame_index` takes priority over `actor.speech_beat`, fixed `staging.lua::pick_calm_idle` & `config.lua` time-of-day moods so Tier-1 NPCs never fall into `"sadness"`/`"fear"` when calm, and fixed `staging.lua::resolve_mood` so speaking characters preserve strong expressive emotions (`irritation`, `fear`, `sadness`, `surprise`, `amusement`, etc.) instead of flattening into generic `"talking"`. (Follow-up: enrich Rust→Lua actor context with `emotion_intensity`, `attitude`, `voice_delivery`, `scene_mood`, and `dialogue_beat`.)

### BL-30 · Story Coherence / NPC Cross-Talk Desync (Orrin & Nessa Talking About Different Things) `[x]`
- **Reported:** *"check the log lines, the story doesnt ake sense, orrin and nessa feel like they are talking about different things"*
- **Fix:** Forwarded `original_player_action` + `pass1_narration` into `npc_exchange.rs` beats, capped NPC-to-NPC exchange to 1 brief reaction beat (`turn_policy.lua`, `config.lua`), added shared-scene & player-first guardrails in `prompts.lua`, and routed player confusion questions (`"what is happening?"`, `"explain..."`) directly to Storyteller (`BL-27`).

### BL-31 · Story Pacing & Turn Timing Slightly Too Fast — Slow Down 25% + Give Breathing Gaps for Player Choices `[x]`
- **Reported:** *"the timing is slightly too fast re the story pacing, lets slow it down by 25% and give story gaps for player to make choices"*
- **Fix:** Slowed `presentation_timing` by ~25% in `config.lua` / `director.lua` (`dm_done_dwell_ms=6250`, `dm_speaker_dwell_ms=2500`, `min_player_bubble_dwell_ms=3000`, `max_npc_sequencing_delay_ms=15000`, `scenery_inspect_camera_ms=2500`), raised inter-beat pause `npc_exchange_breath_ms` from `300ms` to `1200ms`, capped NPC cross-talk to 1 beat (`turn_policy.lua`), and added breathing-room pacing guidance in `prompts.lua`.

### BL-32 · Player Questions & Inputs Always Take Precedence Over Story/Plot Agenda (Players Come First) `[x]`
- **Reported:** *"also the story is taking precedecen over player questions and inputs, players should coe first"*
- **Fix:** Enforced hard **PLAYER-FIRST PRIORITY** rules at the top of both `storyteller_craft_addendum` and `npc_dialogue_craft_addendum` in hot-reloadable [prompts.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/prompts.lua), paired with `BL-27` direct DM question routing and `BL-30`/`BL-31` exchange caps.

### BL-33 · Dynamic World-Clock Time Dilation (Heavy Interactions: 30m/hr, High-Pace: 15m/hr) `[x]`
- **Reported:** *"lets implement dynamic time dialation, for heavy interactions slow down time to 30 mins to the hour and in high pace sections 15 mins to an hour"*
- **Fix:** Added hot-reloadable `M.world_clock_dilation` in [config.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/config.lua) and `pace_mode` evaluation in [clock_policy.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/clock_policy.lua) (`heavy_interaction` = `2.0` game min/real min = 30m/hr; `high_pace` = `4.0` game min/real min = 15m/hr), wired live via `NarrativeDirector::set_clock_pace_mode` in [clock_ticker.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/clock_ticker.rs) and [turn_apply.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/turn_loop/turn_apply.rs).

### BL-34 · Narrative & NPC Script Feels Like Technical Writing Instead of Natural Human Dialogue `[x]`
- **Reported:** *"the script doesnt feel like dialogue or writiing and not natural enoug, feels like technical writing"*
- **Fix:** Added explicit **Natural Storytelling Voice** and **Natural Spoken Human Dialogue** directives to hot-reloadable [prompts.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/prompts.lua) banning incident-report / lab-log / legalistic disclaimer phrasing (e.g. *"I can vouch for X, not Y"*, dry gauge readouts) and directing vivid, warm, spoken human rhythm with contractions, subtext, and personality.

### BL-35 · 2.5D Multi-Layer Scene Compositor With Individual Interactive Items & Motion Layers `[ ]`
- **Idea (Next Feature Milestone):** Compose scenes from depth-sorted individual item/environment layers (`sky/far backdrop` → `water/midground` → `bg_props` → `bg_figures` → `mid_props` → `fg_figures` → `fg_occluders/overlay`) instead of flat single plates:
  - Transparent PNG or green-chroma-key prop extraction (`skiff`, `water plane`, `lantern`, `bar counter`, `cistern hatch`, `crates`, `fog veil`) cached as reusable library assets.
  - Declarative Lua-driven motion primitives (`rock`, `bob`, `sway`, `drift`, `parallax`) so water laps, skiffs rock on swells, lanterns sway, and camera zoom creates real depth parallax.
  - True item interactivity: when players open a hatch, pick up a lantern, or unmoor a skiff, that exact layer animates, swaps state, or despawns live on the TV stage.

### BL-36 · Host & Storyteller/DM Can Pause / Resume the World Clock Timer `[ ]`
- **Reported:** *"the host or the dm should be able to pause the game timer"*
- **Note:** `WorldClockPhase::Paused` already exists in `crates/df-table-host/src/narrative/clock_ticker.rs:19` (currently unused). Wire a Host `Pause / Resume clock` toggle in `More -> Host`, a DM `/admin pause clock` / `/admin resume clock` command (plus Storyteller turn pause support), and a subtle `PAUSED` state indicator on the TV world clock widget.

### BL-37 · Post-Dialogue Coherence Corrector (Async Rolling Drift Auditor & Next-Turn Re-Grounding) `[ ]`
- **Reported:** *"the dialogue must be written from the characters perspective and history but as plot devices but they must be coherent, add a post dialogue correcter in the engien to check its last couple of turns if they are make sense for the story, so we keep testing and adjusting in realtime to reduce drift and improve coherence"*
- **Architecture Plan (Zero-Latency Async Loop Alongside `CanonHarvester`):**
  1. After each turn delivers, run a lightweight bounded async **Coherence Auditor** over the last 3–4 witnessed dialogue beats + each speaking NPC's perspective/history + active story spine.
  2. Detect: (a) unanswered player questions, (b) NPCs talking past each other on different topics, (c) out-of-character/plot-device/technical tone, and (d) continuity drift against canon.
  3. Emit structured `NARRATIVE coherence_audit score=... drift=... issues=[...]` telemetry for realtime monitoring AND attach a one-shot `coherence_correction_directive` into the next turn's Pass-1 & Pass-2 facts to naturally re-ground the story and dialogue without latency penalty.

### BL-38 · Location Stability for Background Generation (Locked Tripod Camera) `[x]`
- **Reported:** *"the location needs to be stable for the background generation, it changes the view too much so its hard to stay planted"*
- **Fix:** Locked Composition background plates in [plates.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/turn_loop/plates.rs) to `CameraShot::EstablishingWide`, enabled anchor `continuity_base` edits in [render.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/scene_plate/render.rs) with an explicit locked-tripod camera continuity directive (`preserve camera angle, eye-level horizon, ground plane, and architecture`), stopped minor weather prose chatter from forcing redundant re-renders in [stage_sync.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/turn_loop/stage_sync.rs), and tightened locked-tripod framing in [prompts.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/prompts.lua).

### BL-39 · Consistent Emotional Resonance & Sprite Picking (Orrin Too Relaxed / Unpicked Emotion Sprites) `[x]`
- **Reported:** *"the emotional resonance isnt consistent, orrin is too relaxed and not stressed enough"* + *"the emotionally resonant sprints [sprites] arent being picked for the character sprites either"*
- **Fix:** Added `infer_npc_emotion_shift_from_delivery` in [v2_bridge.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/turn_loop/v2_bridge.rs) (wired into `epistemic_turn.rs`, `npc_exchange.rs`, `post_roll.rs`) so `VoiceDelivery`, `spoken_performance`, and tense `MusicMood` update NPC `emotional_state` even when the LLM omits `emotion_shift`; wired live `scene_mood` fallback reactions for `Calm` heroes and NPCs in [live_sync.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-table-host/src/narrative/storybook_stage/live_sync.rs); fixed Tier-1 fallback & speaking expressive fallback in [staging.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/staging.lua); raised `M.emotion_decay_turns = 8` in [config.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/config.lua); and added Emotional Continuity & Stakes Realism to [prompts.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/prompts.lua).

### BL-40 · Optional Companion Participation / Solo-Drive Roleplay `[x]`
- **Reported:** *"characters shouldnt need to respond, they only participate if needed and if they dont respond the just follow us or they are along for teh ride"* + *"we only Need 1 person to role play"*
- **Fix:** Added explicit Optional Companion Participation / Solo-Drive rules to both `storyteller_craft_addendum` and `npc_dialogue_craft_addendum` in [prompts.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/prompts.lua) so 1 active player drives roleplay seamlessly while silent party companions automatically follow along without blocking turns or mandatory rolls.

### BL-41 · Delete a Session From the Website Portal `[ ]`
- **Reported:** *"we need a way to delete a sessioin from the website"*
- **Next Step:** Add `DELETE /app/api/sessions/{session_id}` (or `POST /app/api/sessions/{session_id}/delete`) in `df-portal` (tearing down any running table session on `df-table-host`, purging or soft-deleting the portal session row for the owner/host with CSRF + confirmation) and a clean **Delete Session** action with confirmation modal in `df-account-app` session cards.

### BL-42 · Battle Camera Toggle (Zoomed-Out Battlefield View vs Cinematic Switching View) & Playground Level Selector `[x]`
- **Reported:** *"for the playground add a drop down list of selectable levels so I can switch"* + *"for the battle phase we need a more zoomed out battle field view and the current cinematic switching view"*
- **Fix:**
  - Added persistent `Director::set_battlefield_view` (`Focus::Battle` locked across turns & death beats with higher tactical pitch and `1.28x` zoomed-out overview distance) in [director.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battlefield/src/director.rs) and [compose.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battlefield/src/app/camera/compose.rs), wired to same-origin `df:cam:battlefield` / `df:cam:cinematic` postMessage + `B` hotkey in [input.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-battlefield/src/app/input.rs).
  - Added live **Level** `<select>` (from `/battle/levels.json`, switching into live 10v10 `warband`) and **Camera** `[Cinematic | Battlefield]` switcher right into the Playground Studio toolbar ([toolbar.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/app/toolbar.rs), [events.rs](file:///C:/Users/mreca/Desktop/dungeonfluxGame/crates/df-playground/src/app/events.rs), [battle_view.lua](file:///C:/Users/mreca/Desktop/dungeonfluxGame/assets/roleplay/scripts/battle_view.lua)).
