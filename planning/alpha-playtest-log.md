# DungeonFlux Alpha Playtest Log

Live issue tracker for internal alpha playtesting on `https://dungeonfluxdnd.com`.

## Test Environment

- **Build:** `v0.5.1` (`dd0512b4`) — live & verified
- **Host:** `https://dungeonfluxdnd.com` (`157.230.52.8`, DigitalOcean `dungeonflux-demo`)
- **Started:** `2026-12-10`
- **Active Session ID:** `876409b8c17f8e6e82b84440d40df575` (Game Code: `PJHDX4`)
- **Account:** `alpha@dungeonflux.local` (Alpha Dev — `$100.00` study balance live)

---

## Summary Index

| ID | Severity | Area | Status | Summary |
| :--- | :--- | :--- | :--- | :--- |
| `ALPHA-001` | High | TV / Media | Verified on `v0.5.1` | Signed `/s/<sid>/playground/media/*` (`tv-lobby-hall.png`, `sting-reveal.mp3`) returns **HTTP 500** |
| `ALPHA-002` | Low | Phone UI / Copy | Verified on `v0.5.1` | Hero picker input placeholder says "Enter your premise and plot points..." |
| `ALPHA-003` | Medium | Portal / Launch | Verified on `v0.5.1` | Clicking an adventure card loops on "Set up funding first" instead of launching live |
| `ALPHA-004` | Medium | TV & Phone / Browser API | Verified on `v0.5.1` | Prevent laptops/phones from sleeping during play using the Screen Wake Lock API |
| `ALPHA-005` | High | Deployment / ImageGen | Verified on `v0.5.1` | Pictures switched off at live table (`DF_IMAGERY_MODE=live` + `DF_IMAGERY_BACKEND=openai` missing from `compose.alpha.yml` / `demo.env`) |
| `ALPHA-006` | High | TV UI / Legal Footer | Verified on `v0.5.1` | Remove SRD 5.2.1 attribution text from the live TV screen (move to Credits/Settings + website/account footers) |
| `ALPHA-007` | High | TV UI / Fullscreen Layout | Verified on `v0.5.1` | TV lobby does not fill the entire screen (aspect-ratio letterboxing / black bars on non-16:9 screens) |
| `ALPHA-008` | High | Billing / Session Pool | Verified on `v0.5.1` | Clicking "Add $5 to session pool" in lobby returns HTTP 409 (`the table did not take that yet; try again`) |
| `ALPHA-009` | Low | Phone UI / Legal Footer | Verified on `v0.5.1` | Remove SRD 5.2.1 attribution footer from the live in-game phone screen too (keep in Credits/Settings & website/account footers) |
| `ALPHA-010` | High | Audio / TTS / Music | Verified on `v0.5.1` | No TTS narration or lobby background music (`release_defaults` boots with `tts=false`, `stt=false`, `music=false` + media route returns HTTP 500) |
| `ALPHA-011` | High | ImageGen / Runtime Gate | Verified on `v0.5.1` | Game should block starting/continuing in live play when image generation is disabled or unavailable |
| `ALPHA-012` | Medium | Phone UI / Navigation | Fixed in `v0.5.2` | No way to go back between selecting a hero, creating a new hero, and the ready lobby without leaving the table |
| `ALPHA-013` | Medium | Phone / Portal Join UX | Fixed in `v0.5.2` | Add a camera QR-code scanner option on the room-code join screen so players can scan the TV QR code instead of typing it manually |
| `ALPHA-014` | High | Look Studio / Error Copy | Fixed in `v0.5.2` | `InsufficientPool` during Look Studio returns `502` / `"your words could not be read just now; try again"` AND caches/replays the failure even after top-up |
| `ALPHA-015` | High | Look Studio / Custom Prompts | Fixed in `v0.5.2` | Look Studio drops/ignores custom appearance text (`changes=0`) when tapping Render/Refine instead of faithfully forwarding custom visual descriptions and tune-ups to imagegen |
| `ALPHA-016` | Medium | Look Studio / Media Signing | Fixed in `v0.5.2` | `ref-1.png` / `ref-2.png` requested unsigned right after `IMAGEGEN stored` (`HOST media_refused reason=unsigned` → HTTP 404) |
| `ALPHA-017` | High | TV Audio / TTS Queue | Fixed in `v0.5.2` | Double DM TTS plays simultaneously (`voice-1.mp3` and `voice-2.mp3` overlap on TV because voice cues fire immediately without a sequential voice queue) |
| `ALPHA-018` | Medium | Observability / Logging | Fixed in `v0.5.2` | Multi-session game logs lack `session_id`, `ENGINE wire_view` spams ~60% of stdout, `dungeonflux-alpha-portal` emits 0 stdout logs, and `HOST media_refused` omits filename |
| `ALPHA-019` | High | Story / Opening Scene Plate | Fixed in `v0.5.2` | Opening scene (`narrative.rs`) never triggers `ImageGenerator` to render the scene plate — hardcodes `tv-lobby-hall.png` over `painters_day.json` so the display plate stays empty |
| `ALPHA-020` | Blocker | Story / DM Turn Loop | Fixed in `v0.5.2` | **No autonomous DM/Storyteller turn loop runs in production** after `open_opening_scene`: player actions (`SEAT said`) sit unconsumed in `seats().talk()` and TV stays stuck on `"<Hero> is acting..."` forever |
| `ALPHA-021` | High | Phone Audio / STT | Fixed in `v0.5.2` | Ensure phone microphone Speech-to-Text (STT) works end-to-end in live sessions (HTTPS mic capture, `/s/<sid>/...` route, provider credentials, Deepgram `mip_opt_out=true`, session spend billing) |
| `ALPHA-022` | Blocker | Multi-Session Traffic & Timeouts | Fixed in `v0.5.2` | `bounded_requests` treats all `/s/<sid>/...` requests as unauthenticated (`429` on same Wi-Fi) and `deadline_of` misses `/s/<sid>` prefix (`504` at 30s on AI turns/Look/STT/Rolls) |
| `ALPHA-023` | Blocker | Dice / Roll Tab (Production) | Fixed in `v0.5.2` | Entire Roll tab & all DM-called rolls return `400 ChecksNotStarted` in production because `app.set_check_rolls` is never initialized in `start_studio` |
| `ALPHA-024` | Blocker | Multi-Player gRPC WebSockets | Fixed in `v0.5.2` | 3+ phones on same Wi-Fi hit `429` on `WatchFrame`/`WatchSeat` WS because server never sets `df_seat_key` cookie |
| `ALPHA-025` | Blocker | Multi-Session File Isolation | Fixed in `v0.5.2` | Concurrent `/s/<sid>` sessions share `story.json`, `personas/`, and `voices.json` under global `assets/` |
| `ALPHA-026` | High | Spellcasting (Production) | Fixed in `v0.5.2` | `cast_consumer_ready()` hardcoded to `cfg!(feature = "dev-surfaces")` — hides all Cast / Cast as ritual buttons in production |
| `ALPHA-027` | High | In-Game `More` Menu Controls | Fixed in `v0.5.2` | No in-game `"Add $5 to session pool"`, `"Leave the table"`, or audio mute button once play starts (only shown in Lobby) |
| `ALPHA-028` | High | Host Pause & Save (Production) | Fixed in `v0.5.4` | `"Pause & save"` in-game returns `409 NothingToContinue` in standalone production sessions |
| `ALPHA-029` | Medium | Dice RNG Seed | Fixed in `v0.5.2` | `start_standalone_engine` uses hardcoded `DEV_DICE_SEED` instead of OS CSPRNG entropy |
| `ALPHA-030` | Blocker (Battle) | 3D Combat `/s/<sid>/battle` | Open | Battle iframe URLs omit `/s/<sid>` prefix, `compose.alpha.yml` doesn't run `df-battle`, and battle proxy needs session-scoped routing |
| `ALPHA-031` | Medium | Session Lifecycle / Cleanup | Fixed in `v0.5.2` | Add Host **"End session"** action (API + dashboard/in-game button) to cleanly kill older/unused sessions and free `SessionRegistry` slots + idle session eviction |
| `ALPHA-032` | Medium | Look Studio / Small & Large Poses | Fixed in `v0.5.4` | `poses.json` only defines `"medium"` (`pose-medium.png`), so Small species (Gnome, Halfling) show `"The table has no picture of the body for your hero's size yet"` and cannot render portraits |
| `ALPHA-033` | Medium | Look Studio / Over-Strict Pre-Filter | Fixed in `v0.5.4` | `judge_look` (`look/jev.rs`) over-classifies harmless celebrity-inspired looks (e.g. `"Bob Marley"`) as `category=unsupported` (`LOOK held`) before reaching imagegen |
| `ALPHA-034` | High | TV Audio / Autoplay Unlock UX | Fixed in `v0.5.4` | Browser autoplay policy silently blocks `voice-*.mp3` & lobby music on TV if user hasn't clicked the TV page yet — show a clear `"Click anywhere to enable sound"` banner and resume/replay pending voice clip on click |
| `ALPHA-035` | Medium | Look Studio / Spend Efficiency | Fixed in `v0.5.4` | Switching to a new hero while an abandoned hero's background portrait pack (`head-2`, `ready-2`) is still rendering does not cancel those jobs (`$0.45` wasted) |
| `ALPHA-036` | High | Scene Plates / Character Refs & Style | Fixed in `v0.5.4` | `narrative/scene_plate.rs` generates text-only scenes without attaching seated heroes' `ref-*.png` / portrait reference sheets (`count=0`) and invented a generic fantasy prompt instead of using DungeonFlux's existing `persona/plate.rs` house art style & character-reference pipeline |
| `ALPHA-037` | High | Audio / Tempo Engine Stuck on Lobby Table | Fixed in `v0.5.4` | `open_opening_scene` (`narrative.rs:527`) never loads an adventure music table (`lobby.music.json` stays loaded forever), and `NarrativeSignal` sends `kind="scene_change"` which doesn't exist in `lobby.music.json` — `tempo.signal(...)` returns `Err(UnknownImpulse)` and `let _ =` silently drops it, so Tempo decays back to `lobby-gathering` mid-game. Need an `adventure.music.json` table loaded on game start + mood/tension/scene impulses from `turn_loop.rs` |
| `ALPHA-038` | Low | Networking / Polling ETag | Fixed in `v0.5.4` | `GET /play/seat/view` and `/play/seat/pages` return HTTP `200` every ~2s (`not_modified=0`, ~730 KB/min) instead of `304 Not Modified` |
| `ALPHA-039` | High | Phone Audio / ElevenLabs STT 403 | Fixed in `v0.5.4` | `df-providers/src/speech_adapter.rs` unconditionally sends `?enable_logging=false` (Enterprise-only ZRM) on ElevenLabs `/v1/speech-to-text`, causing `403 ("Only users from the enterprise or trial tier can use ZRM mode")` — gate on `DF_ELEVENLABS_ZRM=true` (default off) or use OpenAI/Deepgram ZDR STT |
| `ALPHA-040` | High | TV Presentation / SAM3 + NPC Voices | Fixed in `v0.5.4` | Production `turn_loop.rs` only emits 3rd-person DM narration (`SceneChange::Narration` + narrator voice) instead of running SAM3 scene scan (`locate`) + speaking NPC lines in 1st-person with dedicated NPC voices & SAM3 character highlight/callout layers on TV |
| `ALPHA-041` | Medium | Privacy / Nginx Audio Buffering | Fixed in `v0.5.4` | Nginx wrote 108–165 KB raw STT audio uploads to `/var/lib/nginx/body/*` temp files (`client_body_buffer_size` too small) — set `client_body_buffer_size 2m;` so raw audio stays strictly in RAM |
| `ALPHA-042` | High | Dice / DM-Called Rolls (`turn_loop`) | Fixed in `v0.5.4` | `turn_loop.rs` turns `roll_request` into a plain-text suggestion card (`"I attempt the Wisdom (Perception) check..."`) instead of creating a real `PendingRoll` via `app.check_rolls()` so the phone shows the interactive Roll button, rolls a real d20 on TV, and resolves pass/fail mechanically |
| `ALPHA-043` | High | Scene Plates / Update Cadence | Fixed in `v0.5.4` | `turn_loop.rs` only renders a new scene plate when LLM sets `render_scene_plate: true` (`turns 2–5` all `plate=false`) — has no visual refresh schedule/cadence or edit-from-previous-plate continuity for NPC arrivals & dramatic beats |
| `ALPHA-044` | Blocker | Dice / Manual Roll Tab (`seat_roll`) | Fixed in `v0.5.4` | `POST /play/seat/roll` returns HTTP `400` (`PERSONA refused verb=seat_roll error=bad_request`) immediately after `check_judge` approves `required=true` because `prepare_wording` in `persona/check/flow.rs:202` calls `load_persona(&app, "hero-1")`, which fails for created player heroes (they have derived sheets, not `personas/hero-1.json`) — should fall back to `request.judge.sheet.name` + log detailed failure cause |
| `ALPHA-045` | Medium | Scene Plates / Cost & Observability | Fixed in `v0.5.4` | Starting a new turn scene plate (`job=5` on Turn 18) does not cancel the in-flight previous plate (`job=4` on Turn 17), burning `$0.20` and silently discarding it without a `plate_discarded` log; also `SPEECH synthesized` omits `voice_id` so logs can't distinguish NPC vs Storyteller voices |
| `ALPHA-046` | Blocker | Rules / Combat & Attack Resolution (`turn_loop`) | Fixed in `v0.5.4` | Saying "I slash them" logged `NARRATIVE roll_suggested seat=2 ability="Melee weapon attack with table knife" dc=12` with zero attack roll, zero AC check, zero damage roll, and zero combat trigger because `turn_loop.rs` bypasses `rules_gate` and `app.check_rolls()` completely instead of resolving SRD 5.2.1 attacks, damage dice, HP, and encounter transitions mechanically |
| `ALPHA-047` | Low | Observability / Provider Quota Classification | Fixed in `v0.5.4` | OpenAI HTTP `429 insufficient_quota` (out of billing credits) is misclassified as `cause=rate_limited` -> `TEXT unavailable reason=configuration` -> `NARRATIVE turn_failed reason=no_answer` while dropping the upstream error code |
| `ALPHA-048` | High | Prod vs Dev Parity / Story Mode Chooser | Fixed in `v0.5.4` | `seat/adventure.rs:372` gated `HostStep::Kind` (Free Roam vs Story chooser, sampler, rolled plots, custom prompt stories) behind `cfg!(feature = "dev-surfaces")`, forcing production hosts into `FreeRoam` |

