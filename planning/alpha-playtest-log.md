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
| `ALPHA-030` | Blocker (Battle) | 3D Combat `/s/<sid>/battle` | Fixed in `v0.6.0` | Built & wired `df-battle` sidecar (`network_mode: "service:game"`, `127.0.0.1:7892`, `--prod`) with CounterSplat levels (`34eb266d` Church, `58d333ae` Barn), session-scoped `/s/<sid>/battle` & `/s/<sid>/hand` iframe/fetch/WS URLs, `*host`-authenticated `POST /battle/launch/{level}`, proxy block on internal host routes, and Host one-tap Launch/End 3D battle controls |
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
| `ALPHA-080` | Medium | Phone UI / Consistent In-App Back Button & Mobile History Stack Across State Changes | Fixed in `v0.5.9` | Added bounded in-app `NavHistory` (`NAV_HISTORY_MAX=20`), consistent accessible `← Back` pill in `.ph-head`, and single-guard `history.pushState`/`popstate` mobile gesture integration across lobby, hero creation, and live play |
| `ALPHA-081` | High | Commerce & Inventory / Interactive Trade Confirmation on Phone, TV Transaction Notification & Rich Custom Item Data (Generated Image, Description, Value, Expiration) | Open | When a player trades or buys an item in play: (1) surface a structured pending-trade confirmation card on the player's phone (`Confirm trade` / `Decline` showing price, balance, item description, value, and expiration), (2) show a clean transaction notification on the shared TV when confirmed, and (3) persist the acquired item in the hero's inventory with full structured item data (`description`, `value`, optional `expiration`, and a generated/cached item image displayed in the phone Bag/Inventory view) |
| `ALPHA-082` | Low | Audio / Lower Default TTS Speaking Speed by 10% (`1.2` -> `1.08`) | Fixed in v0.5.8 | Set `DF_TTS_SPEED=1.08` live in `/etc/dungeonflux/demo.env` (picked up automatically on `v0.5.7` deploy) and updated `DEFAULT_ELEVENLABS_TTS_SPEED` in `df-providers/src/speech_adapter.rs` from `1.2` to `1.08` (10% slower than `1.2x`) |
| `ALPHA-083` | Medium | TV Presentation / NPC Thinking Bubble Pops Up Speculatively When NPC Is Not Being Interacted With | Fixed in v0.5.8 | Removed the speculative `last_npc_speaker` fallback from `resolve_thinking_region` (`turn_loop.rs`) so `CueKind::Thinking` only fires pre-turn when `action_target` explicitly targets an NPC, and otherwise fires ONLY on the confirmed `effective_npc_speech` speaker while her isolated reply & TTS synthesize |
| `ALPHA-084` | High | TV Accessibility & Presentation / Highlight Speaking Player Hero & Show Speech Text Bubble on Screen | Fixed in v0.5.8 | Added `present_player_speech` in `narrative/turn_loop.rs` so the speaking player's anchored SAM3 hero (`hero-N` / display name) immediately highlights with `SpeakerShot` + `CueKind::Speaking { line }` text bubble on screen (or an accessibility speaker caption if SAM3 scan hasn't finished yet) until the Storyteller/NPC takes the floor |
| `ALPHA-085` | Medium | Scene Plates & Audio / NPC Visual Gender Presentation Mismatch with Cast Voice (e.g., Sela Rook) | Fixed in v0.5.8 | Added `gendered_npc_look` in `narrative/scene_plate.rs` so `build_room_plate_prompt` and `build_identify_candidates` explicitly prefix `"woman, ..."` / `"man, ..."` from `voice_gender` (`female`/`male`), and reinforced visual-to-voice gender consistency in `STORYTELLER_TURN_INSTRUCTION` (`turn_loop.rs`) |
| `ALPHA-086` | High | Story & Pacing / Storyteller Too Chatty During Direct NPC Dialogue — Add Quiet-Storyteller Fast Direct NPC Reply | Fixed in `v0.5.9` | Allowed empty `narration: ""` on direct in-room NPC dialogue (skipping DM narration box, DM TTS, and sequencing delay so NPC replies immediately with `$0` DM TTS), and parallelized DM + NPC TTS synthesis via `tokio::join!` |
| `ALPHA-087` | High | Story / `"The Storyteller paused briefly"` (`reason=answer_refused`) Drops Parse Error & Never Retries | Fixed in `v0.5.9` | Preserved exact `serde_json::Error` details, clamped `dc_or_ac` into `5..=30`, logged `NARRATIVE turn_answer_rejected reason=...`, and added 1 fast corrective retry passing `previous_validation_error` |
| `ALPHA-088` | High | Audio / Tempo Engine Never Cools Off (`mystery`/`scene_change` Peg Intensity to `1000`), Abrupt Loop/Track Endings & Stair-Stepped Crossfades | Fixed in `v0.5.9` | Fixed `df-tempo` mood-band impulses to pull intensity down toward `target` with `Momentum::Falling`, collapsed server `fade_plan` to 1 clean switch, and implemented browser dual-deck equal-power crossfading (`2.8s` track switches + `2.5s` loop-tail crossfades) |
| `ALPHA-089` | High | Audio / Music Ducking Missing When Storyteller or NPC Is Speaking | Fixed in `v0.5.9` | Added smooth `DuckEnvelope` (`1.0 -> 0.28` over `200ms` attack / `600ms` release) tied to `VoiceQueue` & autoplay gate across every music deck volume update in `df-playground/src/audio.rs` |
| `ALPHA-090` | Blocker (Combat) | Story & Combat / Autonomous Combat-Phase Trigger (Initiative + Battle Transition) Missing in `turn_loop.rs` (Pairs with `ALPHA-030`) | Fixed in `v0.6.0` | Added closed-schema `combat_trigger: Option<CombatTrigger>` (`BattlePreset`, `BattleScene`, `title`) to `StorytellerTurn` wired to `battle_session::launch_battle(...)`, with post-battle tabletop chronicle write-back and graceful fallback if `df-battle` is offline |
| `ALPHA-091` | High | Scene Plates / Live Action Beat Buried Below Static Room Zones & Locked to Static Base Pose During Dynamic Fights | Fixed in `v0.5.9` | Promoted `Current action:` immediately below camera lens in `build_room_plate_prompt`, and added `ContinuityMode::FreshAction` (`should_break_continuity_for_action`) so combat/dramatic shifts render fresh from locked `RoomBlueprint` + hero refs instead of static standing poses |
| `ALPHA-092` | High | Phone Act Tab & Storyteller / Contextual Storyline Suggestions, Checkpoint Restore Wiping Cards (`cards: Vec::new()`), & No Manual Dice Math Prompts | Fixed in `v0.5.9` | Added required closed-schema 3 contextual `suggested_actions` on `StorytellerTurn`, forbade manual dice-math prompts, persisted/restored `active_cards` in `live-state.json`, and fixed `"Say or do something"` mobile input clipping |
| `ALPHA-093` | Medium | Phone UI / Separate Story (Spoiler-Free Adventure Journal & Leads Summary) from Talk (Full Chat Transcript Auto-Scrolled to Latest) | Fixed in `v0.5.9` | Turned **Story** into a spoiler-free Adventure Journal (current place, leads, distilled Storyteller beats, quick chips), kept **Talk** as full chronological chat, and auto-scrolled **Talk** to latest message |
| `ALPHA-094` | High | Living Atlas / Backtrack Plate Cache Restores Stale Empty Plate Even When a New NPC (`Guild Clerk`) Is Now Present | Fixed in `v0.5.9` | Synced present NPCs before backtrack evaluation and bypassed `restore_cached_plate` (`NARRATIVE backtrack_cache_bypassed`) whenever any present NPC is missing from the cached plate's SAM3 layout or new `OccupantDelta::Upsert` entries arrive |
| `ALPHA-095` | High | Phone UI & Storyteller / `"Talk to"` Dropdown Empty in Live Play — Populate Dynamically From DM's Current Scene NPCs & Party | Fixed in `v0.5.9` | Populated `GET /play/seat/pages` `"Talk to"` people and `POST /play/seat/action` `resolve_listener` dynamically from current-room Living Atlas occupants, matching SAM3 regions, and other seated party heroes |
| `ALPHA-096` | Blocker (Story) | Story & Epistemic Isolation / NPC Amnesia on Shown Documents & Own Role (`Merren Flint`) + Missing Persistent Plot Spine / Quest Memory Beyond 16 Turns | Fixed in `v0.5.9` | Added required `npc_knows` (`npc_legitimate_knowledge`) on `NpcSpeech` -> `generate_npc_dialogue_bounded` (role facts + shown documents, still blocking pocketed secrets) and persistent `story_leads` (capped at 8) persisted in `live-state.json` and injected into every turn |
| `ALPHA-097` | High | TV & Phone Clues Widget / Live `turn_loop.rs` Never Emits `SceneChange::Clues` (`ClueNote`) | Fixed in `v0.5.9` | Mapped `story_leads` into validated `ClueNote`s (`clue_notes_from_leads`) and emitted `SceneChange::Clues` (`sync_clue_board`) on every newly recorded lead and checkpoint resume so both TV Clue Board and Phone Clues tab populate live |
| `ALPHA-098` | High | Architecture / Split-Party Gameplay Across Multiple Map Locations in One Session | Blueprint saved (`planning/split-party-gameplay.md`) | Full phased architecture covering Option C Hybrid TV intercuts + `"Elsewhere"` mini-plate pills, Location-Cluster Turns, Always-Open Pre-Queueing, Hybrid Cliffhanger Cutaways (`SpotlightScheduler`), `WorldRipple` cross-location causality, and distance-based split combat |
| `ALPHA-099` | Blocker | Billing / Session Pool Never Debits or Settles Against PostgreSQL `finance` Wallet | Open | Session pool only mutates local `session-pool.json`; Postgres `finance.allocation`/`session_funding`/`usage_event` have 0 rows and unspent pools never refund on session close |
| `ALPHA-100` | High | Billing / Paid `fal.ai` SAM3 Segmentation Calls Unmetered & Un-Gated | Fixed in `v0.6.2` | SAM3 `fal.ai` calls now reserve/meter through `SessionSpendLedger` and enforce `InsufficientPool` |
| `ALPHA-101` | Medium | Billing / Manual `"Add $5 to session pool"` Omits Idempotency `operation_id` | Open | Manual pool contributions record no `operation_id` in `applied_contribution_ops`, leaving double-tap/retry risk |
| `ALPHA-102` | Medium | Billing / Mid-Session Portal Account Top-Ups Ignored by Running Sessions | Open | `df-table-host` only seeds `account_balances` once (`seed_account_balance_if_unset`), so mid-session credit purchases don't refresh active sessions |
| `ALPHA-103` | Low | Billing / Scene-Plate Pre-Flight Estimate Too Low (`$0.048` vs `$0.10–$0.13`) & Empty-Pool Clock Retries | Open | Underestimated pre-flight causes small deficits; depleted 60s clock-plate timer retries every minute logging `reason=backend` instead of pausing on `insufficient_pool` |
| `ALPHA-104` | Low | Billing / Failed ImageGen Supplier Exposure Unbooked (`5200`) & Schema-Rejected Turn Still Billed | Open | Failed Look Studio jobs unbooked to `5200 absorbed_supplier_cost`; schema-rejected `turn:18` billed `~$0.001` |
| `ALPHA-105` | High | Living Atlas / Locations Revealed by NPCs / Maps (e.g. Old Tollhouse) Not Added to Map | Open (Pass-1 prompt hardened in `v0.5.9`) | NPCs naming new destinations (Pass 2 `npc_epistemic_reply`) have no `discoveries` schema field to register rumored map pins on `WorldAtlas` + player map toast |
| `ALPHA-106` | Medium | TV / Dice Roll Card Clears Too Quickly (+3s Hold Extension Needed) | Fixed in `v0.5.9` | Raised `MINIMUM_ROLL_HOLD_MS` `6s` → `9s` (`+3s`) and fixed `spawn_narrative_roll_card_lifecycle` to include `RESULT_LEAD_MS` (`4.5s`) before clearing |
| `ALPHA-107` | High | Living Atlas & Scene Plates / Location Move Refused on `parent_id = region_id` & Hard Display-Plate Update Check Missing | Fixed in `v0.5.9` | Normalized `parent_id/from_place_id == region.id` in `atlas.rs`, prevented optional side-discoveries from aborting primary moves, and added a hard location-plate invariant check (`location_changed || plate_location_mismatch`) unconditionally forcing a fresh display plate on every move |
| `ALPHA-108` | High | Inventory / Bag Completely Empty in Free Roam (Starting Hero Gear & Acquired Items Not Seeded into `world::inventory`) | Open | In Free Roam sessions, `items_of` (`seat_pages.rs:799`) reads `world::inventory_in(world, hero)` which has zero entries because starting equipment & coins from character creation (`CheckSheet` / `CreationDesk`) are never seeded into `world.json`, and items bought/found during Free Roam narration (e.g. rye loaf, notice) aren't committed to `world::inventory` yet (pairs with `ALPHA-081`) |
| `ALPHA-109` | Medium | Phone UX / 1-Tap `"Take a note"` on Act Tab, Save Single/Grouped Attributed Talk Speech Bubbles & Smart Recallable Notes | Blueprint saved (`planning/player-notes-and-recall.md`) | Add a frictionless 1-tap **"Take a note"** option on the `Act` tab (capturing what just happened + optional jot/clue tag) AND allow saving any single speech bubble or multi-selected **group of speech bubbles** directly from the `Talk` tab as an attributed Note (preserving exact speaker names, place, and optional commentary) with contextual recall when revisiting that place or NPC |
| `ALPHA-110` | Medium | Audio / Tempo Engine Music Variety, Finer Intensity Gradations & Unique Melodies | Open | `assets/playground/adventure.music.json` currently has only **5 static tracks total** (`tavern_calm`, `exploration`, `mystery`, `tension`, `action`), **all in D minor / D dorian** with 1 fixed `.mp3` per mood reused across every scene and ramp. Expand to finer intensity gradations (8–10 distinct tiers/moods with varied keys, tempos, and instrumentation palettes — e.g. hearth/tavern, bustling market, open road, eerie wilderness, whispered intrigue, creeping dread, skirmish, boss clash, solemn aftermath) plus multi-variant track rotation per mood/biome so ramping intensity and switching places feel fresh, varied, and uniquely scored rather than repeating the same melody |
| `ALPHA-111` | High | Phone Act Tab & Storyteller / Per-Character Context-Specific `Act` Prompts & Suggested Actions (Not Global Party Broadcast) | Fixed in `v0.6.6` | Extended `StorytellerTurn` with per-seat `seat_asks` (`[{ seat, prompt, suggested_actions }]`) delivered per seat via `talk.ask(&[seat], ...)` and persisted in `live-state.json` |
| `ALPHA-112` | High | Turn Sync / Say/Do Collision Between Players (`Talk` Leaves Party `Ask` Open Mid-Turn While Another Player Submits Stale `Answer`) | Open | Live logs (`session=41e7f720`, Turns 65–66): Rihanna submitted a `kind=talk` (`ask=-`) line which kicked off `turn:24` WITHOUT closing or locking the open party `ask=1797017295462`. While `turn:24` was mid-flight, Bob Marley's phone still showed the old ask as active and accepted his `kind=answer` (`ask=1797017295462`) against the stale pre-Rihanna scene; the instant `turn:24` finished, `turn_loop.rs` immediately fired Bob's stale action (`turn:25`) back-to-back, clobbering Rihanna's new prompt/turn before the table could react. Fix: pause/lock open asks (showing `"Rihanna is acting..."`) whenever any `Talk` or `Answer` turn enters `turn_loop.rs` — or clearly mark queued actions as `"Queued after Rihanna (Cancel)"` and invalidate stale `ask` IDs when the scene changes |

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

