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
| `ALPHA-049` | High | Session Persistence / Host Claim Across Restart | Fixed in `v0.5.5` | Persisted `host_seat` atomically in `seat-book.json` (`seat/book.rs`, `seat.rs`, `seat/routes.rs`) and restored automatically on session boot (`sessions.rs::ensure_lobby_open`) |
| `ALPHA-050` | High | ImageGen / Codex CLI Latency & Opaque `cause=interrupted` | Fixed in `v0.5.5` | Lean `codex app-server` flags (15 unused tools disabled, `image_generation` + `code_mode_host` preserved), env-configurable `DF_IMAGERY_CODEX_ARGS` / `DF_IMAGERY_CODEX_EFFORT`, non-contradictory relay prompt, early-settle on `item/completed`, typed `GenerationFailed`/`ModerationBlocked`/`LostOutput { detail }` diagnostics + `detail=` logging, 1 safe `NoArtifact` retry, and parallel Look Studio post-`Sheet` pack (`DF_LOOK_PACK_PARALLEL`, default `2`) |
| `ALPHA-051` | Medium | Multi-Session / Cross-Session Saved Heroes | Fixed in `v0.5.5` | Added `<playground_root>/accounts/<account_id>/{heroes,media}/` mirror synced automatically on hero save/rename/delete and imported on `seat_account` / `GET /play/heroes` |
| `ALPHA-052` | High | Audio / Adventure Music Tracks Not Prepared | Fixed in `v0.5.5` | Added non-blocking guarded background music preparation (`DF_ADVENTURE_MUSIC_PREPARE`, default `true`) in `load_adventure_music_table` so `adventure-*.mp3` tracks compose/reuse and begin playback automatically |
| `ALPHA-053` | Medium | Audio / TTS Pacing Too Slow (+20% Speed) | Fixed in `v0.5.5` | Added env-configurable `DF_TTS_SPEED` (default `1.2`, clamped `0.7..=1.2`) sent in ElevenLabs `voice_settings.speed` (`df-providers`) and scaled voiced narration clear dwell timing (`df-table-host/src/state.rs`) |
| `ALPHA-054` | Medium | Phone UI / STT Cancel & Input Clear | Fixed in `v0.5.5` | Added generation-guarded one-tap **Cancel** during STT request/record/transcribe (discarding late responses) and inline **Clear (`×`)** button inside the `"Say or do something"` input field (`df-playground`) |
| `ALPHA-055` | High | Story / Player Agency & Location-Arrival Beat Pacing | Fixed in `v0.5.5` | Enforced anti-puppeteering & distinct location-arrival beats in `STORYTELLER_TURN_INSTRUCTION` plus `should_defer_arrival_npc` so entering a new location renders the room and hands control back instead of auto-launching NPC monologues over the previous backdrop |
| `ALPHA-056` | Medium | Audio / NPC & Player Voice Gender Casting | Fixed in `v0.5.5` | Added `VoiceGender` (`Female`/`Male`/`Neutral`), `voice_gender_from_presentation`, and `Speech::speak_as_with_gender` wired from `turn_loop.rs`, matching ElevenLabs catalog gender metadata + safe gender fallback lists and re-casting mismatched persisted voices once |
| `ALPHA-057` | Blocker | TV Presentation / Free Roam NPCs Bypass SAM3 Bubbles & Thinking Cues | Fixed in `v0.5.5` | Threaded `scene_npcs` (`[{name, look, voice_gender}]`) into `build_identify_candidates` so SAM3 anchors Free Roam NPCs, added structured `CueKind::Thinking` while generating replies, and cleared DM narration box before `SpeakerShot` + `CueKind::Speaking` |
| `ALPHA-058` | High | Session Persistence / Resume Active Play Across Restarts | Fixed in `v0.5.5` | Added atomic `<players_dir>/live-state.json` checkpointing (`seat/live_state.rs`) updated on opening, every turn, and every plate ready, and automatic restore + `NarrativeDirector::resume_from_checkpoint` on session boot (`sessions.rs`) |
| `ALPHA-059` | Medium | Scene Plates / Time-Based Refresh Interval (`60s`) | Fixed in `v0.5.5` | Added env-configurable `DF_SCENE_PLATE_INTERVAL_SECS` (default `60`, `0` disables) tracked via `PlateSlot::elapsed_since_last_plate` without overlapping in-flight renders |
| `ALPHA-060` | Medium | TV Presentation / Scene Plates Pillarboxed Instead of Filling Frame | Fixed in `v0.5.5` | Raised `COVER_TOLERANCE_PERCENT` (`5.0` → `28.0`) so `1536×1024` (`3:2`) plates fill the TV frame via `Fit::Cover`, and synced live `.tv-stage` dimensions into `PlateFit` on mount/resize so SAM masks, outlines, bubbles, and camera targets stay pixel-locked across any viewport ratio |
| `ALPHA-061` | Low | TV Presentation / Subtle Flowing Haze Animation on Pills & Brand | Fixed in `v0.5.5` | Added slow, non-distracting ambient gradient flow and breathing glow to `.kit-halo` / `.kit-halo-ring` / `.kit-bloom-ring` and `.kit-brand` in `assets/playground/kit.css` |
| `ALPHA-062` | High | Story & Scene Plates / Atomic Threshold-Arrival Staging vs. Storyteller World Authority | Fixed in `v0.5.6` | Added `ArrivalMode` (`none|voluntary|forced`), `PartyStaging` (`Threshold | InZone | ForcedEvent`), and deterministic `enforce_arrival_staging` in `turn_loop.rs` so the Storyteller retains 100% authority on forced/surprise events (`ForcedEvent`) while voluntary arrivals stand at the entrance threshold instead of auto-seating or initiating dialogue |
| `ALPHA-063` | High | Story & Scene Plates / Canonical Narrator Room Blueprint & Persistent Room State for Visual Consistency | Fixed in `v0.5.6` | Added write-once `RoomBlueprint` (`architecture`, `lighting`, `palette`, `entry_threshold`, fixed `zones` with `ScreenPosition`) + mutable `RoomState` (`party_staging`, `occupants`, `state_changes`) on `PlaceNode` (`world/atlas.rs`), deterministic `build_room_plate_prompt`, `$0 / <100ms` cached backtracking (`restore_cached_plate`), and Living Atlas Phase 1B phone map graph + `SeatAction::Travel` |
| `ALPHA-064` | High | Phone UI / "Your hero" Picker Buried by Giant Per-Hero Action Button Stack | Fixed in `v0.5.6` | Redesigned `"Your hero"` into 3 clean mobile panels (`Browse`, single-hero `Manage`, dedicated `Import`) in `df-playground/src/seat/{screen.rs,seat.rs}` + `phone.css` so hero cards stay prominent in the scrollable list and the sticky footer stays compact (`<= 3` buttons) |
| `ALPHA-065` | High | Audio / Adventure Music Auto-Prepare Blocked in Prod (`ALPHA-052` Regression) | Fixed in `v0.5.6` | Set `PAUSE_MUSIC_CREATION_DEFAULT = false` (`tempo/limits.rs`, still env-overridable via `DF_TEMPO_PAUSE_CREATION=true`), added explicit `paused=` / `reason=` logging in `prepare_adventure_tracks`, and enabled `ControlsChange::Music(true)` + `OpeningScene` cue once tracks are prepared |
| `ALPHA-066` | Medium | TV Presentation / "Updating the scene..." Banner Wiped by Next Turn | Fixed in `v0.5.6` | Tracked `PlateSlot::active_indicator()` (`"Painting"` vs `"Updating"`) in `scene_plate.rs` / `narrative.rs` and updated `show_player_action_indicator` (`seat/routes.rs`) to automatically restore the active plate banner whenever `"<Hero> is acting..."` clears while a plate render is still in flight |
| `ALPHA-067` | High | Scene Plates / 60s Interval Not Driven by Real Wall-Clock Timer (`ALPHA-059` Follow-Up) | Fixed in `v0.5.6` | Wired a real wall-clock 60s check (`DF_SCENE_PLATE_INTERVAL_SECS=60`, `DF_SCENE_PLATE_IDLE_CUTOFF_SECS=300`) directly on `run_dm_loop`'s 1s poll tick (`trigger_clock_plate_refresh`, `kind="clock"`) so the TV display plate refreshes automatically on schedule without overlapping in-flight renders or burning credits on idle tabs |
| `ALPHA-068` | Medium | ImageGen / Art Style Drifting Painterly / Illustrative | Fixed in v0.5.7 | Raised `MAXIMUM_SCENE_PROMPT_CHARS` to `3,400`, replaced `"fantasy adventure"` / `"Palette:"` with an unretouched 35mm live-action period-drama closing preserved under truncation, anchored same-room edits to `CachedPlate::anchor_media` to prevent diffusion compounding, forwarded `BackendRequest.negative` (`Avoid:`) in `CodexBackend`, and locked Codex CLI relay instructions to pass camera/lens/film/avoid directives verbatim |
| `ALPHA-069` | High | Story / NPC Epistemic Knowledge Leak (`turn_loop.rs` Omniscient NPC Speech) | Fixed in v0.5.7 | Added per-location `WitnessedBeat` history (`seat/live_state.rs`) and an epistemically isolated `generate_npc_dialogue_bounded` pass (`turn_loop.rs`) whose facts contain ONLY the NPC's identity, current room state, visible party (no backstories/pocketed items), and beats witnessed strictly in `current_place_id` |
| `ALPHA-070` | Low | Phone UI / Story Tab Labels Every Speaker `"Someone:"` | Fixed in v0.5.7 | Updated `speaker_names` and `story_of` in `seat/routes.rs` to resolve seated hero/seat IDs and preserve human display names (`Kaelen`, `Bob Marley`, `Mara Fenwick`) with accurate `you` bubbles, falling back to `"Someone"` only for blank or opaque unmapped internal IDs while preserving learned-name persona privacy |
| `ALPHA-071` | Medium | Scene Plates / Dynamic Cinematographic Camera Lens & Shot Framing per Update | Fixed in v0.5.7 | Added closed `CameraShot` enum (`EstablishingWide` 24mm, `MediumEnsemble` 35mm, `TwoShot` 50mm, `TightDramatic` 85mm, `LowAngleHeroic` 28mm, `DetailInsert` 50mm) to `StorytellerTurn` + `storyteller_turn_schema`, persisted `last_camera_shot`, injected lens/reframing specs prominently, and rotated shots deterministically on 60s clock refreshes |
| `ALPHA-072` | High | Phone UI / Look Studio Dual Input Confusion & Obtrusive Action Buttons | Fixed in v0.5.8 | Consolidated Look Studio to one clear description input (`"Describe your hero's look"` / `"What should change on this picture?"`, with paired `"Auto-fill traits"`) and replaced the tall sticky button stack with a compact 1-row bar + collapsible accessible `Actions ▴` drawer (`df-playground/src/look/`, `app/look.rs`, `view/look.rs`, `phone.css`) |
| `ALPHA-073` | High | Look Studio / Upstream Celebrity Likeness Refusal (`item_status:failed`) UX & Safe Trait Translation | Fixed in v0.5.8 | Extended the existing `look_category` closed-schema LLM pass (`look/jev.rs`) with `safe_visual_prompt` to translate celebrity/copyrighted character inspiration into original policy-safe visual traits (`0ms` extra calls), and added `LookError::ImageRefused` (HTTP `422`) with clear actionable copy and clean seat retryability (`look/request.rs`, `studio.rs`, `routes.rs`) |
| `ALPHA-074` | High | Phone UI / Backstory & Character Stat Creation/Modification Button State Bugs | Fixed in v0.5.8 | Fixed 6 root causes across `pages/build.rs`, `app/pages.rs`, and `creation/desk.rs`: radio-button self-clearing, dead 3rd `+2/+1` increase button, Point Buy -> Standard Array `PickRefused`, 27/27 Point Buy draft bounce, Background switch skill/feat/expertise conflicts, and 2s poll wiping unsaved Backstory drafts |
| `ALPHA-075` | Medium | Phone UI / Background Picker Missing Descriptions & Backstory/Mechanical Impact UX | Fixed in v0.5.8 | Added rich SRD 5.2.1-only background descriptions (`detail`) and live mechanical breakdowns (`impact`: Origin Feat, Abilities, Skills, Tool, Starting Gear) plus dedicated story/mechanics impact cards on the Background picker, Review screen, and Backstory screen |
| `ALPHA-076` | Medium | Phone UI / Tap Seated Party Heroes in Lobby Waiting Room to Inspect Stats, Background & Backstory | Fixed in v0.5.8 | Exposed audience-safe `party_profiles` on `SeatView` (`seat/routes.rs`) and made seated party cards on the phone waiting screen tappable to open an in-screen Hero Profile Inspector (portrait, HP/AC/Init/Speed, ability scores, background, backstory, skills/gear) that persists across polls and exits cleanly when play starts |
| `ALPHA-077` | High | Hero Creation / Directed Character Dependency & World-Consistency Graph with Narrative-Justified Exceptions | Open | Changing one character creation choice (Species, Background, Class, Languages, Outlook) does not propagate or warn across linked facets. Build a first-class Character Creation Dependency Graph (`AutoFollow` mechanical/rule edges + `ConsistencyAlert` world/lore edges) where players can either **1-tap sync** to world defaults OR **make an intentional mismatch part of their story** via an inline custom backstory explanation field (e.g., an Elf who speaks Dwarvish instead of Elvish enters why they never learned Elvish), which resolves the alert as `JustifiedByStory`, feeds into backstory generation, and flows to the live Storyteller as a character hook |
| `ALPHA-078` | Low | Phone UI / Remove "Session pool: $..." Copy from "At the table" Lobby Section | Fixed in v0.5.8 | Removed inline `"Session pool: $..."` text from the `"At the table"` waiting subtitle in `seat/screen.rs` while keeping `"Add $5 to session pool"` available in Host actions |
| `ALPHA-079` | Medium | Phone Audio & Haptics / Per-Player Private Audio FX, Whispers & Tactile Cues | Open | Research and design per-phone targeted audio & sensory effects routed to an individual player's handset instead of the shared TV (e.g., private NPC/DM whispers & telepathy, taking damage / low-HP heartbeat / death saves, Nat 20 / Nat 1 personal dice stings, passive Perception / secret clue discoveries, conditions/buffs, turn-ready chimes, and mobile haptics/edge-flash cues), with strict audience privacy, mobile iOS/Android audio unlock, and per-phone mute controls |
| `ALPHA-080` | Medium | Phone UI / Consistent In-App Back Button & Mobile History Stack Across State Changes | Open | When navigating between views/sub-screens/tabs on the phone client, players lack a consistent Back button (and mobile OS back gestures can exit `/s/<sid>/play` instead of stepping back one state). Maintain a bounded in-app navigation history stack with a clear Back button (plus safe `history.pushState` / `popstate` integration) so stepping backwards across phone state changes works predictably without accidentally leaving the session |
| `ALPHA-081` | High | Commerce & Inventory / Interactive Trade Confirmation on Phone, TV Transaction Notification & Rich Custom Item Data (Generated Image, Description, Value, Expiration) | Open | When a player trades or buys an item in play: (1) surface a structured pending-trade confirmation card on the player's phone (`Confirm trade` / `Decline` showing price, balance, item description, value, and expiration), (2) show a clean transaction notification on the shared TV when confirmed, and (3) persist the acquired item in the hero's inventory with full structured item data (`description`, `value`, optional `expiration`, and a generated/cached item image displayed in the phone Bag/Inventory view) |
| `ALPHA-082` | Low | Audio / Lower Default TTS Speaking Speed by 10% (`1.2` -> `1.08`) | Fixed in v0.5.8 | Set `DF_TTS_SPEED=1.08` live in `/etc/dungeonflux/demo.env` (picked up automatically on `v0.5.7` deploy) and updated `DEFAULT_ELEVENLABS_TTS_SPEED` in `df-providers/src/speech_adapter.rs` from `1.2` to `1.08` (10% slower than `1.2x`) |
| `ALPHA-083` | Medium | TV Presentation / NPC Thinking Bubble Pops Up Speculatively When NPC Is Not Being Interacted With | Fixed in v0.5.8 | Removed the speculative `last_npc_speaker` fallback from `resolve_thinking_region` (`turn_loop.rs`) so `CueKind::Thinking` only fires pre-turn when `action_target` explicitly targets an NPC, and otherwise fires ONLY on the confirmed `effective_npc_speech` speaker while her isolated reply & TTS synthesize |
| `ALPHA-084` | High | TV Accessibility & Presentation / Highlight Speaking Player Hero & Show Speech Text Bubble on Screen | Fixed in v0.5.8 | Added `present_player_speech` in `narrative/turn_loop.rs` so the speaking player's anchored SAM3 hero (`hero-N` / display name) immediately highlights with `SpeakerShot` + `CueKind::Speaking { line }` text bubble on screen (or an accessibility speaker caption if SAM3 scan hasn't finished yet) until the Storyteller/NPC takes the floor |
| `ALPHA-085` | Medium | Scene Plates & Audio / NPC Visual Gender Presentation Mismatch with Cast Voice (e.g., Sela Rook) | Fixed in v0.5.8 | Added `gendered_npc_look` in `narrative/scene_plate.rs` so `build_room_plate_prompt` and `build_identify_candidates` explicitly prefix `"woman, ..."` / `"man, ..."` from `voice_gender` (`female`/`male`), and reinforced visual-to-voice gender consistency in `STORYTELLER_TURN_INSTRUCTION` (`turn_loop.rs`) |
| `ALPHA-086` | High | Story & Pacing / Storyteller Too Chatty During Direct NPC Dialogue — Add Quiet-Storyteller Fast Direct NPC Reply | Open | When a player speaks directly to an NPC (e.g. Sela Rook), the Storyteller currently emits 2–4 sentences of DM narration + synthesizes a full DM TTS clip + delays the NPC's reply up to 12s behind the DM voice, adding 15–25s of latency and making the DM feel overly intrusive. Allow `narration` to be empty (`""`) during direct in-room NPC dialogue (skipping DM narration box, DM TTS, and sequencing delay so the NPC answers directly and immediately), trim verbose output tokens on pure dialogue turns, and support fast-path direct NPC conversation turns with lower latency |
| `ALPHA-087` | High | Story / `"The Storyteller paused briefly"` (`reason=answer_refused`) Drops Parse Error & Never Retries | Open | On Turn 15 (`session=41e7f720`, `turn:18`), Codex returned valid JSON in 15.0s (`616` tokens), `parse_turn_response` rejected it (`TEXT rejected ... reason=answer_refused`) with ZERO logging of which field failed validation and ZERO retry, immediately showing `"The Storyteller paused briefly — try your action again."` Log the exact parse rejection reason, safely coerce/clamp harmless out-of-range fields (e.g. DC), and perform 1 fast corrective retry before failing a player's turn |
| `ALPHA-088` | High | Audio / Tempo Engine Never Cools Off (`mystery`/`scene_change` Peg Intensity to `1000`), Abrupt Loop/Track Endings & Stair-Stepped Crossfades | Open | Live logs (`session=41e7f720`, turns 25–30) caught THREE Tempo bugs: (1) **Cooling bug:** `mystery` (`target=360`) and `scene_change` (`target=180`) impulses ADD positive intensity instead of pulling intensity toward their target — pushing `intensity=889 -> 1000` (`phase=peak`, `momentum=rising`) so Tempo stays trapped in high-BPM `tension` forever! (2) **Abrupt transitions:** 7-step discrete server volume revisions swap `<audio>` elements mid-fade (silence cut) and single-deck `<audio loop>` hits abrupt loop seams. Fix: make Tempo impulses pull intensity toward each mood's target band (not blindly add +intensity), add dual-deck (`Deck A`+`Deck B`) equal-power browser crossfades (2.5–3.5s track transitions + seamless ~2.5s loop-tail crossfade), and retune cooldowns/hysteresis |
| `ALPHA-089` | High | Audio / Music Ducking Missing When Storyteller or NPC Is Speaking | Open | Live logs (`session=41e7f720`) and code audit confirm zero music ducking exists in `df-playground/src/audio.rs` or `df-table-host/src/tempo/` — `adventure-action` / `tension` / `mystery` tracks stay at full volume (`volume=34`) directly over `voice-64.mp3`–`voice-67.mp3`. Add smooth client-side music ducking tied to `VoiceQueue` in `df-playground/src/audio.rs` (~200ms duck to ~30% nominal volume while any voice clip plays, ~600ms release once the voice queue drains, preserved cleanly across `sync_music` and `set_prefs`) |
| `ALPHA-090` | Blocker (Combat) | Story & Combat / Autonomous Combat-Phase Trigger (Initiative + Battle Transition) Missing in `turn_loop.rs` (Pairs with `ALPHA-030`) | Open | Even during an active bar brawl with live attack & damage rolls (`narrative-seat2-0-damage`), `turn_loop.rs` stays in Free Roam narration and never triggers a Combat Phase because `StorytellerTurn` has no structured `combat_trigger` (hostiles, arena/room mapping, initiative order) wired to `battle_session` / inline `/s/<sid>/tv` battle overlay (`ALPHA-030`). Add closed-schema `combat_trigger` on `StorytellerTurn`, roll Initiative for party + hostiles, and transition cleanly into the inline `/s/<sid>/tv` combat phase (with `df-battle` sidecar + session-scoped proxy in `compose.alpha.yml`) |
| `ALPHA-091` | High | Scene Plates / Live Action Beat Buried Below Static Room Zones & Locked to Static Base Pose During Dynamic Fights | Open | On `v0.5.6`, `build_room_plate_prompt` hit `prompt_chars=2400` and placed static room zones/architecture ahead of `visual_beat`, while chaining edits (`turn-18→19→20→clock-21→22`) off the same static standing base pose — so even during a bar brawl, characters stayed frozen in their opening spots. (`v0.5.7` already fixes truncation to `3,400` chars + dynamic `CameraShot` lenses + anchor plates.) Follow up by placing the live `Current action:` (`visual_beat`) immediately after the camera-lens header AND rendering fresh (no static standing base lock) when dramatic action/combat erupts so characters visibly move into the action |
| `ALPHA-092` | High | Phone Act Tab & Storyteller / Storyteller Asks Players to Type Manual Dice Math ("what are your Initiative totals (d20 + Dex)?") + Canned Generic Action Buttons (`Take a closer look` / `Speak up` / `Press forward`) | Open | On mobile Act tab, the Storyteller asked `"Kaelen, Bob, and Rihanna, what are your Initiative totals (d20 + Dexterity modifier)?"` alongside hardcoded generic buttons (`Take a closer look`, `Speak up`, `Press forward`) from `asking_from_turn` (`turn_loop.rs:2512`). Fix: (1) forbid the Storyteller from ever asking players to compute or report dice math/totals (server rolls all dice/Initiative mechanically via Jolt Physics or an interactive Roll button), (2) have `StorytellerTurn` supply 3 contextual suggested actions matching the actual scene instead of hardcoded generic cards, and (3) fix `"Say or do someth"` placeholder clipping on narrow mobile viewports |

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