---

## Issues

### `ALPHA-001` — Signed `/s/<sid>/playground/media/*` returns HTTP 500 (`tv-lobby-hall.png`, `sting-reveal.mp3`)
- **Severity:** High (blocks all TV/phone images & audio cues)
- **Area:** TV & Phone media serving (`crates/df-table-host/src/media_library.rs` / `media_links.rs`)
- **Status:** Open
- **Observed:** Both `GET /s/<sid>/playground/media/tv-lobby-hall.png?ml=...` and
  `GET /s/<sid>/playground/media/sting-reveal.mp3?ml=...` carried valid HMAC `?ml=` tokens (so
  signing succeeded), yet the server answered **HTTP 500** for both files.
- **Next Step:** Inspect `df-table` error logs (`PLAYGROUND file_unreadable` / `media_file`) and
  `crates/df-table-host/src/media_library.rs` to see why signed media requests throw 500 inside the
  container (likely `read_only: true` / `media_file` path or metadata check).

### `ALPHA-002` — Wrong placeholder text on phone hero-picker input
- **Severity:** Low (UX / copy)
- **Area:** Phone client (`/s/<session_id>/play`) — `df-playground` hero selection screen
- **Status:** Open
- **Observed:** On the **"Your hero"** screen (`No heroes yet`), the input labeled
  `PASSPORT CODE, NEW HERO NAME, OR ACCOUNT ID` displays placeholder text
  `"Enter your premise and plot points (one per line)..."`, which belongs to custom story
  generation rather than hero creation/import.