### `ALPHA-099` — Session Pool Never Debits or Settles Against PostgreSQL `finance` Account Wallet (Infinite-Credit Leak & Stranded Unspent Pool Funds)
- **Severity:** Blocker (real-money accounting integrity before commercial launch)
- **Area:** Billing (`crates/df-portal/src/app_api/session.rs:231`, `crates/df-table-host/src/seat/routes.rs:635-657,3576`, `crates/df-commerce`)
- **Status:** Open
- **Observed (2026-12-11 Cost Ledger Audit on `157.230.52.8`):** `df-portal` snapshots `finance.account_balance` into the launch passport, and `df-table-host` only mutates its local per-session `session-pool.json` (`account_balances`). PostgreSQL `finance.allocation`, `finance.session_funding`, and `finance.usage_event` all have **0 rows**. Across 5 live sessions on `2026-12-11` (`$35.00` contributed to session pools, `$21.233968` billed across `395` metered calls), `alpha@dungeonflux.local`'s Postgres wallet never dropped below `$100.00`, every new session re-seeded a fresh `$100.00` local balance, and `$13.798301` of unused pool balances across 4 earlier sessions never settled/refunded back to the account.
- **Expected:** Session pool authorizations (`pool_auto_authorized` / `pool_contributed`) must reserve/debit funds atomically in PostgreSQL `finance` (`finance.session_funding` / `finance.allocation`), metered `SPEND` usage must post durable `finance.usage_event` entries, and session close/expiry must automatically refund unused pool balances back to the contributing player accounts (strictly closed-loop, FinCEN / Fla. Ch. 560 compliant).

### `ALPHA-100` — Paid `fal.ai` SAM3 Segmentation Calls (`queue.fal.run`) Are Completely Unmetered & Un-Gated
- **Severity:** High (direct supplier cost leak; runs even after session pool hits `$0.00`)
- **Area:** Billing / ImageGen / SAM3 (`crates/df-table-host/src/locate/**`, `crates/df-table-host/src/spend/**`)
- **Status:** Fixed in `v0.6.2`
- **Observed (2026-12-11 Cost Ledger Audit, `session=41e7f720`):** All **29** `queue.fal.run` SAM3 segmentation submissions (`252` HTTP exchanges) executed with **0 `SPEND` entries** and **0 `InsufficientPool` check**. At `19:20:49.885 UTC`, `pool_balance_micro_usd` hit `0` (deficit `$0.032269`), yet at `19:20:50.481 UTC` `df-table-host` still submitted a paid `queue.fal.run` job (`request_bytes=649524`, `status=200`) before `SPEND refused kind=text` blocked the follow-up `character_identity` call.
- **Expected:** Gate every paid `fal.ai` SAM3 segmentation job through the session spend pool pre-flight check (`InsufficientPool` halts the scan cleanly) and record its exact supplier cost + 20% margin as a metered `SPEND` event.

### `ALPHA-101` — Manual `"Add $5 to session pool"` Omits Idempotency `operation_id`
- **Severity:** Medium (double-deduction risk on double-tap or network retry)
- **Area:** Billing / Phone (`crates/df-table-host/src/seat/routes.rs`, `crates/df-playground`)
- **Status:** Open
- **Observed (2026-12-11 Cost Ledger Audit):** Across all 5 sessions' `session-pool.json`, `applied_contribution_ops` only contained `auto-open-host-<account_id>` (`200` cents). Manual `$5.00` pool top-ups recorded no `operation_id`.
- **Expected:** Every manual pool contribution request carries a client-generated idempotency `operation_id` stored in `applied_contribution_ops` (and PostgreSQL `finance`) so double-taps and retries never charge twice.

### `ALPHA-102` — Mid-Session Portal Account Top-Ups Are Ignored by Already-Running Sessions
- **Severity:** Medium (player who buys credits mid-session cannot top up their active table pool)
- **Area:** Billing / Session Lifecycle (`crates/df-table-host/src/seat/routes.rs`)
- **Status:** Open
- **Observed (2026-12-11 Cost Ledger Audit):** `df-table-host` only seeds `account_balances[payer_id]` once via `seed_account_balance_if_unset`. Recharging `alpha@dungeonflux.local` by `+$100.00` in Postgres immediately updated the portal dashboard (`$200.00`), while running session `41e7f720` kept its stale local snapshot (`$93.00`).
- **Expected:** Pool contributions query/debit the authoritative PostgreSQL `finance` balance live (or refresh balance on demand) so mid-session credit purchases work immediately inside active tables.

### `ALPHA-103` — Scene-Plate Pre-Flight Estimate (`$0.048`) Underestimates Actual Cost (`$0.10–$0.13`) & Empty-Pool Clock Plate Retries Every Minute
- **Severity:** Low (creates small pool deficits & noisy `reason=backend` logs every 60s when pool is empty)
- **Area:** Billing / Narrative (`crates/df-table-host/src/narrative/scene_plate.rs`, `crates/df-table-host/src/spend/**`)
- **Status:** Open
- **Observed (`session=41e7f720`, `19:20:49`–`19:27:57 UTC`):** Pre-flight estimate (`48,000` micro-USD) let `plate-41e7f720-turn-9` start with `$0.097` remaining; actual billed cost was `$0.129413`, creating a `$0.032269` deficit. Once empty, the 60s clock-plate timer retried 7 times logging `NARRATIVE scene_plate_failed kind=clock reason=backend` instead of `reason=insufficient_pool`.
- **Expected:** Calibrate the Codex-CLI scene-plate pre-flight estimate to realistic actuals (`~$0.12–$0.14` billed), log `reason=insufficient_pool` explicitly, and pause clock-plate auto-refreshes while the pool is depleted until a contribution arrives.

### `ALPHA-104` — Failed ImageGen Supplier Exposure Unbooked (`5200`) & Schema-Rejected Turn Still Billed
- **Severity:** Low (accounting completeness & player fairness)
- **Area:** Billing (`crates/df-table-host/src/imagegen/**`, `crates/df-table-host/src/text/**`, `crates/df-commerce`)
- **Status:** Open
- **Observed (`session=41e7f720`):** `3` failed Look Studio jobs (`look-2-v1`, `look-3-v1`, `look-3-v2`) rightly charged players `$0`, but supplier token cost was not booked to `5200 absorbed_supplier_cost`. Conversely, `1` schema-rejected `storyteller_turn` (`turn:18`) billed `~$0.001` before schema validation rejected it (`TEXT rejected`).
- **Expected:** Record failed provider calls to `5200 absorbed_supplier_cost` for accurate unit-economics reporting, and absorb (do not bill players for) internal schema-rejected Storyteller retries.

### `ALPHA-105` — Locations Revealed by NPCs / Maps / Clues (e.g. Merren Pointing Out the Old Tollhouse) Are Not Added to the Living Atlas Map
- **Severity:** High (breaks exploration & navigation when an NPC names a quest destination)
- **Area:** Story/DM / Living Atlas (`crates/df-table-host/src/narrative/turn_loop.rs`, `crates/df-table-host/src/world/atlas.rs`)
- **Status:** Open
- **Observed (`session=41e7f720`, Turn 46, `2026-12-11T19:40Z`):** Bob Marley asked Merren Flint where the tollhouse is on the map. Narration described Merren unfolding a route map tracing a road northwest from Lantern Crossroads to a stone bridge, and Merren replied: *"Right here under my finger, two miles northwest of Lantern Crossroads. The old tollhouse is just beyond the stone bridge."* Yet `world_atlas` remained stuck at the 5 existing nodes (`carters_guild_office`, `charter_board`, `lantern_crossroads`, `market_lane`, `wayfarers_rest`) with **0 new `PlaceDiscovery` nodes** added (`old_tollhouse` missing from the Map tab).
- **Root Causes:**
  1. `STORYTELLER_TURN_INSTRUCTION` (`turn_loop.rs:122`) mentions `discoveries` in a single brief clause without explicitly requiring a `PlaceDiscovery` (`visibility: "rumored"`, `from_place_id`, `compass`, `rumor_note`) whenever narration, a notice, a map, or an NPC names any new destination/landmark not yet in `atlas_context`.
  2. When Pass 2 (`npc_epistemic_reply`, `generate_npc_dialogue_bounded`) generates an NPC's actual spoken line, its closed schema only returns `{ "line": "..." }` — it cannot emit `discoveries`, so any new place or route revealed by the NPC during Pass 2 never reaches `WorldAtlas`.
  3. Failed/rejected `apply_spatial_update` discovery payloads need explicit `NARRATIVE atlas_discovery_rejected` logging and a visible player toast (`"New location marked on your Map: The Old Tollhouse"`).
- **Expected:** Whenever the Storyteller or an NPC reveals a new location, landmark, route, or map pin (e.g., *"The Old Tollhouse, two miles NW of Lantern Crossroads"*), immediately register it on `WorldAtlas` via `PlaceDiscovery` (`visibility: Rumored`, linked via `from_place_id` + `compass` + `rumor_note`), persist it in `live-state.json`, and surface a brief map-updated cue so players can tap it on their Map and travel there.

### `ALPHA-106` — Dice Roll Card Clears Too Quickly (+3s Hold Extension Needed)
- **Severity:** Medium (players miss reading the settled dice total & verdict before it disappears)
- **Area:** TV / Dice (`crates/df-playground/src/limits.rs:166`, `crates/df-table-host/src/persona/check/flow.rs:1586-1643`)
- **Status:** Fixed in `v0.5.9`
- **Observed (`session=41e7f720`, 2026-12-11):** `MINIMUM_ROLL_HOLD_MS` was `6_000 ms`, AND `spawn_narrative_roll_card_lifecycle` slept only `MINIMUM_ROLL_HOLD_MS` from initial dispatch without adding `RESULT_LEAD_MS` (`4_500 ms` call + tumble + settle), clearing the roll card barely ~1 second after the verdict appeared!
- **Fix:** Raised `MINIMUM_ROLL_HOLD_MS` by `+3s` (`6_000` → **`9_000 ms`**) and updated `spawn_narrative_roll_card_lifecycle` to sleep `RESULT_LEAD_MS + MINIMUM_ROLL_HOLD_MS` (`13.5s` total from dispatch = full `9s` visible hold after the dice settle, plus `RESULT_LEAD_MS + 3_000 ms` before swapping attack → damage).