### `ALPHA-050` — Codex CLI ImageGen Latency (`44–67s/image`, `3–4.5m/pack`) & Opaque `cause=interrupted`
- **Severity:** High (UX responsiveness, consistency & debuggability)
- **Area:** ImageGen / Codex CLI (`crates/df-imagery/src/backends/codex_cli/{codex_cli.rs,drive.rs,protocol.rs,settle.rs,process.rs}`, `crates/df-imagery/src/oneshot.rs`, `crates/df-table-host/src/imagegen/{backend.rs,events.rs}`, `crates/df-table-host/src/look/studio.rs`)
- **Status:** Open
- **Observed (live on `157.230.52.8`, `codex-cli 0.177.1`):**
  - Individual portraits/plates take **44–67s** (`tokens_in=19,088–21,233`), and Look Studio's 4-image pack runs sequentially (`running=1`) taking **~3–4.5 min**.
  - Forensic trace from `/var/lib/dungeonflux-codex/logs_2.sqlite` (`pid:952`, `session=524827c6`, `job=1`, `19.06s`) proved `protocol.rs:548` tells the agent `"Write the finished image under {outputs_dir}"` while `protocol.rs:390` runs in `sandbox: "read-only"` — causing a guaranteed Step-1 `codex_sandboxing::violation` (~5s wasted) and Step-3 copy/verify `exec` failure (~7s wasted) on **every single image**.
  - When `image_generation` fails for any reason other than `usageLimitExceeded` (e.g. upstream moderation block), Codex emits `item/completed` with `status="failed"`, `failure=null`, which `settle.rs:87-93` collapses into `UnknownReason::LostOutput` → `cause=interrupted` while `events.rs:187-208` strips `detail=` from `IMAGEGEN failed` logs.