- **Expected:** Placeholder should match the label (e.g., `"Enter a hero name or passport code..."`)
  and use a single-line input rather than a tall multi-line textarea.

### `ALPHA-003` — Adventure card "Play" flow stalls on "Set up funding first" in alpha
- **Severity:** Medium (onboarding / launch flow)
- **Area:** Account portal (`/app/dashboard` → `/app/launcher/new` → `/app/sessions/<id>/lobby`)
- **Status:** Open
- **Observed:** Clicking **Play** on an adventure card (e.g. *The Charter Beneath the Hill*) creates
  a portal session and opens `/app/sessions/<id>/lobby` with
  `"Waiting for the sponsor's funding approval"` / `"Set up funding first"`, whereas clicking
  **Start live session** on `/app/dashboard` immediately mints and opens a playable
  `/s/<session_id>/tv` + `/s/<session_id>/play` session.
- **Expected:** In single-host alpha mode, clicking **Play** on any adventure card should launch
  directly into a session-scoped live table (or present a clear 1-click funding approval + launch
  path without stalling).

### `ALPHA-004` — Prevent laptops and phones from sleeping during sessions (Screen Wake Lock API)
- **Severity:** Medium (live playability)
- **Area:** TV & Phone (`df-playground` / `df-battlefield` browser clients)
- **Status:** Open
- **Observed:** Laptops displaying the TV screen (`/s/<session_id>/tv`) and player devices
  (`/s/<session_id>/play`) can dim or enter OS power-saving / sleep mode while idle between turns
  or during long narration/cutscenes.