### `ALPHA-107` — Location Move Refused on `parent_id = region_id` & Hard Display-Plate Update Check Missing
- **Severity:** High (party moves to a new location in narration while TV stays stuck on the previous room's plate)
- **Area:** Story/DM / Living Atlas / Scene Plate (`crates/df-table-host/src/world/atlas.rs`, `crates/df-table-host/src/narrative/{turn_loop.rs, scene_plate.rs}`)
- **Status:** Fixed in `v0.5.9`
- **Observed (`session=41e7f720`, Turns 47–48, `2026-12-11T19:44Z`):** Rihanna moved to investigate the Old Tollhouse; the Storyteller narrated arriving at the moss-covered stone bridge & old tollhouse, **but** emitted `parent_id: "lantern_crossroads_region"` (the `region_id`, not a `place_id`), causing `WorldAtlas::apply_spatial_update` to refuse the entire move (`NARRATIVE atlas_update_refused error=unknown_place detail=atlas place 'lantern_crossroads_region' does not exist`). That silently kept `party_location = carters_guild_office`, set `location_changed = false`, refused the new room's zone deltas, and skipped rendering the Old Tollhouse display plate (`plate=false`).
- **Fix:**
  1. Normalized `parent_id == region.id` → `None` (and `from_place_id == region.id` → `party_location`) in `atlas.rs` (`apply_discover_and_move` & `apply_discovery`), plus tightened `STORYTELLER_TURN_INSTRUCTION` (`parent_id: null` for top-level places; always emit `discoveries` for newly mentioned destinations).
  2. Prevented invalid optional side-`discoveries` / `place_mutations` from aborting a valid primary `spatial_update` move (`turn_loop.rs`).
  3. Added a **Hard Location-Plate Invariant Check** (`location_changed || plate_location_mismatch` comparing `PlateSlot::active_location()` against `state.current_location`) so whenever the party moves or the active TV plate belongs to a different location (and no clean cached backtrack plate was restored), `render_plate` is unconditionally forced to `true` (`NARRATIVE plate_hard_check_forced`) regardless of cooldown or `turn.render_scene_plate`.

### `ALPHA-108` — Hero Bags Empty After Container Restart (`WorldBook` In-Memory Only vs. `hero-states.json` `kit_given: true`)
- **Severity:** High (every deploy/restart wipes all heroes' bags & coins to empty even though `hero-states.json` holds their full `kit_bag`)
- **Area:** Phone / Inventory / Session Persistence (`crates/df-table-host/src/{sessions.rs, seat/live_state.rs, seat_pages.rs, creation/vitals.rs}`)
- **Status:** Fixed in `v0.6.2`
- **Observed (`session=41e7f720`, 2026-12-11):** `hero-states.json` on disk already has `"kit_given": true` and every hero's full starting `kit_bag` (e.g., Kaelen's Chain Mail, Greatsword, Flail, 8 Javelins, Backpack, 54 gp), yet `Bag` shows empty because standalone sessions start an in-memory `WorldBook` that resets on container deploy/restart without persisting/restoring `WorldDocument` inventories or re-hydrating from `hero-states.json` (`bag_view_in` returns `UnknownOwner`).
- **Expected:** Persist per-session `WorldBook` inventory snapshots atomically alongside `live-state.json` and restore them in `sessions.rs::ensure_lobby_open`, plus self-heal any seated hero whose `WorldBook` entry is missing on boot by calling `give_kit_again` from `hero-states.json` (and continue toward rich item descriptions/images per `ALPHA-081`).

### `ALPHA-109` — 1-Tap `"Take a note"` on `Act` + Single/Multi-Bubble Attributed Quote Capture on `Talk`
- **Severity:** Medium (players need effortless note-taking with verified speaker attribution)
- **Area:** Phone / Notebook (`planning/player-notes-and-recall.md`, `crates/df-playground`, `crates/df-table-host`)
- **Status:** Design blueprint committed (`planning/player-notes-and-recall.md`); implementation queued
- **Observed (2026-12-11):** Players have no quick way to save what just happened or bookmark one or more speech bubbles from `Talk` with verified speaker attribution.
- **Expected:** Implement `planning/player-notes-and-recall.md`: 1-tap `"Take a note"` on `Act`, single & multi-bubble selection on `Talk` with host-verified `line_ids` -> `AttributedQuote`, `live-state.json` durability, and contextual recall in Map/NPC/Clue views.

### `ALPHA-110` — Tempo Music Lacks Variety & Smooth Intensity Gradations
- **Severity:** Medium (repeating the same melody/instrumentation across intensity ramps feels monotonous)
- **Area:** Voice/Audio / Tempo (`crates/df-tempo`, `crates/df-table-host/src/tempo/**`)
- **Status:** Open
- **Observed (2026-12-11):** As tension ramps up, the tempo engine replays the same narrow melody/instrumentation over and over instead of stepping through varied musical textures.
- **Expected:** Expand intensity gradations to 8–10 distinct tiers with varied keys, instrumentation palettes, and multi-variant track pools per mood/tier so sessions sound fresh and dynamic.

### `ALPHA-111` — Per-Character / Per-Player Contextual `Act` Prompts & Suggested Actions
- **Severity:** High (all seated players share the same global `Act` prompt & cards even when facing different NPCs or positions)
- **Area:** Story/DM / Phone (`crates/df-table-host/src/narrative/turn_loop.rs`, `crates/df-table-host/src/seat/talk.rs`)
- **Status:** Open
- **Observed (2026-12-11):** `Act` shows one global prompt and identical 3 cards to every player regardless of their character's current interaction, class, or position in the scene.
- **Expected:** Generate and deliver per-seat/per-character contextual `Act` prompts and suggested action cards tailored to each hero's situation in the scene.

### `ALPHA-112` — `Say` / `Do` Collision Between Concurrent Players (`Talk` Leaves Party `Ask` Open)
- **Severity:** High (two players acting/speaking at once collide or overwrite/block each other cleanly)
- **Area:** Story/DM / Seat Talk (`crates/df-table-host/src/seat/talk.rs`, `crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Open
- **Observed (`session=41e7f720`, 2026-12-11):** Bob Marley and Rihanna submitted overlapping `Say`/`Do` inputs; `Talk` left the open party `ask` active mid-turn and caused a `say`/`do` collision in the turn queue.
- **Expected:** Serialize and clearly attribute concurrent `Say` and `Do` submissions per seat without dropping, colliding, or leaving stale `ask` locks open across turns.

### `ALPHA-113` — Semi-Permanent NPC Portrait Generation (Visual Consistency + `"Who is here"` Talk Portraits)
- **Severity:** High (recurring/semi-permanent NPCs drift across scene plates AND show plain letter boxes in `"Who is here"` on the Talk page)
- **Area:** Story/DM / ImageGen / Phone (`crates/df-table-host/src/narrative/{turn_loop.rs, scene_plate.rs}`, `crates/df-table-host/src/{world/atlas.rs, seat_pages.rs}`, `crates/df-playground`)
- **Status:** Fixed in `v0.6.4`
- **Observed (2026-12-11):** Heroes have locked-in Look Studio reference portraits (`ref-sheet` / `profile`) passed into every scene-plate render and shown on the phone, whereas named NPCs (like Merren Flint, Corren Vale, Baker, Finn Venn) only have a short text `look` string — causing both appearance drift between scenes AND plain single-letter monogram boxes (`M`, `C`) in `"Who is here"` on the Talk tab whenever an NPC lacks a SAM3 crop.
- **Expected:** Whenever a named NPC enters `scene_npcs` / `OccupantDelta::Upsert`, automatically generate and persist (100% metered & gated through `SessionSpendLedger`, cached once per NPC as `npc-portrait-<slug>.png` with signed `?ml=` media links, respecting `voice_gender` and `look`) a canonical NPC portrait, immediately display that portrait in `"Who is here"` on the Talk tab (eliminating letter-only boxes), and reuse the same cached portrait for `ALPHA-116` Talk bubbles / Cast Dossier and scene-plate character consistency.

### `ALPHA-114` — NPC-to-NPC Dialogue & Bounded Conversational Exchanges (Interruptible by Players)
- **Severity:** High (living world immersion — when one NPC asks another present NPC a question, silence breaks realism)
- **Area:** Story/DM / Voice/Audio (`crates/df-table-host/src/narrative/turn_loop.rs`, `crates/df-table-host/src/speech/**`)
- **Status:** Fixed in `v0.6.1`
- **Observed (2026-12-11):** When one NPC in a scene (e.g., Corin) asks another present NPC (e.g., Darren) a question, the turn stops after a single `npc_speech` slot — the addressed NPC never responds and two NPCs cannot have a natural back-and-forth exchange.
- **Expected:** Support closed-schema multi-beat NPC-to-NPC exchanges (e.g. `addressed_npc` / bounded 2–4 beat conversational loop where each participating NPC replies through their own epistemic dialogue pass with their own distinct voice, gender presentation, and TV SAM3 highlight bubble), while keeping the table immediately interruptible whenever any player speaks or submits an action.

### `ALPHA-115` — No Automatic Post-Roll Consequence / NPC Reaction Beat After Dice Resolve
- **Severity:** High (table freezes waiting for player input right after a successful check, so NPCs like Elira never respond to Intimidation/Persuasion/Investigation rolls!)
- **Area:** Story/DM (`crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Fixed in `v0.6.1`
- **Observed (`session=41e7f720`, Turn 100, `2026-12-11T20:43Z`):** Rihanna rolled `Intimidation (Charisma) against Elira Venn — Pressure Elira into revealing what she has withheld`: `d20(7) + 5 = 12 vs DC 10 (Success)`. Because the Storyteller LLM runs **before** the server executes `roll_request`, Turn 100 emitted pre-roll setup narration (`287` chars) with `npc_speech: null` (`npc_voiced=false`). Once the dice rolled and succeeded (`NARRATIVE roll_resolved ... outcome=success`), `turn_loop.rs` immediately closed the turn and opened a new party `ask` without running a post-roll outcome pass — leaving Elira completely silent until Rihanna manually typed another prompt!
- **Expected:** Whenever a turn executes a mechanical `roll_request`, automatically trigger a bounded **post-roll resolution beat** (once the dice settle) fed with the exact resolved roll outcome (`Success` / `Failure` / `Critical`), generating the immediate world consequence and direct 1st-person NPC response (e.g., Elira cracking under Rihanna's Intimidation success and spilling what she knows) before handing control back to the party.

### `ALPHA-116` — Attributed Character Portraits on `Talk` Bubbles & Cast / Character Memory Dossier
- **Severity:** High (players lose track of who recurring NPCs like Darren are, what they look like, and what the party has learned about them)
- **Area:** Phone / Story/DM / ImageGen (`planning/character-portraits-and-cast-dossier.md`, `crates/df-playground`, `crates/df-table-host/src/{seat_pages.rs, narrative/, world/atlas.rs, seat/live_state.rs}`)
- **Status:** Blueprint saved (`planning/character-portraits-and-cast-dossier.md`); queued for implementation
- **Observed (2026-12-11):** `Talk` chat bubbles show text and speaker name without a character portrait, and there is no dedicated Cast / People dossier showing all met NPCs (not just who is in the current room) with their portrait, role, where they were met, and a spoiler-safe summary of everything the party remembers about them.
- **Expected:** Display the attributed speaker's portrait avatar (hero Look Studio portrait or generated NPC reference portrait from `ALPHA-113`, with graceful monogram fallback while rendering) on every `Talk` chat bubble, allow tapping any speaker avatar/name to jump to their card, and provide a Cast / People dossier where players can browse every encountered NPC, see their portrait & visual look, last known location, relationship/disposition, and a party-memory summary of what was learned about them (zero DM spoilers).

### `ALPHA-117` — Host Delegation / Handoff & Voluntary Surrender of Host Control
- **Severity:** Medium (table loses Host controls if the original Host wants to leave or hand off control)
- **Area:** Phone / Lobby / Session Lifecycle (`crates/df-table-host/src/seat/`, `crates/df-playground/src/app/seat.rs`)
- **Status:** Open
- **Observed (2026-12-11):** Once a seat claims Host, there is no way for the Host to delegate Host privileges to another seated player before exiting or voluntarily step down / surrender Host control mid-session.
- **Expected:** Add Host-only **Delegate Host** (pick another seated player in Host controls -> atomically transfers `host_seat`, updates both phones' Host drawers/badges, and optionally lets the former Host exit cleanly) and **Step Down / Surrender Host** controls (allowing another seated player to claim Host or prompting the Host to pick a successor on exit).

### `ALPHA-118` — AI Party Companions ("AI Friends") Filling Open Seats & Following Player Orders
- **Severity:** Medium (huge playability boost for solo / 2-player tables who want a balanced 4-hero party)
- **Area:** Lobby / Story/DM / 3D Battle (`planning/ai-party-companions.md`, `crates/df-table-host/src/{seat/, narrative/, battle_session.rs}`, `crates/df-playground`)
- **Status:** Blueprint saved (`planning/ai-party-companions.md`); queued for implementation
- **Observed (2026-12-11):** Small groups (1–2 human players) currently play with only 1–2 heroes in the party unless extra human players join.
- **Expected:** Let the Host optionally fill open seats (e.g., 2 humans + 2 AI companions for a 4-hero party, up to table cap) with AI companion heroes that have real SRD 5.2.1 sheets, Look Studio portraits, and distinct voices; defer to and obey human players' orders/plans (never overshadowing or hijacking human decisions), participate in tabletop checks/banter on cue, and fight automatically via `df-battle`'s AI tactics in 3D combat. Can be dismissed or swapped seamlessly if a real human drops in (`ALPHA-062` / drop-in lobbies).

### `ALPHA-119` — Mobile `Talk` Tab Layout: Giant `"Who is here"` Cards Bury Chat & Status/Ask Pills Clip Text
- **Severity:** High (chat transcript is pushed completely off-screen by giant 2-column `"Who is here"` cards on mobile)
- **Area:** Phone UI (`crates/df-playground/src/{pages/screens.rs, phone_kit/}`, `assets/playground/phone.css`)
- **Status:** Fixed in `v0.6.1`
- **Observed (2026-12-11, `v0.5.9` live mobile screenshot `42003.jpg`):**
  1. On `Talk`, `"Who is here"` renders as a giant 2-column vertical `PickCard` grid (each card ~160×240px, including a giant blank `"N"` box for `"No one in particular"` and blank `"M"`/`"C"` boxes for NPCs), taking over 100% of the mobile screen and burying the chat log below the fold.
  2. The top roll/status banner (`Derren Pike — Melee attack —`) clips mid-sentence inside a single-line pill.
  3. The bottom `"The table asks: How does Rihanna answer Derre..."` banner truncates with ellipsis and sits flush against the scrolled cards.
- **Expected:** Render `"Who is here"` as a compact horizontal scrollable chip/avatar rail (compact 44px avatar + name pill, ~1 row height, keeping the full chat transcript visible immediately above the composer!), allow the top status pill and bottom `"The table asks"` prompt banner to wrap cleanly (up to 2 lines with clean padding, never clipping mid-word), and keep the Talk view auto-scrolled to the latest chat bubble.

### `ALPHA-120` — TV Dice Roll Card Stays ~2s Too Long (`9s -> 7s`) & Needs Smooth Fade-In / Fade-Out Transition
- **Severity:** Low (polish — abrupt pop-in/pop-out and slightly too long dwell after `ALPHA-106`)
- **Area:** TV / Dice (`crates/df-playground/src/{limits.rs, view/tv.rs}`, `assets/playground/{theme.css, kit.css}`)
- **Status:** Fixed in `v0.6.1`
- **Observed (2026-12-11, `v0.5.9` live playtest):** After `ALPHA-106` raised `MINIMUM_ROLL_HOLD_MS` to `9_000 ms`, the dice roll overlay stays about 2 seconds too long and snaps abruptly in and out without a smooth fade transition.
- **Expected:** Trim `MINIMUM_ROLL_HOLD_MS` by `2s` (`9_000 -> 7_000 ms`) and add a smooth, gentle fade-in and fade-out CSS/DOM transition on the TV dice roll overlay so it enters and exits gracefully.

### `ALPHA-121` — Keep Input Box Editable While Another Player's Action Resolves (Prevent Submission Only)
- **Severity:** High (typing gets locked out / disrupted whenever another player submits an action)
- **Area:** Phone UI (`crates/df-playground/src/{seat/, phone_kit/, app/seat.rs}`)
- **Status:** Fixed in `v0.6.2`
- **Observed (2026-12-11):** While another player's action is resolving on the table, the mobile composer input blocks players from typing/drafting their next message instead of simply preventing submission.
- **Expected:** Always keep the `"Say or do something"` text input (and draft state) editable for all seated players even while another player's turn/action is in flight; disable ONLY the **`Send`** button (with a subtle `"Waiting..."` / busy state on Send) until submission is open again.

### `ALPHA-122` — Scene Plate Character Gaze / Eye-Line & Focal-Point Direction
- **Severity:** Medium (visual storytelling coherence — heroes stare off at random directions instead of looking at the focal person, object, or action in the scene)
- **Area:** ImageGen / Story/DM (`crates/df-table-host/src/narrative/{scene_plate.rs, turn_loop.rs}`)
- **Status:** Fixed in `v0.6.2`
- **Observed (2026-12-11):** In rendered live TV scene plates, player characters often look off at random empty corners or away from the action rather than directing their gaze and body language toward the specific person, clue, weapon, doorway, or threat currently central to the scene.
- **Expected:** Require explicit gaze/eye-line & focal-point direction in `STORYTELLER_TURN_INSTRUCTION` (`scene_prompt` guidance) and in `build_room_plate_prompt` / `build_turn_plate_prompt` so every visible hero and NPC has a coherent eye-line aimed at a specific focal person, prop, or point of tension in the scene (never staring blankly off-camera or at unrelated walls).

### `ALPHA-123` — `3,400`-Char Prompt Truncation Drops `Party staging` & `Room occupants`, Causing ImageGen to Invent Seated Table Poses
- **Severity:** High (heroes who are standing at a doorway/threshold get hallucinated sitting around an invented table, and room NPCs like the Baker & Finn vanish)
- **Area:** ImageGen (`crates/df-table-host/src/narrative/scene_plate.rs`)
- **Status:** Fixed in `v0.6.2`
- **Observed (2026-12-11, `session=41e7f720`, `plate-41e7f720-turn-16.png`):** `blue_shutter_bakery` had `party_staging: Threshold` (`"Open wooden doorway beneath a blue lintel, facing the bread counter"`) and 3 `room_state.occupants` (Brown-haired Boy, Baker, Finn Venn), yet `turn-16` hit `prompt_chars=3400` because verbose hero descriptions in `append_party_visuals` + closing consumed ~2,000 chars of the 3,400-char budget. `truncate_chars(body, budget)` silently chopped off `Party staging`, `Room occupants`, and `Persistent room changes`, and combined with `shot=detail_insert` (`"centered on hands, props, and faces around a focal object"`), Codex ImageGen invented a wooden table and sat all three standing heroes down around a parchment while dropping the Baker and Finn.
- **Expected:** Place `Party staging` (explicit standing/posture) and concise `Room occupants` immediately after `Current action` (or preserve `Party staging` in the non-truncatable section), cap per-hero inline text in `append_party_visuals` (since `ref-*.png` sheets are already attached) so 3–6 heroes never crowd out staging or occupants, and instruct `DetailInsert` never to invent tables or seat standing characters.

### `ALPHA-124` — Child / Age-Matched NPC Voices (`voice_age: child | adult | elder`) via ElevenLabs Voice Library
- **Severity:** Medium (child NPCs like Finn Venn sound like adult men because the premade pool has 0 child voices and schema only tracks `voice_gender`)
- **Area:** Voice/Audio / Story/DM (`crates/df-table-host/src/speech/service.rs`, `crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Fixed in `v0.6.4` (end-to-end: speech-layer foundation in `v0.6.3` + Storyteller/NPC `voice_age` schema wiring in `v0.6.4`)
- **Observed (2026-12-11, `session=41e7f720`):** Finn Venn (a small boy in Blue Shutter Bakery) spoke with an adult male premade voice because our ElevenLabs account only has the 21 premade adult voices and NPC voice selection only takes `voice_gender` (`male | female | neutral`) with no age tier.
- **Expected:** Add dedicated child boy/girl voices from the ElevenLabs Voice Library (e.g., `Austin - Timid and Casual` `Xb3zeLrTi6F4ziIcXdwk`, `Valf` `loY1uopAz31XyhAEhNSa`, `Emmaline - young British girl` `nDJIICjR9zfJExIFeSCN`, `Tilly` `MkTSSXNgnBULS6ek4pon`, `Georgia K` `h5EerLZbdVHFXe9rEGjM`, or bespoke Voice Design child voices) to the ElevenLabs account, extend the closed NPC voice schema with `voice_age: "child" | "adult" | "elder"` (default `"adult"`), and route child NPCs strictly to child voices.

### `ALPHA-125` — Generated Clue Visual Evidence Images (1 or Many Per Clue) & Click-to-Inspect Gallery
- **Severity:** Medium (high-immersion tabletop feature — clues are currently text-only instead of tangible visual evidence players can inspect)
- **Area:** ImageGen / Story/DM / Phone / TV (`planning/clue-visual-gallery.md`, `crates/df-table-host/src/{narrative/, seat/live_state.rs, seat_pages.rs}`, `crates/df-playground`)
- **Status:** Fixed in `v0.6.5` (metered `POST /play/seat/clues/illustrate`, `?ml=` signing for `pictures` arrays, click-to-inspect multi-image gallery on Phone & TV)
- **Observed (2026-12-11):** Clues tracked in the Clues widget/tab only display short text summaries with no visual prop/evidence imagery to click and inspect.
- **Expected:** Automatically generate one or multiple photorealistic evidence/prop images per discovered clue (e.g. close-up of a wax-sealed letter, sketched map fragment, locket, signet ring, or newly uncovered detail appended as the clue evolves), 100% metered & gated through `SessionSpendLedger` and rendered asynchronously without blocking turn latency, so clicking any clue opens a crisp visual viewer/gallery displaying all images attached to that clue.

### `ALPHA-126` — Delete / Dismiss Clues From the Clues Board for Long Sessions
- **Severity:** Medium (long-session clutter — resolved or redundant clues pile up on the TV Clues widget and Phone Clues tab with no way to remove them)
- **Area:** Phone / TV / Story/DM (`crates/df-table-host/src/{seat/routes.rs, seat/live_state.rs, seat_pages.rs, narrative/turn_loop.rs}`, `crates/df-playground`)
- **Status:** Fixed in `v0.6.5` (`POST /play/seat/clues/{delete,restore}` with 2-step confirmation, Undo, anti-respam, persisted in `clues-state.json`)
- **Observed (2026-12-11):** Over long multi-hour sessions, clues accumulate in `story_leads` / the Clues board with no player/host way to delete or dismiss stale/resolved clues.
- **Expected:** Add a clean **Delete / Dismiss** action on each clue card in the Phone `Clues` tab (backed by a session-scoped server route e.g. `DELETE /play/seat/clues/{id}` or `POST /play/seat/clues/delete` persisted in `live-state.json` and immediately pushed to the TV Clues widget + all phones, plus preventing the Storyteller from immediately re-adding a dismissed clue unless genuinely new information arises).

### `ALPHA-127` — Hero Display Name Occasionally Leaks Internal Slug `"hero-3"` / `"Hero 3"` Instead of `"Rihanna"`
- **Severity:** High (immersion glitch — Seat 3's internal persona id `"hero-3"` gets orphaned as a sticky TV Speaker Card)
- **Area:** TV / Phone / SAM3 / ImageGen (`crates/df-scene-layout/src/lib.rs`, `crates/df-playground/src/{lobby/change/roleplay.rs, speaker_card.rs}`, `crates/df-table-host/src/{imagegen/limits.rs, narrative/turn_loop.rs, narrative/scene_plate.rs, seat/routes.rs, seat_pages.rs}`)
- **Status:** Fixed in `v0.6.3`
- **Root Cause (3-part chain hitting Seat 3 specifically):**
  1. `DEFAULT_REFERENCE_CAP = 3` (`imagegen/limits.rs:37`) minus `1` continuity base plate leaves only `2` reference slots, so Seat 3 (`ref-3.png`) is ALWAYS dropped (`left_out=1`) on 3-player continuity plates, causing SAM3 to miss Rihanna on the new plate.
  2. `CharacterCue` / `cue_bubble` stores the raw `"hero-3"` slug in `bubble.speaker`, so when a new plate arrives with `layout: None` (or misses `"hero-3"`), `speaker_card` falls back to `&bubble.speaker` (`"hero-3"`).
  3. `find_speaker_region` only quiets `others` from the *new* plate's `layout.names()`, leaving `"hero-3"`'s stale bubble permanently orphaned as a bottom-right `"hero-3"` Speaker Card.
- **Expected:** Carry `display_name` on `CharacterCue` so bubbles never fall back to raw internal IDs, clear stale anchored bubbles on plate swaps and speaker switches, raise `DEFAULT_REFERENCE_CAP` `3 -> 5` (matching `CODEX_MAXIMUM_PICTURES = 5`) so Seat 3 (`ref-3.png`) is never dropped on 3–4 player tables, and harden `hero_name` / `is_seated_hero`.

### `ALPHA-128` — `NEXT_PLATE_ORDINAL` Resets to `1` on Container Deploy/Restart, Overwriting Other Rooms' Anchor Plates & Corrupting Cross-Room Visual Continuity
- **Severity:** Blocker / High (after any deploy/restart, `plate-<sid>-turn-N.png` filenames collide with earlier rooms' cached `anchor_media` on disk, causing Market Lane / Bakery edits to inherit the Clerk's Office plate!)
- **Area:** ImageGen / Living Atlas (`crates/df-table-host/src/narrative/scene_plate.rs`, `crates/df-table-host/src/world/atlas.rs`)
- **Status:** Fixed in `v0.6.2` (3-layer defense + live self-heal)
- **Observed (`session=41e7f720`, `2026-12-11`):** After container deploys reset `NEXT_PLATE_ORDINAL` back to `1`, new renders generated `plate-41e7f720-turn-7.png` / `turn-8.png` / `turn-13.png` — colliding with and overwriting earlier rooms' cached `anchor_media` (e.g., `carters_guild_office` vs. `market_lane`'s `anchor_media = plate-41e7f720-turn-13.png`), so subsequent Market Lane edits passed the Clerk's Office image as their continuity `base`!
- **Fix (3 layers):**
  1. `next_plate_media_name` embeds the sanitized `place_id` slug + Unix epoch seconds + monotonic ordinal (`plate-<sid>-<kind>-<place_slug>-<epoch_secs>-<ordinal>.png`) so filenames are globally unique across restarts and explicitly bound to one room.
  2. `choose_continuity_base`, `restore_cached_plate`, and `cached_plate_covers_npcs` reject BOTH any plate whose embedded room slug belongs to a different `place_id` AND any legacy colliding `plate-<8hex>-<kind>-<num>.png` filename — forcing a fresh clean render instead of ever reusing a corrupted cross-room base.
  3. `WorldAtlas::record_plate` automatically purges and replaces any legacy colliding or foreign-room `anchor_media` with the new clean room-scoped plate on the very first render (immediately self-healing existing live sessions like `41e7f720`).

### `ALPHA-129` — One-Tap `"Roll Initiative"` Button in the Phone `Roll` Tab to Start a 3D Battle Instantly
- **Severity:** Medium (high-value tabletop UX — players naturally look in the `Roll` tab to start combat instead of hunting in Host controls)
- **Area:** Phone / 3D Battle (`crates/df-playground/src/{pages/screens.rs, phone_kit/, app/seat.rs}`, `crates/df-table-host/src/{battle_session.rs, seat/routes.rs}`)
- **Status:** Fixed in `v0.6.3`
- **Observed (2026-12-11):** Starting a 3D battle on demand currently requires opening `More -> Host controls -> Launch 3D battle` or waiting for the Storyteller to emit `combat_trigger`.
- **Expected:** Add a prominent **`Roll Initiative`** button directly inside the Phone `Roll` tab that immediately launches a live 3D battle (`df-battle` sidecar, picking the matching scene/preset for the current location) and transitions the TV and all phones into combat immediately.

### `ALPHA-130` — Look Studio First Render Needs Explicit `"Edit this image"` Option Alongside `"Try again"` & `"Lock in"`
- **Severity:** Medium (Look Studio UX confusion — players think tapping `"Try again"` is the only way to tweak their generated portrait, tossing a good image instead of editing it)
- **Area:** Phone / Look Studio (`crates/df-playground/src/{look/studio.rs, app/look.rs}`)
- **Status:** Fixed in `v0.6.4`
- **Observed (2026-12-11):** After generating a hero portrait (`"Your first look. Keep it, or try again?"`), the visible buttons are only `Keep it` and `Try again` (which discards the image and regenerates from scratch). Players want to keep the generated image as the edit base and tweak specific details without guessing that `Keep it` leads to the editor.
- **Expected:** Present three unmistakable buttons directly below the rendered portrait: **`Edit this image`** (keeps it as the edit base and immediately opens/focuses `"What should change on this picture?"`), **`Try again`** (discards and generates fresh), and **`Lock in`** (commits the portrait right away if happy).

### `ALPHA-131` — Opening Stinger (`sting-reveal.mp3`) and Intro TTS Start Simultaneously (`0.002ms` Gap)
- **Severity:** Low (audio polish — intro stinger and Storyteller opening voice play right on top of each other)
- **Area:** Voice/Audio / Story/DM (`crates/df-table-host/src/narrative.rs`)
- **Status:** Fixed in `v0.6.3`
- **Observed (`session=13701670`, `2026-12-11T22:22:59.259Z`):** Live server logs showed `PLAYGROUND sound media=sting-reveal.mp3 cue=2 revision=28` at `.259752Z` and `PLAYGROUND sound media=voice-245.mp3 cue=2 revision=28` at `.259754Z` (`0.002ms` apart — batched in the exact same `apply_scene_changes` call!).
- **Expected:** Emit `sting-reveal.mp3` first, then hold `OPENING_STINGER_LEAD_DELAY` (`1_800 ms`) before emitting the opening Storyteller TTS `sound_change` clip (and scheduling narration clear once the clip starts) so the reveal stinger lands cleanly 1.8s before the narrator begins speaking.

### `ALPHA-132` — Discovered Clues Should Actively Flavor `Ask` Prompts & `Act` Suggested Actions
- **Severity:** Low (tabletop continuity & momentum — suggested actions feel richer when grounded in uncovered clues)
- **Area:** Story/DM (`crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Fixed in `v0.6.3`
- **Observed (2026-12-11):** Even though discovered clues are passed in `adventure.active_leads`, `prompt_for_party` (`Ask`) and `suggested_actions` (`Act` cards) don't consistently weave specific uncovered clues into the suggested next moves.
- **Expected:** Explicitly instruct the Storyteller in `STORYTELLER_TURN_INSTRUCTION` to ground `prompt_for_party` and `suggested_actions` in concrete discovered clues from `adventure.active_leads` (when relevant to the current scene or conversation) alongside the immediate moment.

### `ALPHA-133` — Storyteller Misgenders Player Heroes (e.g. Calling Female Hero Silvain `"his"`)
- **Severity:** High (character immersion & basic respect for player-chosen hero presentation)
- **Area:** Story/DM (`crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Fixed in `v0.6.4`
- **Observed (`session=13701670`, `2026-12-11`):** Silvain was created with `Woman` presentation in Look Studio, yet the Storyteller repeatedly narrated `"beside him"` / `"his"` because hero presentation/pronouns are not forwarded in `party` facts or enforced in `STORYTELLER_TURN_INSTRUCTION` / `NPC_DIALOGUE_INSTRUCTION`.
- **Expected:** Forward each seated hero's Look Studio `presentation` and explicit pronouns (`woman` -> `she/her`, `man` -> `he/him`, `androgynous` -> `they/them`) in `build_turn_facts` (`party[]`) AND `build_npc_epistemic_facts`, and explicitly instruct both the Storyteller and NPCs to strictly honor every character's pronouns in narration and dialogue.

### `ALPHA-134` — Scene Plate Cast & Prompt/Reference-Budget Synchronization (Composite Cast Sheet + Budgeted Prompt Architecture)
- **Severity:** High (core visual immersion — heroes & NPCs drift or drop out when cast size exceeds the 3–5 reference image cap and 3,400-char prompt budget)
- **Area:** ImageGen / Narrative (`planning/scene-plate-cast-sync-architecture.md`, `crates/df-table-host/src/{narrative/scene_plate.rs, imagegen/}`)
- **Status:** Fixed in `v0.6.6` (Phase 1–3 complete: `$0` Composite Cast Contact Sheet + 6-section `PromptBudgetConfig` wired into `scene_plate.rs`)
- **Observed (2026-12-11):** Across multi-character scenes (3–6 heroes + multiple NPCs), individual reference image slots hit provider caps (`DEFAULT_REFERENCE_CAP` / `CODEX_MAXIMUM_PICTURES = 5`) and verbose room/hero descriptions compete inside the `3,400`-char prompt cap, causing characters to morph, drop out, or lose sync with the narration.
- **Expected:** Research and design a scalable architecture (e.g., `$0` server-side composite Cast Reference Contact Sheet stitching all active heroes + named NPCs into 1–2 crisp reference grids, strict per-section prompt character budgets that guarantee every present character & staging line fits without truncation, and SAM3 cast-presence verification).

### `ALPHA-135` — Remove Hardcoded 8-Clue Cap & Support Flexible Clue Consolidation / Combining / Removal
- **Severity:** Medium (long-campaign playability — `MAXIMUM_STORY_LEADS = 8` silently drops/caps clues once 8 are collected)
- **Area:** Phone / TV / Story/DM (`crates/df-table-host/src/narrative/turn_loop.rs`, `crates/df-playground/src/clues.rs`, `planning/clue-visual-gallery.md`)
- **Status:** Fixed in `v0.6.5` (`MAXIMUM_CLUE_NOTES = 1_000`, `MAXIMUM_STORY_LEADS = 64`, `POST /play/seat/clues/combine`, Delete/Undo)
- **Observed (2026-12-11, `session=13701670`):** Clues cap out at **8** (`MAXIMUM_STORY_LEADS = 8` in `turn_loop.rs:70`), truncating/blocking further clue accumulation on longer sessions with no way to combine related leads or remove resolved ones.
- **Expected:** Lift the 8-clue cap (unlimited campaign clues in storage with a generous protocol/UI safety ceiling + clean scrolling/pinned display on TV) and give players flexible clue management on the Phone `Clues` tab: **Combine / Consolidate** 2+ clues into a single unified clue (merging summaries and all attached `ALPHA-125` evidence images), **Delete / Dismiss** resolved clues (`ALPHA-126`), and mark clues solved/pinned.

### `ALPHA-136` — Strict FIFO Chat, Speech-Bubble & Voice Presentation Queue (Zero Clobbered Bubbles or Dropped Chats)
- **Severity:** High (priority #1 in `v0.6.5` — destroys active speech bubbles at `117ms` when a player chats while an NPC/Storyteller is speaking or vice versa)
- **Area:** TV / Phone / Story/DM (`crates/df-table-host/src/narrative/turn_loop.rs`, `crates/df-table-host/src/seat/talk.rs`, `crates/df-table-host/src/cast/`)
- **Status:** Fixed in `v0.6.5` (strict FIFO TV speech/voice queue with `active_tv_speech_until`, 2.4s min player dwell, 12s cap)
- **Observed (`session=13701670`, `2026-12-11T22:52:16Z`):**
  - `22:52:16.411Z`: Edric's bubble + `voice-277.mp3` (`37,242` bytes ≈ `9.3s` audio) fired at `revision=27`, and `turn_done` immediately opened the next `ask` without tracking Edric's active playback window.
  - `22:52:16.498Z` (`+86ms`): Silvain submitted a 56-char `kind=talk` line.
  - `22:52:16.528Z` (`+117ms` after Edric started!): `present_player_speech` immediately emitted `edric cue=quiet` and `hero-3 cue=speaking`, wiping Edric's bubble after `117ms` while his 9-second audio was still playing (and vice versa whenever an NPC/Storyteller reply fires right after a player bubble).
- **Expected:** Queue all incoming player chats (`Talk` / `Say` / `Do`) and TV speech-bubble/camera/voice beats in strict **FIFO order**:
  1. Never drop or overwrite an incoming player chat while another turn or NPC clip is playing — hold it in the FIFO queue until the active speaker finishes.
  2. Track `active_tv_speech_until` (audio duration from synthesized clip bytes, plus minimum readable dwell for player speech bubbles) so each speaker's bubble & voice completes cleanly before quieting them and advancing to the next queued chat or NPC reply.

### `ALPHA-137` — Same-Location Turns Repeatedly Supersede & Discard In-Flight 66s Plate Renders (Infinite Starvation + Wasted `$0.15` Renders)
- **Severity:** **Blocker** (freezes the TV display plate on the previous room indefinitely whenever players take turns faster than ~66s, while burning `$0.15` per discarded image!)
- **Area:** ImageGen / Narrative (`crates/df-table-host/src/narrative/{scene_plate.rs, turn_loop.rs}`)
- **Status:** Fixed in `v0.6.4`
- **Observed (`session=13701670`, `2026-12-11T22:53:50Z–22:54:56Z`):** After moving to `Blue Shutter Stall`, `PlateSlot::active_location()` remained `"The Wayfarer's Rest"` while `job=4` (`Blue Shutter Stall`) was rendering (`~66s`). On Turn 30 (`+15s`), Turn 31 (`+35s`), and Turn 32 (`+59s`), the `ALPHA-107` mismatch check (`active_plate_location != current_location`) forced a brand-new render on EVERY turn (`job=4 -> job=5 -> job=6`), bumping `generation` each time so `job=2` (`$0.13`), `job=4` (`$0.15`), and `job=5` (`$0.15`) ALL finished and got silently **discarded** (`generation` mismatch), leaving the TV permanently stuck on `The Wayfarer's Rest`!
- **Expected:** Track `in_flight_location: Option<String>` on `PlateSlot`. When a render for the **same** `current_location` is already in flight, DO NOT trigger or supersede it on subsequent same-location turns (let it finish and update the TV immediately!). Only abort/supersede an in-flight render when the party moves to a **different** location (`location_changed`).

### `ALPHA-138` — TV Clue Board Flickers Repeatedly During Turns (`clue-hidden` Zero-Pixel Overlap Flapping + Class Reset + Entrance Replay)
- **Severity:** Medium (visually distracting on the shared TV during conversation & camera moves)
- **Area:** TV / Clues (`crates/df-playground/src/view/{clues.rs, bubble_layout.rs}`, `crates/df-playground/src/clues.rs`, `assets/playground/theme.css`, `crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Fixed in `v0.6.4`
- **Observed (`session=13701670`, `2026-12-11`):** Players noticed the TV Clues board flickering in and out constantly. Inspection of live logs + `df-playground` revealed four compounding causes:
  1. **`board_covers` uses zero-pixel overlap (`overlap_area > 0.0`)** in `bubble_layout.rs:499-505` / `clues.rs:238-243`: every single camera push/wide rest (9 camera moves across 3 turns in live logs!), narration bar appearance, or left-side bubble causes `.clue-hidden` (`opacity: 0` <-> `opacity: 1`) to flap on and off even for a 1px edge graze.
  2. **`view/clues.rs:204` (`on_animation_end`)** overwrites the entire class attribute (`"kit tv-clues clue-shut"`), wiping `clue-hidden` for 1 flash frame before `place_bubbles()` re-adds it.
  3. **`view/clues.rs:216-223` (`carry_over`)** only sets `clue-redrawn` when the previous board was `clue-open`; redrawing a `clue-shut` board replays `.kit-pane`/`.kit-halo`/`.kit-bloom` entrance animations.
  4. **`turn_loop.rs` (`sync_clue_board`)** emits `SceneChange::Clues` on every turn even when the notes list hasn't changed.
- **Expected:** Require meaningful overlap with hysteresis before toggling `.clue-hidden` (never flap on tiny camera-zoom edge grazes), preserve `.clue-hidden` when folding to `clue-shut`, apply `clue-redrawn` whenever `.tv-clues` is already mounted, and skip redundant `SceneChange::Clues` pushes when notes are unchanged.

### `ALPHA-139` — Emotional Acting Layer for NPC Voices in ElevenLabs (e.g. Whispering, Urgency, Fear, Warmth)
- **Severity:** High (major immersion upgrade — NPCs say the right words, e.g. a hushed whisper, but speak in flat normal volume/tone)
- **Area:** Voice/Audio / Story/DM (`crates/df-providers/src/speech_adapter.rs`, `crates/df-table-host/src/speech/**`, `crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Fixed in `v0.6.4` (end-to-end: `VoiceDelivery` + ElevenLabs `eleven_v3` inline tags/stability + clean `eleven_flash_v2_5` fallback + Storyteller & Pass-2 NPC schemas)
- **Observed (`session=13701670`, `2026-12-11`):** An NPC delivered a line that was narratively supposed to be a whisper, and the words were right, but the ElevenLabs audio came out at normal conversational delivery. `speech_adapter.rs:910-917` currently sends only `model_id: "eleven_flash_v2_5"` and `voice_settings: { "speed": speed }` with no acting/delivery cues or expressive model/settings.
- **Expected:** Add a structured closed-enum emotional delivery / acting layer (`VoiceDelivery` — e.g. `Neutral`, `Whisper`, `Hushed`, `Urgent`, `Frightened`, `Angry`, `Warm`, `Sarcastic`, `Solemn`, `Amused`, `Weary`) emitted by the Storyteller / Pass-2 NPC schema (zero keyword matching!), mapped cleanly to ElevenLabs expressive delivery (inline `eleven_v3` audio tags like `[whispers]` / `[nervously]` + tuned `voice_settings` stability/style/speed + clean display text stripped of tags for TV/Phone speech bubbles!).

### `ALPHA-140` — Music Volume Dips In & Out Abruptly (Harsh Ducking Pump + Instant Nominal Volume Snaps)
- **Severity:** Medium (distracting audio pumping — music feels discontinuous and choppy instead of smoothly riding under dialogue)
- **Area:** Voice/Audio / TV (`crates/df-playground/src/{sound_plan.rs, sound_plan_tests.rs, audio.rs}`)
- **Status:** Fixed in `v0.6.4`
- **Observed (`session=13701670`, `2026-12-11`):** Music volume repeatedly dips sharply and jumps back up between voice clips and tempo changes. Root causes in `sound_plan.rs:33-43` & `audio.rs:963-980`:
  1. `DUCKED_MUSIC_FACTOR = 0.28` (-11 dB drop!) with fast `DUCK_ATTACK_MS = 200ms`, `DUCK_RELEASE_MS = 600ms`, and **zero release hold (`DUCK_HOLD_MS`)**: between back-to-back NPC/narrator lines, music swells up for half a second then slams back down (`pumping`).
  2. Linear gain stepping at `40ms` ticks instead of smooth eased/perceptual ramps.
  3. `sync_music` (`MusicChange::Update`) snaps `deck.track.volume_percent` instantaneously in one frame when Tempo adjusts intensity/volume instead of ramping smoothly.
- **Expected:** Smooth, continuous background music: gentler duck floor (`0.50`), smooth eased attack (`650ms`), release hold hysteresis (`1_600ms`) so back-to-back clips stay smoothly tucked without pumping, gradual eased release (`2_400ms`), `25ms` mix ticks, and continuous smooth ramping of nominal `volume_percent` changes in `audio.rs`.

### `ALPHA-141` — Persistent Character Physical State / Condition Missing From Scene Plate Prompts (e.g. Nell Clean After Being Pulled From a Sewer)
- **Severity:** High (breaks visual continuity between story events and rendered scene plates)
- **Area:** ImageGen / Narrative (`crates/df-table-host/src/narrative/{world_book.rs, turn_loop.rs, scene_plate.rs}`)
- **Status:** Fixed in `v0.6.5`
- **Observed (`session=13701670`, `2026-12-11`):** Nell was just pulled out of a sewer in the story, yet the rendered display plate showed her in her clean baseline character design with no wet grime, mud, or drenched clothes. Both heroes and NPCs only carry their static initial `appearance` string into `build_room_plate_prompt`, with no tracked dynamic visual condition/state field.
- **Expected:** Track a persisted `visual_condition: Option<String>` per NPC (on `StoredSceneNpc`) and per hero (in `WorldBook` / session state), updated by the Storyteller's structured turn output whenever a character's physical appearance changes (e.g. drenched in sewer grime, bloodied, soot-streaked, disguised, carrying a torch/child — and cleared when they wash, heal, or change clothes). Always include non-empty `visual_condition` prominently in `build_room_plate_prompt` (for both heroes and NPCs, explicitly overriding clean baseline clothes/hair while keeping facial identity locked to their reference!).

### `ALPHA-142` — Persist & Restore Tempo Engine State Across Reconnects / Restarts
- **Severity:** Medium (mood continuity — reconnecting or redeploying mid-scene resets high-tension music back to baseline calm instead of preserving the scene's intensity)
- **Area:** Voice/Audio / Tempo / Session Persistence (`crates/df-tempo`, `crates/df-table-host/src/{tempo/, seat/live_state.rs, sessions.rs, narrative.rs}`)
- **Status:** Fixed in `v0.6.5` (`<players_dir>/tempo-state.json` atomic save & restore)
- **Observed (`session=13701670`, `2026-12-11`):** After the `v0.6.3` container restart during a tense scene, players logged back in and the Tempo engine started fresh at baseline instead of resuming the scene's active intensity/mood/track.
- **Expected:** Persist the Tempo engine's current scene state (`mood`, `tension`/`intensity` level, `active_track` media & volume, and per-location intensity snapshot) in `live-state.json` whenever Tempo updates, and restore both the Tempo engine state and active TV music track cleanly when a session resumes/relogs.

### `ALPHA-143` — CI/CD `auto-deploy` Stale-Commit Race Silently Downgraded Live Production (`v0.6.3` → `v0.6.2`)
- **Severity:** **Blocker** (silently overwrote `v0.6.3` with an older queued `v0.6.2` workflow run 3 seconds after `v0.6.3` went live, dropping a live player action with HTTP 502)
- **Area:** CI/CD / Ops (`.github/workflows/demo-release.yml`)
- **Status:** Fixed in `v0.6.4` (and restored `v0.6.3` live immediately)
- **Observed (`2026-12-11T23:10:43Z–23:12:17Z`):** `demo-release` run `48884298727` (`v0.6.2`) ran `auto-deploy` right after `48890755219` (`v0.6.3`) completed and overwrote production back to `v0.6.2` because `cancel-in-progress: false` had no stale-SHA or monotonic-version guard.
- **Expected:** Gate `auto-deploy` on both `github.sha == origin/main` AND a monotonic version check on the host (`version >= current.version`) so an older queued run can NEVER downgrade production.

### `ALPHA-144` — Duplicate NPC Entity & Voice Split on Name Reveal (`"Woman Beneath the Stall"` + `"Nell Bracken"`)
- **Severity:** High (splits one NPC into two characters with two different ElevenLabs voices, duplicates her in scene plate prompts, and breaks SAM3 bubble anchoring)
- **Area:** Story/DM / Voice/Audio (`crates/df-table-host/src/narrative/turn_loop.rs`)
- **Status:** Fixed in `v0.6.5` (`replaces_name` reconciliation + `WorldAtlas::rename_npc` + voice alias carryover)
- **Observed (`session=13701670`, `live-state.json` + `voices.json`):** After `"Woman Beneath the Stall"` revealed her name as `"Nell Bracken"`, `update_scene_npcs` appended `"Nell Bracken"` without retiring `"Woman Beneath the Stall"`. Both coexisted in `scene_npcs` with two distinct ElevenLabs voices (`EXAVITQu4vr4xnSDxMaL` vs `FGY2WhTYpPnrIDTdsKH5`), confusing scene plates and causing **7 consecutive `npc_dialogue_fallback`** drops.
- **Expected:** Support an optional `replaces_name` / rename field in `SceneNpc` and prune/reconcile stale placeholder NPCs against `WorldAtlas` occupants while carrying over the existing ElevenLabs voice ID and SAM3 region alias cleanly.

### `ALPHA-145` — `npc_dialogue_fallback` Fires on 75% of NPC Replies (9 of 12), Dropping Anchored SAM3 Bubbles to DM Narration Box
- **Severity:** High (breaks on-character speech bubbles on TV for most NPC lines)
- **Area:** TV / Story/DM / SAM3 (`crates/df-table-host/src/narrative/turn_loop.rs:4370-4387`)
- **Status:** Fixed in `v0.6.5` (SAM3 rename alias carryover + candidate deduplication)
- **Observed (`session=13701670`, `22:49Z–23:11Z`):** 9 of 12 `npc_epistemic_reply` beats (`Edric` 1×, `Nell Bracken` 7×, `Orrin Pike` 1×) hit `NARRATIVE npc_dialogue_fallback`, falling back from character-anchored speech bubbles to narration box because of NPC rename splits (`ALPHA-144`) and SAM3 candidate confusion when duplicate NPC entries compete.
- **Expected:** Carry over SAM3 region aliases on NPC rename (`ALPHA-144`), deduplicate `build_identify_candidates`, and fall back cleanly to an off-screen/named NPC speaker card instead of DM narration when an NPC isn't yet segmented on the current plate.

### `ALPHA-146` — `HOST media_refused reason=unsigned file=head-3.png` (HTTP 404 on Every Container Restart / Reconnect)
- **Severity:** High (guaranteed broken image 404s on client reconnect after every deploy/restart)
- **Area:** Phone / TV / Client Reconnect (`crates/df-playground/src/app/frames.rs:110-119`, `crates/df-playground/src/path.rs`)
- **Status:** Fixed in `v0.6.5` (`mark_media_links_stale` avoids unsigned 404 bursts on restart)
- **Observed (`22:49:25Z`, `23:10:22Z`, `23:12:05Z`):** Within `<600ms` of every container restart, `frames.rs` calls `forget_media_links()` on `boot_changed` before `/play/seat/view` delivers fresh signed `?ml=` links, causing existing DOM `<img>` requests (`head-3.png`, `plate-*.png`) to fire unsigned URLs and get rejected with `HOST media_refused reason=unsigned` (HTTP 404).
- **Expected:** Avoid clearing `MEDIA_LINKS` until fresh signed links arrive (or defer re-rendering media `<img>` elements on `boot_changed` until the reconnect response populates signed links).

### `ALPHA-147` — 60s Clock Plate Refresh Reverts to Stale `anchor_media` (`Turn 32`), Erasing 16 Turns of Room Changes
- **Severity:** High (visual regression — reverts opened floorboards, rescued NPCs, and scene evolution back to the room's initial arrival plate)
- **Area:** ImageGen / Narrative (`crates/df-table-host/src/narrative/turn_loop.rs:1393-1401`)
- **Status:** Fixed in `v0.6.5` (`clock_refresh_continuity_mode` uses `PreferLatest`)
- **Observed (`session=13701670`, `23:11:34Z`, Turn 48):** `clock_plate_refresh` passed Turn 32's `anchor_media` (`plate-...-6.png`, captured before Nell or Orrin were even out of the sewer!) as the edit base even though Turns 40–47 had dramatically altered the room and cast.
- **Expected:** Use `ContinuityMode::PreferLatest` (or promote `anchor_media` whenever `room_state.state_changes` or `occupants` change significantly) for clock refreshes so background refreshes evolve forward instead of rewinding the room.

### `ALPHA-148` — Telemetry SQLite Indexing Broken (`session` 100% `NULL`, `df.event` Polluted, All Rows Hardcoded `INFO`)
- **Severity:** Medium (breaks read-only OTLP telemetry filtering by session, event kind, and severity)
- **Area:** Observability (`crates/df-table-host/src/observe/sink.rs:269-297`)
- **Status:** Fixed in `v0.6.5`
- **Observed (`telemetry.sqlite3`, 2,186 rows):** `session` column is `NULL` on 2,186/2,186 rows, `df.event` is polluted with `"session13701670"` because `deliver_line` treats the leading `session=<id>` token as the event kind, and all rows hardcode `RecordSeverity::Info` even for errors/refusals.
- **Expected:** Parse optional leading `session=<id>` into the indexed `session` column, extract the actual subsystem + event token for `df.event`, and map error/refused/rejected/failed/warn events to appropriate `WARN`/`ERROR` severity.

### `ALPHA-149` — `SPEECH key_terms_unavailable error=no_layout` Drops STT Vocabulary Biasing Before SAM3 Scan Finishes
- **Severity:** Medium (lower STT accuracy for character/place names right after a scene plate changes)
- **Area:** Voice/Audio (`crates/df-table-host/src/speech/service.rs:556-566`)
- **Status:** Fixed in `v0.6.5`
- **Observed (`session=13701670`, `23:05:03Z`):** Whenever a player speaks during the 7–10s window while SAM3 is still scanning a new plate, `scene_terms` returns empty (`error=no_layout`), losing custom character/location keyterms on STT.
- **Expected:** Fall back to in-memory seated hero names, `scene_npcs`, and `current_location` when the active plate has no SAM3 `layout` yet.

### `ALPHA-150` — Continuity-Edited Plates Return Non-3:2 Reshaped Aspect Ratio (`1602×981` vs `1672×1115`)
- **Severity:** Medium (subtle cover-crop / framing jumps between fresh 3:2 plates and edited plates)
- **Area:** ImageGen (`crates/df-imagery`)
- **Status:** Fixed in `v0.6.5` (canonical `1536×1024` 3:2 guidance + Lanczos3 edit aspect normalization)
- **Observed (`session=13701670`, 5× across `job=2, 9, 10, 12` & post-restart `job=1`):** Fresh renders return crisp 3:2 `1536×1024`, whereas continuity-edited plates returned `1602×981` (`IMAGEGEN reshaped asked=1672x1115 delivered=1602x981 backend=codex-cli`).
- **Expected:** Request explicit `1536×1024` (3:2) aspect preservation on continuity edits and normalize/pad/crop consistently without unexpected framing drift.

### `ALPHA-151` — Production Rolls Log `action=dev_roll` with `seat=none` & Duplicate Skill Prefix in Roll Summary
- **Severity:** Low (telemetry accuracy & minor text polish)
- **Area:** Rules / Story/DM (`crates/df-table-host/src/adapters/dev_check.rs:53`)
- **Status:** Open
- **Observed (`session=13701670`):** All 8 production rolls logged `RULES rolled action=dev_roll ... seat=none`, and `recent_rolls[6]` duplicated the skill prefix (`"Arcana (Intelligence) — Arcana — ..."`).
- **Expected:** Pass actual seat ID and production roll action label into `RULES rolled` telemetry and deduplicate skill labels in roll summaries.

### `ALPHA-152` — 3D Battle Runs on 100% AI Autopilot (Seated Human Heroes Never Pre-Claimed on Launch)
- **Severity:** **Blocker** (human players watch AI take over and auto-roll/auto-move their heroes instead of controlling their own turns from their phones!)
- **Area:** 3D Battle (`crates/df-table-host/src/battle_session.rs`, `crates/df-battle-host/src/{routes.rs, arena.rs, host.rs}`)
- **Status:** Fixed in `v0.6.4`
- **Observed (`session=13701670`, `2026-12-11T23:19Z`):** Seat 3 tapped `Roll Initiative`, launching `34eb266d` with `Bram Ironheart` (`hero-4`), `Silvain` (`hero-3`), and `Adolferu Hiteru` (`hero-2`). Zero `hand_claim` calls were issued on launch or on `WatchHand` connect, so as soon as the 16.2s intro finished, `df-battle` ran AI autopilot for `hero-3` (auto-shot Shortbow), `hero-2` (auto-acted), and `hero-4` (auto-walked 5ft and ended turn) — also making dice rolls fire automatically without player input!
- **Expected:** Pass `claimed_heroes` (every human-seated hero actor ID) in `POST /battle/launch/{level}` and pre-claim them atomically on step 0 BEFORE the first combat tick runs (plus auto-claim in `battle_session.rs` fallback if talking to an older host), so every seated human hero ALWAYS pauses and waits for its player's phone actions and rolls!

### `ALPHA-153` — 3D Battle Visuals & Encounter Roster Don't Reflect Custom Heroes' Look Studio Art or Current Tabletop Scene/Enemies
- **Severity:** High (breaks immersion — `Roll Initiative` drops the party into the hardcoded Church `34eb266d` vs 4 generic Bandits using stock 3D models instead of custom hero portraits/standees and the actual scene enemies)
- **Area:** 3D Battle (`crates/df-table-host/src/battle_session.rs`, `crates/df-battle-host`, `crates/df-battlefield`)
- **Status:** Fixed in `v0.6.5` (Phase 1: dynamic closed-schema SRD 5.2.1 encounter roster, custom Look Studio & NPC portraits, `$0` server-keyed cutout standees on 3D bases)
- **Observed (`session=13701670`, `2026-12-11T23:19Z`):** Even though `BATTLE party loaded heroes=3 names=Bram_Ironheart,Silvain,Adolferu_Hiteru` loaded the party's names/classes/HP, `assets/battle/vfx/manifest.json` hardcoded `"hero-3": "kaelen"`, `"hero-4": "wren"` stock 3D models (and `hero-2` fell through to silhouette) and dropped them into the hardcoded Church level (`34eb266d`) fighting 4 generic Bandits instead of the actual tabletop encounter.
- **Expected:** Implement `planning/narrative-to-battle-architecture.md`: dynamic closed-schema `EncounterSpec` (actual scene enemies mapped to the 330 SRD 5.2.1 stat blocks), `$0` Look Studio / NPC cutout standees in `df-battlefield` WebGPU + real portraits in Turn Order / Intro / Phone Hand, and scene-matched arena/atmosphere.

### `ALPHA-154` — Async 3D Hero Model Generation on Character Lock-In (With Front + Back T-Pose Turnaround Sheet)
- **Severity:** High (core 3D battle visual fidelity — 3D model generation is slow, so kicking it off during character creation guarantees custom 3D hero models are ready before combat starts)
- **Area:** Character Creation / ImageGen / 3D Battle (`crates/df-table-host/src/creation/`, `crates/df-imagery/`, `crates/df-battle-host/`)
- **Status:** Fixed in `v0.6.6` (end-to-end: Look Studio lock-in trigger -> front+back T-pose -> `tripo3d/h3.5/multiview-to-3d` -> baked `-90°` `df_rig::turn_glb_y` -> `fal-ai/meshy/rigging` -> dynamic `/battle/model/{level}/{combatant}.glb` WebGPU render with standee fallback)
- **Observed (2026-12-11):** 3D character model creation takes too long to run at battle start, and single-angle portraits don't give 3D generators accurate back-of-character details (cloaks, shields, armor straps, hairstyles).
- **Expected:** As soon as a player locks in their hero in Look Studio, asynchronously run a metered two-stage background pipeline (non-blocking, with instant Look Studio cutout standee fallback if combat starts early):
  1. Generate a clean **front + back T-pose turnaround sheet** strictly anchored to the hero's locked-in Look Studio reference (`ref-<hero>.png` / `head-<hero>.png`) on a neutral studio background.
  2. Feed the front + back T-pose views into the swappable 3D character mesh/rig pipeline asynchronously so the hero's custom `.glb` is cached and automatically bound in `df-battle-host` / `df-battlefield` by the time combat starts.

### `ALPHA-155` — Descriptive Scene-Transition Status Pill (`"Moving to <Location>"` Instead of Generic `"Updating scene"`)
- **Severity:** Low (UX clarity — players want to immediately tell whether the TV is transitioning to a new location vs. refreshing the current scene)
- **Area:** TV / Narrative (`crates/df-table-host/src/narrative/{scene_plate.rs, turn_loop.rs}`)
- **Status:** Fixed in `v0.6.5`
- **Observed (2026-12-11):** Moving to a new room displays generic `"Updating scene"` on the TV transition indicator, leaving players unsure whether a location move is happening or just an in-place plate refresh.
- **Expected:** When a scene-plate render is triggered by a location change (`location_changed`), display `"Moving to <Location>"` (e.g., `"Moving to The Old Tollhouse"`), reserving `"Updating scene"` for in-place visual refreshes in the same room.

### `ALPHA-156` — Free Roam Plot Drift, Forgotten Canon & Fractal Micro-Stalling (Missing Persistent DM Story Bible / Campaign Spine)
- **Severity:** **High** (core narrative quality — after ~20–30 turns, Free Roam forgets earlier plot events/NPC states, contradicts itself, and stalls for 10+ turns on micro-obstacles like one chest hinge)
- **Area:** Story/DM (`planning/free-roam-story-spine-architecture.md`, `crates/df-table-host/src/narrative/{turn_loop.rs, story_spine.rs}`, `crates/df-table-host/src/seat/live_state.rs`)
- **Status:** Fixed in `v0.6.6` (`story_spine.rs`, `WorldClock`, `CharacterLedger` anti-retcon guard, `ActionChronicle`, `PacingGuard`, Macro vs Tactical clue gate, `DF_TEXT_STORYTELLER_MODEL`, `gpt-6.2-sol`)
- **Observed (`session=13701670`, Turns 71–80, `2026-12-11`):**
  1. **Plot amnesia & retcons:** `MAXIMUM_TRANSCRIPT_TURNS = 16` + `MAXIMUM_STORY_LEADS = 8` evicted all macro-plot facts from Turns 1–64 (the tavern, Eldric, Nell's rescue, Orrin's first rescue, the Crystal Weaver). On Turn 73 the Storyteller put Orrin Pike *back* inside a locked chest; Silvain explicitly called it out (*"Weren't you in the market place after we pulled you out?"*), forcing an on-the-spot retcon (*"a silver thread caught my cuff and dragged me back"*).
  2. **Clue board flooded by micro-steps:** All 8/8 `story_leads` on Turn 80 were micro-beats of opening one single chest (keyhole → taps → peg → loop → crack → hook), wiping every overarching quest clue.
  3. **Fractal micro-stalling:** Opening one chest took **10 consecutive turns** (`71 → 80`) because each successful check spawned another sub-obstacle (iron lock → crystal seam → brass peg → taut loop → hairline crack → cuff hook) instead of resolving the obstacle and advancing the adventure!
  4. **Global `Act` card leak (`ALPHA-111`):** Turn 79 showed Adolferu submitting Silvain's suggested action verbatim (*"...while Adolferu holds steady"*).
- **Expected:** Upgrade Storyteller to `gpt-6.2-sol`, generate & persist a hidden **DM Story Bible / Campaign Spine** (`story-spine.json`) with authoritative in-world **`WorldClock`** (`day`, `hour:minute`, `period`, `weather`) + **Persistent Character & Action Ledger** (`who`, `what`, `place`, `world_time`, NPC `status`), separate Macro Leads from transient scene details, and enforce anti-micro-stalling pacing rules.

### `ALPHA-157` — Shrink TV Dice Roller by 30% & Smooth Narration Box Return-to-Center Transition
- **Severity:** Low (TV visual polish — dice roller feels oversized and narration box snaps abruptly back to center after a roll ends)
- **Area:** TV / Dice (`assets/playground/theme.css`)
- **Status:** Fixed in `v0.6.5`
- **Observed (2026-12-11):** `.tv-roll .kit-roll` / `.tv-roll-wait .kit-roll` occupied `33cqw` (plus a `44cqw` right scrim), and `.tv-caption.tv-narration` snapped its width/padding/font-size back instantaneously when `.roll-gone` toggled instead of gliding smoothly into center.
- **Expected:** Proportionally scale `.tv-roll .kit-roll` and `.tv-roll-wait .kit-roll` to `70%` (`transform: scale(.7); transform-origin: top right;`) with a tighter right scrim (`inset: 0 0 0 68cqw`), and smoothly transition `.tv-caption.tv-narration` (`left`, `bottom`, `transform: translateX(0) <-> translateX(-50%)`, `.kit-narration` width, `.kit-pane` padding/gap, `.kit-nar-line` font-size) over `560ms cubic-bezier(.22, 1, .36, 1)` synced cleanly with `.roll-left` fade-out.

### `ALPHA-158` — Narrative Spellcasting & Healing Broken (Missing Spells/Slots in Storyteller Facts + Zero Mechanical Healing/Vitals Execution)
- **Severity:** **High** (core D&D gameplay — players cannot mechanically cast spells or heal HP via spells, Lay on Hands, or potions during narrative play)
- **Area:** Story/DM / Rules / Hero Vitals (`crates/df-table-host/src/narrative/turn_loop.rs`, `crates/df-table-host/src/creation/{cast.rs, vitals.rs}`, `crates/df-table-host/src/persona/check/flow.rs`)
- **Status:** Fixed in `v0.6.5` (`creation/narrative_magic.rs`, hero magic/vitals facts in `turn_loop.rs`, closed-schema `magic_action`, and mechanical phone healing rolls)
- **Observed (`session=13701670`, Turn 92, `2026-12-11`):**
  - Adolferu (`hero 2`, `1/2` Level-1 spell slots left) said: *"I cast Cure Wounds on Silvain if I have it prepared and a spell slot available."*
  - Storyteller replied: *"Silvain stands within reach of Adolferu’s healing touch, just two hit points short of full health. **Adolferu’s prepared spells and remaining spell slots are unconfirmed, so the casting is still pending.**"*
  - Silvain stayed stuck at `8/10 HP` and Bram stayed at `0/11 HP` (despite `5/5` Lay on Hands and `2/2` Level-1 slots).
  - **Root Causes:**
    1. `build_turn_facts` (`party[]`) never sends each hero's prepared spells, cantrips, remaining spell slots, spellcasting modifier, or healing features (`lay_on_hands`, `second_wind`) to the Storyteller, so the DM literally cannot verify whether a hero has `Cure Wounds` prepared or a slot left!
    2. `turn_loop.rs` has **no mechanical spell-cast or healing/vitals execution path**: `InboxEntry::Cast` only converts a phone cast into a text string without rolling healing dice or calling `creation::apply_vitals(..., VitalsChange::Heal { amount })`, and `StorytellerTurn` has no closed-schema `spell_cast` / `healing_action` field to spend slots/features, roll real SRD 5.2.1 healing dice (e.g. `2d8 + spellcasting_mod` for 2024 `Cure Wounds`), show the TV healing roll card, and mechanically update the target hero's HP in `hero-states.json` + TV party strip!
- **Expected:**
  1. Forward each seated hero's live `vitals` (`current_hp/max_hp`, `spell_slots`, `features` like `lay_on_hands`/`second_wind`, `hit_dice`) AND `prepared_spells` / `cantrips` / `spellcasting_modifier` in `build_turn_facts` (`party[]`).
  2. Add a closed-schema mechanical `narrative_effect` / `healing_and_spell_request` on `StorytellerTurn` (plus direct mechanical handling on `InboxEntry::Cast`) that validates through `creation::cast_spell_from` / `df-rules`, rolls real SRD 5.2.1 healing/damage dice on the TV dice roller, calls `creation::apply_vitals(app, target_hero, VitalsChange::Heal / Damage / UseFeature / ShortRest / LongRest)`, and immediately refreshes the TV party HP bars and phone sheets!

### `ALPHA-159` — Battle Music & Spend Records Double-Billed `O(N²)` Across Repeated Battles
- **Severity:** **Blocker** (financial overcharge — Battle #2 billed `$1.104` for ONE `$0.552` ElevenLabs music call by re-billing Battle #1's `id=1`!)
- **Area:** Billing / 3D Battle (`crates/df-table-host/src/battle_session.rs:1881`, `crates/df-battle-host/src/spend.rs:327-344`)
- **Status:** Fixed in `v0.6.6` (`?after_id=` server filter + persisted per-level high-water mark in `battle_spend_sync.json`)
- **Observed (`full-live-audit-1909.log`, Battle #2):** `df-battle` made 1 `music_v2` call (`id=2`, `$0.552`), yet `battle_session` billed BOTH `id=1` and `id=2` (`$1.104` total) because `launch_battle` creates a fresh empty `billed_spend_ids` set each launch and `records_for_level` returns the full cumulative history.
- **Expected:** Persist `billed_spend_ids` (high-water mark) per session/level across launches AND filter acknowledged records (`?after_id=` / `synced_through_id`) in `df-battle-host/src/spend.rs`.

### `ALPHA-160` — 3D Battle Audio Preloader Triggers 60× Nginx HTTP `429` (`limit_conn df_ws 32`) in 1s — Permanently Muting ~60% of Battle SFX & Music
- **Severity:** **Blocker** (silences battle SFX, tension score, combat sting, and replay fetch on battle load!)
- **Area:** 3D Battle / Audio / Nginx (`crates/df-battlefield/src/audio_mixer.rs:454-530`, `deploy/demo/nginx/dungeonflux.conf`)
- **Status:** Fixed in `v0.6.6` (Nginx live-patched in `v0.6.5`; `audio_loader.rs` 4-fetch concurrency cap + transient retry/backoff in `v0.6.6`)
- **Observed (`2026-12-12T00:07:41Z`, 60 nginx errors in 1s):** `audio_mixer.rs` fired 95+ simultaneous HTTP/2 fetches on manifest load; Nginx `limit_conn df_ws 32` rejected 59 streams + 1 `df_gameplay` burst with HTTP `429`, and `audio_mixer.rs:528` permanently locked each failed sound as `Loaded::Failed` with zero retry.
- **Expected:** Cap `audio_mixer.rs` preloading to 4–6 concurrent fetches with retry on transient `429`/network errors (never locking `Loaded::Failed` permanently), and scope Nginx `limit_conn df_ws` to WebSocket upgrades / raise multiplexed HTTP/2 static asset limits with caching.

### `ALPHA-161` — `WatchBattle` & `WatchHand` Idle Spin-Loop (`arena.advance()` Bumps `state_version` Every `1.2s` Forever)
- **Severity:** High (`+1,921` empty ticks on ended battle; `32× 34.7 KB = 1.11 MB` identical snapshots pushed while waiting on `hero-3`!)
- **Area:** 3D Battle (`crates/df-battle-host/src/arena.rs:1130-1184, 1353-1372`)
- **Status:** Fixed in `v0.6.6` (notify only on real mutation + park `paced_ticks` on `ended`)
- **Observed (`full-live-audit-1909.log`):** `paced_ticks` wakes every 1.2s forever even when ended/waiting and `arena.advance()` unconditionally calls `self.notify()`, spamming 35 KB gRPC snapshots with zero state change.
- **Expected:** Only call `self.notify()` when `advance()` actually mutates state/feed/hand/holds, and stop/park `paced_ticks` once `phase == ended`.

### `ALPHA-162` — `NARRATIVE plate_cancelled` Never Kills the Underlying `codex-cli` Render Job (`14/20` Cancelled Plates Still Ran 65s & Billed `$2.06`)
- **Severity:** High (wasted `$2.06` across 22 min + saturated host with `running=2` concurrent 65s `codex-cli` processes)
- **Area:** ImageGen / Narrative (`crates/df-table-host/src/imagegen/service.rs`, `crates/df-table-host/src/narrative/scene_plate.rs`)
- **Status:** Fixed in `v0.6.5` (cooperative `ImageGenerator::cancel(job_id)` killing `codex-cli` processes + wired into `PlateSlot`)
- **Observed (`full-live-audit-1909.log`):** `replace_render_task` only aborted the outer Tokio waiter without cancelling the `ImageGenerator` job or killing the `codex-cli` child process, so all `14/20` cancelled renders still ran to completion and billed `$0.15` each.
- **Expected:** Add `ImageGenerator::cancel(job_id)` that aborts the worker task / kills the child process and skips storing & billing when cancelled, and call it from `PlateSlot::replace_render_task` / `stop`.

### `ALPHA-163` — Launching a 3D Battle Still Fires a 67s `$0.165` Scene Plate + SAM3 Scan + Detached `-damage` Roll Card Over the Active Battle
- **Severity:** High (wasted `$0.165` + stale damage roll card popping over active 3D combat)
- **Area:** Story/DM / 3D Battle (`crates/df-table-host/src/narrative/turn_loop.rs:4140, 4659`, `crates/df-table-host/src/persona/check/flow.rs:1666-1689`)
- **Status:** Fixed in `v0.6.6` (plate guard in `v0.6.5` + delayed `-damage` roll card guard in `flow.rs` in `v0.6.6`)
- **Observed (`full-live-audit-1909.log`, Turn 96):** Immediately after `BATTLE launched`, `turn_loop` fired a 66.7s scene plate + SAM3 scan + `character_matches` vision call, and a delayed `-damage` roll card fired after battle launch.
- **Expected:** Gate `render_plate` and delayed roll cards on `!battle_launched && !app.battle_session().status().active`.

### `ALPHA-164` — Uncached `GET /v1/voices` Fires on 100% (`9/9`) of Elder / Non-Stock NPC Speech Lines (`+67–101ms` Every Line)
- **Severity:** High (unnecessary network latency + ElevenLabs rate-limit risk on every NPC line)
- **Area:** Voice/Audio (`crates/df-table-host/src/speech/service.rs:1243-1265, 1676-1691`)
- **Status:** Fixed in `v0.6.5` (15-min TTL `/v1/voices` cache + verified Elder NPC cache)
- **Observed (`full-live-audit-1909.log`):** `matches_profile_without_catalog` returned `false` for `VoiceAge::Elder`, triggering a live uncached `GET /v1/voices` (`50–101ms`) on all `9/9` `orrin_pike` speech lines.
- **Expected:** Cache `listed_voices()` in memory with a 15-minute TTL and remember verified `(npc, voice_id, gender, age)` casts so already-matched NPC voices never re-query `/v1/voices`.

### `ALPHA-165` — Free Roam STT Vocabulary Biasing Broken (`terms=1` on 3/3 Transcriptions — Zero Hero/NPC Names Sent)
- **Severity:** High (degraded voice recognition for custom hero & NPC names in Free Roam)
- **Area:** Voice/Audio (`crates/df-table-host/src/speech/service.rs:558-586`)
- **Status:** Fixed in `v0.6.5`
- **Observed (`full-live-audit-1909.log`):** Even when SAM3 had anchored 4 characters, `shown_cast` only looked up `personas/<id>.json` (absent in Free Roam) and never merged `fallback_scene_terms()`, sending only `terms=1` (`painters_day`).
- **Expected:** Always merge `fallback_scene_terms()` (seated hero display names, active `scene_npcs`, current Atlas place name) into `scene_terms()` even when `shown_cast` succeeds.

### `ALPHA-166` — Background Scene-Plate Arrival Wipes Active NPC Speech Bubble Mid-Sentence
- **Severity:** High (cuts off NPC dialogue bubble while ElevenLabs audio is still playing!)
- **Area:** TV / Narrative (`crates/df-table-host/src/narrative/scene_plate.rs:1639-1675, 1884`)
- **Status:** Fixed in `v0.6.5`
- **Observed (`full-live-audit-1909.log`, Turn 83):** `plate-...-23.png` landed right after `orrin_pike` started a 9s voice clip and `quiet_anchored_bubbles_changes(&[], &[])` immediately silenced Orrin's bubble mid-sentence.
- **Expected:** Preserve any actively speaking `CueKind::Speaking` character across a plate swap (converting to/keeping a named speaker card until SAM3 re-anchors) instead of quieting mid-sentence.

### `ALPHA-167` — `df-table-host` Polls `GET /battle/state` Every `500ms` (`242` Calls = 40% of Battle Logs)
- **Severity:** Medium (loopback HTTP/serialization churn & log flooding during battles)
- **Area:** 3D Battle (`crates/df-table-host/src/battle_session.rs:92`, `crates/df-battle-host/src/routes.rs:1711`)
- **Status:** Fixed in `v0.6.6` (`2_000ms` poll + `ETag`/`304 Not Modified` + unchanged log suppression)
- **Observed (`full-live-audit-1909.log`):** `242` `BATTLE state served` lines (`77×` on identical `feed=37`) at 2 Hz.
- **Expected:** Relax `WATCH_POLL_INTERVAL` to `2_000 ms` (or use ETag/status endpoint) and suppress duplicate unchanged `state served` info log spam.

### `ALPHA-168` — Tempo Music Thrashing (`mystery <-> tension` Ping-Pong `13×` in 22 Min on `15s` Dwell Floor)
- **Severity:** Medium (distracting constant music crossfades on every single turn in the same room)
- **Area:** Voice/Audio / Tempo (`assets/playground/adventure.music.json:15`, `crates/df-tempo/src/presentation.rs:549`)
- **Status:** Fixed in `v0.6.5` (`50s` non-interrupting dwell floor + `"interrupts": true` for `action`/combat)
- **Observed (`full-live-audit-1909.log`):** `16` full track crossfades in `22` minutes (`13×` `mystery <-> tension` ping-pong, hitting `15,007–15,009ms` `min_dwell_ms` 3×).
- **Expected:** Raise non-interrupting `min_dwell_ms` from `15,000 ms` to `50,000 ms` (keeping `combat_start` / `victory` as immediate interrupts) so scene music breathes smoothly instead of flipping every turn.

### `ALPHA-169` — 3D Battle Intro Unacknowledged (`16.8s` Timeout, `played=false`) + Redundant `squares=0` `move hold` + Missing `goblin` Sprite Art
- **Severity:** Medium (16.8s dead wait on battle start, extra 1.58s stationary attack stall, missing goblin sprite art)
- **Area:** 3D Battle (`crates/df-battlefield/src/intro_page.rs`, `crates/df-battle-host/src/{intro.rs, models.rs, vfx.rs}`)
- **Status:** Fixed in `v0.6.6` (session-scoped intro POST + display header + retry, suppressed redundant `squares=0` move hold under dice hold, guaranteed silhouette fallback)
- **Observed (`full-live-audit-1909.log`):** `BATTLE intro end ... reason=timeout held_ms=16801 played=false`, `move hold squares=0 ms=1577` overlapping `dice hold`, and `missing_art=tamsin,goblin,skeleton,zombie`.
- **Expected:** Fix TV intro-end POST path under `/s/<sid>/battle` proxy, avoid redundant `squares=0` move holds when `dice hold` covers the attack, and ensure clean art/fallback for `goblin`/`skeleton`/`zombie`.

### `ALPHA-170` — No-Op `PLAYGROUND narration_clear` Spam (`24/47`) & `turn_done` Misreporting `npc_voiced=false` on Post-Roll NPC Turns
- **Severity:** Low (unnecessary TV revision churn & misleading telemetry on post-roll NPC turns)
- **Area:** TV / Narrative (`crates/df-table-host/src/playground/`, `crates/df-table-host/src/narrative/turn_loop.rs:4327`)
- **Status:** Fixed in `v0.6.5`
- **Observed (`full-live-audit-1909.log`):** `24` of `47` `PLAYGROUND narration_clear` events fired when no narration box was active; all 3 post-roll NPC turns logged `turn_done ... npc_voiced=false` despite `post_roll_reaction_done ... npc_voiced=true`.
- **Expected:** Elide `ClearNarration` when `scene.narration` is already `Clear`, and OR `post_roll` `npc_voiced` into `turn_done`.

### `ALPHA-171` — Per-Class, Per-Species & Per-Fighting-Style Battle Animation Variety (29 Shared Mixamo Clips)
- **Severity:** Medium (all 3D heroes and NPCs previously shared only 9 clips, with `parry`/`dodge` falling back to `hurt`)
- **Area:** 3D Battle (`assets/battle/models/{manifest.json, clips/*.clip.json}`, `crates/df-battlefield/src/{models.rs, animator.rs, model_stage.rs}`, `crates/df-battle-host/src/models.rs`)
- **Status:** Fixed in `v0.6.6` (20 new `+Z` Mixamo clips imported at 30fps, 10 styles, 12 SRD classes, 9 species gaits, multi-clip variant pools, real parry/block/dodge/thrown clips)
- **Observed (2026-12-11):** Every combatant shared identical idle/walk/run/attack animations regardless of class, species, or fighting style, and missed attacks played `hit_reaction`.
- **Expected:** Data-driven 4-tier animation resolution (`anim_style` -> `class_id` -> `species_locomotion` -> base `states`) with deterministic multi-clip variant cycling and dedicated parry/block/dodge/thrown clips.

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