- **Ranked Fix Plan (target: `44–67s` → `~20–35s/image`, Look Studio pack `3–4.5m` → `~60–75s`, 100% transparent failure diagnostics):**
  1. **Lean `codex app-server` flags + non-contradictory prompt (`-10–25s/image`):**
     - Port `codex_text.rs:69-95`'s `-c` flags into `codex_cli.rs:702-706`: disable 16 unused features (keeping `image_generation` on), set `web_search="disabled"`, `include_environment_context=false`, `include_permissions_instructions=false`, `include_apps_instructions=false`, `model_reasoning_effort="low"` (or `"none"` where supported), and add env passthrough `DF_IMAGERY_CODEX_ARGS`.
     - Pass minimal `baseInstructions` / `developerInstructions` on `thread/start` and `"effort"` + `"summary": "none"` on `turn/start` (`protocol.rs:384-402`).
     - Remove `"Write the finished image under {outputs_dir}"` from `image_instruction` (`protocol.rs:534-560`); instruct immediate 1-shot `image_generation` call with no shell/filesystem commands and 1-word acknowledgement.
  2. **Parallelize Look Studio post-`Sheet` pack jobs (`-90–130s/hero`):**
     - In `look/studio.rs:1087-1152`, after `ref-N` (`Sheet`) completes, run `head-N`, `portrait-N`, and `ready-N` concurrently behind an env-configurable `DF_LOOK_PACK_PARALLEL` semaphore (default `2`, prioritizing `Headshot`, and preventing `NameBusy` in `ensure_reference_pack`).
  3. **Early-settle on `item/completed` (`imageGeneration`) (`-3–12s/image`):**
     - In `drive.rs:254-309`, once `item/completed` reports `status="completed"` with `savedPath`, skip waiting for the redundant post-tool LLM prose turn (after verifying flush & token usage timing).
  4. **Eliminate opaque `cause=interrupted` & surface real diagnostics:**
     - Treat `item.status == "failed" | "cancelled" | "rejected" | "incomplete"` in `settle.rs:87-93` as typed `GenerationFailed`, never `LostOutput`.
     - Parse `turn.error` (`codexErrorInfo`, `httpStatusCode`, `misalignment`), `method == "error"` notifications, and `turn/moderationMetadata` in `protocol.rs`/`drive.rs`; map policy blocks to `BackendError::ModerationBlocked`.
     - Fix `protocol.rs:720` `"inputImages": null` bug (`None | Some(Value::Null) => None`).
     - Add typed `LostOutputCause`, emit `detail=` in `imagegen/events.rs:187-208` for all backend error variants, capture child exit status/sanitized stderr on unexpected EOF, and give a short graceful shutdown grace (~150ms) before `SIGKILL` so `logs_2.sqlite` flushes.
     - Allow 1 safe automatic retry ONLY on zero-image-call `NoArtifact` (never on `ModerationBlocked` or `UsageLimited`).
  5. **Config-only tuning & follow-ups:**
     - Benchmark lighter ChatGPT-supported models via existing `DF_IMAGEGEN_AGENT_MODEL` (`-2–8s/image`) and optional downscaled staged reference images (`oneshot.rs:499-519`, `-1–3s/image`).