- **Expected:** Acquire a browser Screen Wake Lock (`navigator.wakeLock.request("screen")`) when
  the TV or phone client is active (with automatic re-acquisition on `visibilitychange` when the
  tab returns to visible, release on unload/session end, and graceful fallback if unsupported or
  blocked by browser policy).

### `ALPHA-005` — Pictures switched off at live table (hero portraits / scene plates disabled)
- **Severity:** High (core feature disabled in live alpha)
- **Area:** Deployment / ImageGen (`deploy/demo/compose.alpha.yml`, `/etc/dungeonflux/demo.env`)
- **Status:** Open
- **Observed:** During hero creation on `/s/<session_id>/play`, the Look Studio displays:
  `"Pictures are switched off at this table, so your hero has no portrait yet."`
  (`NoPicture::ServiceOff` in `crates/df-table-host/src/look/studio.rs:477`).
- **Root Cause:** `DF_OPENAI_API_KEY` and `/var/lib/dungeonflux-table/playground/look/{poses,studio}.json`
  are already present on `157.230.52.8`, but `DF_IMAGERY_MODE=live` and
  `DF_IMAGERY_BACKEND=openai` are not set in `/etc/dungeonflux/demo.env` or
  `deploy/demo/compose.alpha.yml`, so `ImageGenerator::from_environment()` falls back to
  `DisabledBackend`.
- **Expected:** Alpha/production compose config should default live image generation on
  (`DF_IMAGERY_MODE=live`, `DF_IMAGERY_BACKEND=openai`) whenever an OpenAI key is configured, and
  we should also ensure `poses.json` base pose files are verified present.

### `ALPHA-006` — Remove SRD 5.2.1 attribution text from the live TV screen
- **Severity:** High (visual polish on TV)
- **Area:** TV UI (`crates/df-playground/src/view/tv.rs`, `assets/playground/theme.css`)
- **Status:** Open
- **Observed:** The verbatim SRD 5.2.1 CC-BY-4.0 notice renders at the bottom of `/s/<session_id>/tv`
  below the TV canvas, looking out of place on a living-room television display and eating vertical
  screen space.
- **Expected:** Remove the visible SRD attribution footer from the live TV canvas completely.
  Preserve the exact verbatim SRD 5.2.1 CC-BY-4.0 attribution notice in the in-app Credits/Settings
  screen, the phone/account portal footer, and the public website legal footer so CC-BY-4.0
  compliance stays intact without cluttering the TV screen.

### `ALPHA-007` — TV lobby does not fill the entire viewport (aspect-ratio letterboxing)
- **Severity:** High (TV presentation / layout)
- **Area:** TV UI (`assets/playground/theme.css` `.tv-role`, `.stage-wrap`, `.tv-stage`)
- **Status:** Open
- **Observed:** The TV screen is constrained to a rigid `16 / 9` aspect ratio (`max-width` /
  `aspect-ratio: 16 / 9`), leaving black bars / margins and uneven framing on laptops and
  non-16:9 displays instead of filling the full viewport edge-to-edge.
- **Expected:** The TV lobby and live TV screen should fill `100vw × 100vh` cleanly edge-to-edge
  with full-bleed backdrop scaling (`object-fit: cover`), responsive centering for UI panels/seat
  cards, and zero black borders or scrollbars on TVs and laptops.

### `ALPHA-008` — "Add $5 to session pool" in lobby fails with HTTP 409
- **Severity:** High (player funding flow)
- **Area:** Billing / Session Pool (`POST /s/<sid>/play/seat/pool/contribute`)
- **Status:** Open
- **Observed:** Clicking **Add $5 to session pool** in the ready lobby returned `HTTP 409` with
  `/play/seat/pool/contribute: refused: the table did not take that yet; try again`.
- **Expected:** Contributing $5 to the Shared Session Compute Authorization in the lobby should
  succeed and immediately update the displayed session pool balance.