### `ALPHA-065` — Adventure music auto-prepare fails (`composed=0 reused=0 failed=5`) in production because `PAUSE_MUSIC_CREATION_DEFAULT = true`
- **Severity:** High (adventure music silent throughout live play; blocks `ALPHA-052`)
- **Area:** Voice/Audio (`crates/df-table-host/src/tempo/limits.rs:44`, `crates/df-table-host/src/narrative.rs:236,328-363`, `deploy/demo/compose.alpha.yml`)
- **Status:** Open
- **Observed:** On `v0.5.5` (`session=b8f4f365`, `2026-12-11T16:30:18Z`), starting Free Roam loaded `adventure.music.json` (`NARRATIVE tempo_loaded table=adventure.music.json source=assets`) and immediately logged `NARRATIVE tempo_prepared composed=0 reused=0 failed=5` in `<1ms` with zero `MUSIC compose` / `MUSIC compose_failed` entries. Every subsequent tempo cue (`tavern_calm` on reset, `exploration` on opening & Turn 1, `tavern_calm` on Turn 2) skipped with `TEMPO cue_skipped profile=<name> reason=not_prepared`, so no `adventure-*.mp3` track ever composed or played.
- **Root Cause:** `PAUSE_MUSIC_CREATION_DEFAULT` is hardcoded `true` in `crates/df-table-host/src/tempo/limits.rs:44`, and `DF_TEMPO_PAUSE_CREATION` is not set in `deploy/demo/compose.alpha.yml` or container env. As a result, `tempo.creation_paused()` is `true` at runtime; `prepare_adventure_tracks` (`narrative.rs:328-352`) skips all 5 uncached adventure tracks and increments `failed += 1` without logging `paused=true` or per-track error causes (`Err(_) => failed += 1`), and `load_adventure_music_table` (`narrative.rs:236`) also skips `ControlsChange::Music(true)`.
- **Expected:** Live alpha/production sessions should actually prepare/compose or reuse `adventure-*.mp3` tracks (set `DF_TEMPO_PAUSE_CREATION=false` in live alpha deployment or honor `DF_ADVENTURE_MUSIC_PREPARE=true` / pre-cached adventure tracks), and `prepare_adventure_tracks` should log explicit `paused=true` and error keys when any track is skipped or fails.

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