### `ALPHA-009` — Remove SRD 5.2.1 attribution text from live in-game phone screen
- **Severity:** Low (mobile UI polish)
- **Area:** Phone UI (`crates/df-playground/src/view/phone.rs`)
- **Status:** Open
- **Observed:** The SRD 5.2.1 attribution footer also sits below the live Story/Act/Talk/Roll/More
  navigation bar on the in-game phone screen (`/s/<sid>/play`), adding unwanted scroll below the
  bottom nav bar.
- **Expected:** Keep the verbatim SRD 5.2.1 notice in Settings/Credits and website/account legal
  footers, not underneath the live phone gameplay nav bar.

### `ALPHA-010` — No TTS narration or lobby background music in live sessions
- **Severity:** High (core atmosphere & narration experience)
- **Area:** Audio / TTS / Music (`df-table-host` `release_defaults` + `ALPHA-001` media 500)
- **Status:** Open
- **Observed:** No background music plays in the lobby and no TTS narration plays once the game
  starts.
- **Root Cause (two issues):**
  1. `df-table` boots in production with `PLAYGROUND settings_restored source=release_defaults ...
     tts=false stt=false sound=true music=false volume=80` — TTS, STT, and Music all default to
     disabled in release builds.
  2. Even for enabled sound cues (`sting-reveal.mp3`), `GET /s/<sid>/playground/media/*?ml=...`
     currently returns `HTTP 500` (`ALPHA-001`), silencing every audio clip too.
- **Expected:** Enable TTS, STT, and Music by default in live/alpha sessions (with user volume/mute
  controls + browser autoplay unlock gesture) and fix the `/s/<sid>/playground/media/*` 500 error.

### `ALPHA-011` — Block starting/continuing live play when image generation is disabled or unavailable
- **Severity:** High (product integrity / fail-closed live gate)
- **Area:** ImageGen / Look Studio / Session Start (`df-table-host`)
- **Status:** Open
- **Observed:** When image generation is off (`DisabledBackend` / `NoPicture::ServiceOff`), the
  game still allows players to lock in text-only characters and launch a live session without hero
  portraits or scene artwork, making the visual tabletop experience pointless.
- **Expected:** In live/hosted deployments (outside explicit headless/unit test modes), refuse to
  boot/accept new sessions or block proceeding past hero creation / game start when image
  generation is disabled or misconfigured, surfacing a clear service-unavailable status rather than
  degrading into a text-only session.

### `ALPHA-012` — Cannot go back between selecting a hero and creating a new hero without leaving the table
- **Severity:** Medium (Phone UI / lobby navigation)
- **Area:** Phone client (`/s/<session_id>/play`) — `df-playground` hero picker / creation / ready screens (`crates/df-playground/src/seat/screen.rs`, `crates/df-playground/src/look/studio.rs`, `crates/df-playground/src/app/look.rs`)
- **Status:** Open
- **Observed:** Once a player selects a character (or enters hero creation), there is no way to navigate back to switch between selecting an existing character and creating a new character without leaving the table entirely.
- **Expected:** Provide clear Back / Switch Hero navigation between the ready lobby, hero selection screen, and new-hero creation flow while keeping the player seated at the table.

### `ALPHA-013` — Add in-app camera QR scanner option on the room-code join screen
- **Severity:** Medium (Phone / Portal join UX)
- **Area:** Room-code join screen (`df-playground` join screen & `df-account-app` `/app/join`)
- **Status:** Open
- **Observed:** On the room-code entry screen, players must manually type the 6-character room code even though the TV displays a scannable QR code.
- **Expected:** Provide a **"Scan QR code"** button on the room-code screen that opens the player device's rear camera (`getUserMedia({ video: { facingMode: "environment" } })`), decodes the TV QR code (extracting the session join URL or room code), and joins the table automatically—with clean camera permission handling and manual-entry fallback.

### `ALPHA-014` — Empty session pool surfaces confusing `"your words could not be read just now; try again"` error in Look Studio
- **Severity:** Medium (Look Studio / billing UX)
- **Area:** Look Studio (`crates/df-table-host/src/look/request.rs`, `crates/df-table-host/src/look/studio.rs`)
- **Status:** Open
- **Observed:** When a player is in a session with `$0.00` in the session compute pool (e.g., an unfunded guest session after a container restart) and tries to refine/describe a hero in Look Studio, `SPEND refused kind=text ... reason=InsufficientPool { balance_micro_usd: 0 }` maps to generic `LookError::TextService` -> `"your words could not be read just now; try again"`, giving the user no clue that the session pool is empty.
- **Expected:** Propagate `InsufficientPool` cleanly so the phone displays an actionable message (e.g., `"The session compute pool is empty — add credit in the lobby to continue."`) instead of `"your words could not be read just now; try again"`.

### `ALPHA-015` — Look Studio ignores/drops custom appearance text (`changes=0`) on hero generation & tune-ups
- **Severity:** High (Look Studio core UX)
- **Area:** Look Studio (`crates/df-playground/src/app/look.rs`, `crates/df-playground/src/look/studio.rs`, `crates/df-table-host/src/look/studio.rs`)
- **Status:** Open
- **Observed:** Server logs on live alpha showed `LOOK refine seat=2 version=1 parent=none changes=0` and `version=2 parent=none changes=0` (`prompt_chars=467` vs `469`). Text typed into `"Details in your words"` (`WORDS_FIELD_ID`) is ignored when tapping Render/Refine unless `"Read details"` is tapped first, and `REFINE_PROMPT_FIELD_ID` is hidden until a version is already kept — so custom player appearance instructions are frequently dropped silently.
- **Expected:** Always read and forward any non-empty custom appearance / tune-up text directly into the image generation prompt (on both initial render and tune-ups), respecting all player visual choices faithfully (within Stripe AUP / provider safety boundaries prohibiting NSFW nudity and hate symbols, and surfacing a clear refusal message if an upstream provider rejects a prompt rather than silently ignoring it).

### `ALPHA-016` — Reference sheet thumbnail returns 404 on locked-in Look Studio screen
- **Severity:** Low (UI polish / media signing)
- **Area:** Look Studio (`crates/df-playground/src/look/studio.rs` / `crates/df-table-host/src/look/routes.rs`)
- **Status:** Open
- **Observed:** Immediately after clicking **Lock in**, the `"Your hero, to open full screen"` strip showed a broken image icon for `Reference sheet` because `GET /s/<sid>/playground/media/ref-2.png` was requested without a signed `?ml=` query parameter (returning HTTP 404).
- **Expected:** Sign `ref-*.png` links alongside `look-*.png` links (or show a `"Making..."` placeholder tile until the reference sheet exists and is signed).

### `ALPHA-017` — Double DM TTS plays simultaneously (overlapping `voice-*.mp3` narration clips on TV)
- **Severity:** High (audio experience / narration intelligibility)
- **Area:** TV Audio Playback (`crates/df-playground/src/audio.rs` / `df-table-host` speech cue pacing)
- **Status:** Open
- **Observed:** Immediately after starting the game, the server emitted `voice-1.mp3` (202 chars, `cue=2`, `rev=48`) and 1.1 seconds later emitted `voice-2.mp3` (431 chars, `cue=3`, `rev=49`) via `PLAYGROUND sound`. The TV audio player started both `<audio>` clips immediately without queuing, causing two DM voices to speak over each other at once.
- **Expected:** Route TTS/voice clips (`voice-*.mp3` or a dedicated narration/voice channel) through a strict **sequential FIFO playback queue** on the TV so each spoken line finishes cleanly before the next starts (keeping short SFX stings like `sting-reveal.mp3` independent from voice queuing).

### `ALPHA-018` — Production logging & observability blind spots (from live log monitor)
- **Severity:** Medium (operations & debugging)
- **Area:** `df-table-host`, `df-portal`, and nginx logging (`deploy/demo/`)
- **Status:** Open
- **Observed:** Live Playtest Log Monitor found:
  1. Multi-session game logs (`SEAT`, `LOOK`, `TEXT`, `IMAGEGEN`, `SPEND`, `SPEECH`, `TEMPO`, `HOST media_refused`) omit `session_id`, making concurrent sessions indistinguishable on stdout.
  2. `dungeonflux-alpha-portal` emits **0 lines** to container stdout/stderr (`docker logs dungeonflux-alpha-portal` is empty).
  3. `ENGINE wire_view` logs every ~2s per seat even on unchanged revisions (~60% of container stdout noise).
  4. `HOST media_refused reason=unsigned` omits `session_id`, filename, and status code.
  5. Nginx `dungeonflux.access.log` omits timestamps.
- **Expected:** Tag per-session game logs with `session=<id>`, throttle unchanged `ENGINE wire_view` logs, emit structured request/startup/error logs to stdout from `df-portal`, include filename/session in `HOST media_refused`, and include ISO timestamps in nginx access log format.

### `ALPHA-019` — Opening scene never generates a scene plate (display plate stays empty after Start)
- **Severity:** High (core visual tabletop experience)
- **Area:** Opening scene presentation (`crates/df-table-host/src/narrative.rs:444-477`, `crates/df-table-host/src/persona/plate.rs`)
- **Status:** Open
- **Observed:** After clicking **Start the game**, the Storyteller announced `"A Wager Beneath Summer Lanterns"` at `"The Hearth & Hound Tavern"`, but `IMAGEGEN` was **never called** for the opening scene — `narrative.rs:447` hardcoded `OPENING_BACKDROP` (`tv-lobby-hall.png`) on top of `painters_day.json`, leaving the TV display plate empty instead of rendering the opening scene artwork with the party/location.
- **Expected:** On game start (`open_opening_scene`), immediately kick off live scene-plate image generation for the opening location & party (showing a crisp loading state / stand-in until the generated plate lands, then swapping the live `TvBackdrop` plate automatically once rendered — and continuing to generate/update scene plates on scene transitions and actions).

### `ALPHA-020` — No autonomous DM/Storyteller turn loop runs in production after opening scene (stuck on `"<Hero> is acting..."`)
- **Severity:** **Blocker** (gameplay cannot advance past turn 1)
- **Area:** Production DM / Storyteller turn runner (`crates/df-table-host/src/narrative.rs`, `crates/df-table-host/src/seat/routes.rs`, `crates/df-table-host/src/seat.rs`, `crates/df-table-host/src/persona/story_next.rs`, `crates/df-table-host/src/persona/plate.rs`)
- **Status:** Open
- **Observed:** After clicking **Start the game**, `narrative.rs` ran the opening intro + `open_opening_scene` (`ask=1796962814932`) and exited. When Seat 2 submitted an action (`SEAT said seat=2 kind=answer ask=1796962814932 chars=58`), `seat/routes.rs` queued the message in `seats().talk()` and showed `"<Hero> is acting..."` on TV — and nothing ever consumed it. `seats().next_line()` is currently only polled by dev CLI routes (`seat/routes/dev.rs:217`), not by an in-process Storyteller task in standalone/production `df-table`.
- **Expected:** When a live session transitions from lobby to play (`open_opening_scene`), spawn a bounded per-session **autonomous Storyteller / DM loop** that:
  1. Generates and pushes the live opening scene plate (`ALPHA-019`),
  2. Listens on `seats().next_line(...)` for every player action/dialogue/roll (handling both single-player and multi-player turns cleanly without deadlocking),
  3. Runs the LLM Storyteller + SRD 5.2.1 rules/reality gate + dice roll calls when needed (billed through the session spend pool),
  4. Renders/updates the live TV scene plate (`ImageGenerator`) when the scene/composition changes,
  5. Speaks the Storyteller's response via ElevenLabs TTS (queued sequentially per `ALPHA-017`), updates the TV narration + Story log + Tempo music, clears the `"<Hero> is acting..."` spinner, and posts the next `Ask` to the active player(s).

### `ALPHA-021` — Phone Speech-to-Text (STT) microphone end-to-end in live sessions
- **Severity:** High (core tabletop hands-free voice input)
- **Area:** Phone STT (`crates/df-playground/src/**`, `crates/df-table-host/src/speech/**`, `crates/df-table-host/src/seat/routes.rs`, `/etc/dungeonflux/demo.env`)
- **Status:** Open
- **Observed:** Requested during alpha playtest to ensure voice input from player phones works reliably in live HTTPS `/s/<sid>/play` sessions.
- **Expected:** Tapping/holding the mic button on the phone captures audio cleanly (`getUserMedia({ audio: true })` + `MediaRecorder`), posts to the session-scoped STT endpoint, transcribes via the configured STT provider (passing `mip_opt_out=true` on Deepgram per `AGENTS.md`, discarding raw audio immediately with zero biometric voiceprints, billing the session compute pool), and populates/submits the transcribed words smoothly.

---

## Log Entry Template

```markdown
### `ALPHA-NNN` — Short title
- **Severity:** Blocker | High | Medium | Low
- **Area:** TV | Phone | Portal | Story/DM | 3D Battle | Voice/Audio | Billing
- **Status:** Open
- **Observed:** What happened (URL, screen, action taken, error text).
- **Expected:** What should have happened.
```
