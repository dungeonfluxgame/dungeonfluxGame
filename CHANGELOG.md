# Changelog

Record every integrated commit once, in six-hour work blocks. Close a shorter
final block when the work session ends; put the newest block first and retain
completed blocks. Record timezone-aware boundaries, starting/ending revisions,
and commit hash/subject in integration order, including merges and root commits.
Use revision ranges, not author-time filtering. The first baseline is empty;
subsequent blocks begin at the prior ending revision. Exclude dungeonflux.old.
The coordinator is the single writer.

A changelog commit cannot record its own hash. Close a block at the reviewed
integration commit, then commit this record separately. Carry that bookkeeping
commit into the next block: keep the recorded ending revision as the next
baseline and capture baseline..HEAD, which includes the bookkeeping commit.
Do not invent a self-hash or silently discard metadata commits.

## 2026-12-16T21:20:24-05:00 to 2026-12-16T22:25:29-05:00

Range: c686f088..23085b08

- 8212c7e2 - fix(playground): connect embedded phone live to 3D battle controller (v0.14.11)
- 23085b08 - fix(playground): release ephemeral battle seats on non-battle scenario swap (v0.14.12)

## 2026-12-16T15:16:35-05:00 to 2026-12-16T20:52:08-05:00

Range: 1c9f947b..c686f088

- a66700c8 - chore(playground): prune dated scenarios and stale pre-12/15 characters (v0.14.3)
- 60627925 - feat(playground): add live 3D Battle scene scenario with framed Studio overlay and dev battle proxy preview (v0.14.4)
- d9f9ac25 - feat(playground): expose all Studio controls as /playground URL query params with live URL sync (v0.14.5)
- b38ba0a9 - feat(battle-view): load saved replay by default in 3D Battle scene and expose Lua/HTTP/MCP spawn, transition & configure APIs (v0.14.6)
- 6370677e - feat(battle): wire live phone controller to 3D battle scene and align default to R41 Slufter warband (v0.14.7)
- d382d231 - fix(battle-proxy): issue dev display cookie on /battle iframe load and leave playground 10v10 unclaimed until claimed on phone (v0.14.8)
- 5af0d0c3 - feat(playground,battlefield): add 24/30/60/off frame limiter and shared responsive TV HUD rail for squished Playground views (v0.14.9)
- c686f088 - feat(battlefield): respect Playground 720p/1080p render targets live (v0.14.10)

## 2026-12-16T09:07:41-05:00 to 2026-12-16T14:54:22-05:00

Range: f8e6fdc1..1c9f947b

- 1b8a2d73 - feat(narrative,lua,playground): hot-reloadable Lua policy APIs, 40-issue playtest fixes, & R1-R5 dialog upgrades (v0.13.0)
- 81b7a471 - refactor(narrative,playground,lua,css): decompose turn_loop into 15 modules, unify shared UI/CSS/Lua component libraries (v0.13.1)
- a32f4453 - refactor(table-host,playground,battlefield): decompose 11 monoliths into 97 modules & unify shared UI kit (v0.13.2)
- a7fbf5e3 - refactor(workspace): Wave 3+4 decompose 29 large files into ~195 modules across 10 crates (v0.13.3)
- 53b33fa3 - refactor(workspace): Wave 5 decompose all 42 remaining >=1.5k files, unify UI kit/CSS tokens/Lua helpers & fix account mirror bug (v0.13.4)
- f6eca313 - feat(workspace): Wave 6 Lua gameplay offloads, dev Lua CRUD/MCP, runtime toggles, 16:9 720p/1080p lock, perf/security fixes & monolith splits (v0.14.0)
- 0248799d - style(playground): redesign Studio console as two-tier obsidian-brass director UI & toggle inspector (v0.14.1)
- 1c9f947b - style(playground): keep Studio top toolbar razor-thin and single-row inline (v0.14.2)

## 2026-12-15T17:42:37-05:00 to 2026-12-15T20:07:35-05:00

Range: 1557cbff..f8e6fdc1

- 75d926ce - feat(roleplay,creation): storybook composition stage, multi-POV prewarm, 13-emotion cutouts & Tripo3D preview (v0.10.0)
- 507cf360 - feat(roleplay,creation): wire live storybook canvas sync, prewarm scheduler & Look Studio expression gallery (v0.10.1)
- 98ad376c - chore: sync Cargo.lock for v0.10.1
- 8d84dbe1 - feat(roleplay): sandboxed Lua 5.4 roleplay engine, rp.* host API & zero-rebuild hot-reload (v0.11.0)
- 75988b81 - feat(ui,lua): runtime Lua full UI CRUD, live DOM patcher & single top-left Back button (v0.12.0)
- 5955012d - feat(look,lua): live 14-emotion grid UI, Lua expressions API & dev-mode pipeline wiring (v0.12.1)
- f8e6fdc1 - feat(imagery,playground): chroma-key green screen with edge despill & remove fake past campaigns (v0.12.2)

## 2026-12-15T10:47:12-05:00 to 2026-12-15T13:50:37-05:00

Range: f8f05832..1557cbff

- bde0cfe2 - fix(battle): R33 Lua shield_block/pcall hardening, specular headroom, emerald chroma & MSAA hysteresis (v0.9.38)
- 86af32bf - fix(battle): R34 5-pillar Hollywood image polish, Stone's Endurance shield_block/brace, AoE blast recoil & 0-dmg pain gate (v0.9.39)
- b99df748 - feat(battle): R35 Hollywood telephoto lenses & bokeh, solid-bystander framing, emerald chroma, Fireball peak rolloff & shield_block fix (v0.9.40)
- 6d924d50 - feat(battle): R36 cinema track lens/pitch, 4-angle crit cuts, ogre framing, zero bar leak & dodge/disengage cues (v0.9.41)
- fd8f20f8 - feat(battle): R37 eye-level melee pitch cap, cross_crit, 550ms idle-flash guard, tight iris/bokeh & dodging cue (v0.9.42)
- f8b2a161 - feat(battle): R38 450ms clip-load grace, 180-deg flip=500, idle_flash early return, pass/receive pitch cap & Iris portrait (v0.9.43)
- aaa1c288 - battle: R39 distinct Iris portrait/rig, coverage pitch caps, chant preload & timing, arrival_lift clamp, idle_flash focus lock (v0.9.44)
- 04a78618 - battle: R40 bespoke Iris portrait & lyra rig, Spirit Guardians rise audio, chant v3/2.05x & engine is_acting hold, smoothstep arrival_lift (v0.9.45)
- 1557cbff - battle: R41 bust Iris portrait cache, one-shot is_acting, chant v0/1.85x & Nox 600ms lead-in, landing/return pitch caps (v0.9.46)

## 2026-12-15T04:38:12-05:00 to 2026-12-15T10:30:34-05:00

Range: f0d7df83..f8f05832

- 9ebb9a3e - chore(battle): Hollywood R14 corpse-safe idle scheduler, last_action_end_ms, full wrist clamps, 648p budget, climax score & stall telemetry (v0.9.18)
- 919e751f - chore(battle): Hollywood R15 4-slot priority cloth cap, take-aware 540p/648p budget, full df-rig clamps, paralyzed stunned & climax music (v0.9.19)
- 3f00035f - chore(battle): Hollywood R16 settling-priority cloth, alternating crit cuts, 6-row TV ladder, 3-slot idle pose cap & 500ms rig cut-reset (v0.9.20)
- 99247dd5 - chore(battle): Hollywood R17 single-pass crowd models, visible shadows, 1-slot exchange pose, 24m splat LOD0, fallen-cloak settle burst & compact 6-row TV ladder (v0.9.21)
- ededd451 - chore(battle): Hollywood R18 fix 2.33x splat focal_px bug, preserve fallen corpse cloth across frustum culls, 1.0s settle & strict 4-slot cloth cap (v0.9.22)
- 48f356a7 - perf(battlefield): Round 19 — zero-freeze splat streaming, prone corpse cape drape, and audio beat sync (v0.9.23)
- 760452f7 - perf(battlefield): Round 20 — off-thread WebCodecs splat decode, full fallen-cape drape, multi-kill audio, instant ladder snap (v0.9.24)
- fdae6790 - fix(battlefield): Round 21 — prone skin_contact cape release, culled cloth isolation, -1.4dBTP limiter, group-hit smudge fix (v0.9.25)
- 0ca29a76 - fix(battlefield): Round 22 — stage-clock stall clamp, full prone drape, unified 15x6 settle, theatrical audio dynamics (v0.9.26)
- 7f6ba580 - fix(battlefield): Round 23 — monotonic stage clock, 450ms body-fall sync, AoE pain stagger, off-screen corpse settle (v0.9.27)
- 9f6775f6 - fix(battlefield): lossless telemetry, physical body-fall thuds, calibrated visual audio sync (R24, v0.9.28)
- a70f21fa - fix(battlefield): 30 FPS smooth crowd cloth simulation & -2.5 dBFS AAC headroom (R24, v0.9.29)
- 0e46091e - fix(battlefield): 40ms A/V sync, restored death vocals, 8ms CPU pose + 30fps cloth, hold-through-impact camera (R25, v0.9.30)
- f412f02c - fix(battlefield): 31-41deg spell_pass, Shatter boom sync, monotonic AoE pain stagger, Lua combat defense/paralyze/recoil, CAS sharpness (R26, v0.9.31)
- eab9007d - feat(battlefield): 1080p/900p crowd res, 4x MSAA, foreground fog depth fix, High Fantasy print, HDR steel bloom, Lua shove/recoil/javelin fixes (R27, v0.9.32)
- 1ec31d62 - battle: R28 fix motions.lua P0, HDR spell bloom, emerald grade, 2K shadows, and GPU pacing (v0.9.33)
- ffc505be - battle: R29 visible-actor 4x MSAA, fixed 1080p cuts, emerald grass grade, and Lua contact sync (v0.9.34)
- 0c868c10 - battle: R30 full-warband 4x MSAA without buffer churn, emerald meadow & neutral shadows, blast-centroid AoE ripple (v0.9.35)
- 04c3c0e2 - battle: R31 emerald chroma rotation, 1080p + 14-actor 4x MSAA without churn, single vignette, bloom threshold 1.35, Bus::Voice 8 (v0.9.36)
- f8f05832 - battle: R32 sunlit p50 pull-down, uniform emerald meadow, bloom clip fix, 17-actor MSAA, stone_endurance brace, 30ms boom sync (v0.9.37)

## 2026-12-14T22:18:53-05:00 to 2026-12-15T04:07:32-05:00

Range: 52eaf092..f0d7df83

- 591eb866 - feat(battle): add runtime host/Lua controls, 10 scene manifests & fast WASM dev profile (v0.9.0)
- 63259a40 - fix(ik): ground feet on voxel slopes, align ankles, fix spinning knee poles & remove stop flicker (v0.9.1)
- 4f8d0e29 - feat(vfx): add universal blade-tip swing smear ribbon for all bladed weapons (v0.9.2)
- 1069c034 - feat(battlefield): rear-camera controls, upper-body/crouch layering, FootHandoff tween, cloth & M-mute (v0.9.3)
- 7d203cdc - feat(lua): add data-driven action-reaction choreography table, down/faint variety & choreo_gauntlet (v0.9.4)
- 64bdd9e1 - chore(battle): set Slufter - Texel (74a03f36) as default battle map (v0.9.5)
- fc6498a8 - fix(battle): enforce SRD 5.2.1 combat rules, expand AI legal-action coverage, and tune Slufter camera (v0.9.6)
- a5e437b4 - feat(battle): Hollywood camera framing, army continuity, coastal marsh audio, and choreography fixes (v0.9.7)
- cd353d18 - fix(battlefield): unify save HUD, per-strike damage, 10v10 cloth GPU, and unique portraits (v0.9.8)
- 3f9ded0f - fix(battlefield): per-strike reveal sync, cast-save HUD, 15Hz crowd pose, staff clearance, master limiter (v0.9.9)
- d53fcaf2 - fix(battlefield): shadow stability, told_by turn ownership, damage reveal sync, broadcast loudness, and HUD polish (v0.9.10)
- 17ef1cb7 - fix(battlefield): brickwall -3.2dBTP limiter, shadow hysteresis, 2.4s area hold, no mid-shot ghosts, Lua condition reactions (v0.9.11)
- f0f05ff6 - chore(battle): Round 8 transparent broadcast limiter, casualty continuity, looping Lua condition poses (v0.9.12)
- fe464b73 - fix(battle): Round 9 orchestral score, zero-stipple binary visibility, limb/IK & ragdoll anatomy fixes, Lua condition choreography (v0.9.13)
- c6648ba9 - fix(battle): Round 10 combat score escalation, symmetric 6s crit cooldown, shield/haft/paralysis anatomy, crowd cloth & death pose caching (v0.9.14)
- a42cdcb2 - fix(battle): Round 11 lossless 16k telemetry, bystander-aware spell_pass, oldest-overdue crowd posing, Bram swivel guard & Rusk downhill sole plant (v0.9.15)
- 302ef5c7 - fix(battle): Round 12 100%-complete 80ms telemetry drain, early combat music escalation, 420ms strike window, cut-reveal pose budget & smooth Bram rest_pitch (v0.9.16)
- f0d7df83 - chore(battle): Hollywood R13 visible-idle priority, clamped Bram dt_s, 576p 10v10 render budget (v0.9.17)

## 2026-12-14T09:57:06-05:00 to 2026-12-14T09:57:06-05:00

Range: 04e42398..52eaf092

- 52eaf092 - Record the integration history through v0.8.0

## 2026-12-14T09:20:42-05:00 to 2026-12-14T09:56:59-05:00

Range: ae1dbcd7..04e42398

- 01435027 - Keep local battle data out of builds and streamline the hygiene scan
- 04e42398 - Bring runtime animation, battle presentation and character creation to v0.8.0

## 2026-12-12T12:39:30-05:00 to 2026-12-12T12:58:11-05:00

Range: 18b332b4..ae1dbcd7

- 97558c9b - Narrative Engine v2: unified bi-temporal memory, living worlds, emotional arcs, expressive ElevenLabs v3 TTS, and runtime env defaults (v0.7.0)
- ae1dbcd7 - Fix 3 Rust 1.98 test-target clippy lints in df-table-host and df-playground (v0.7.1)

## 2026-12-11T21:50:15-05:00 to 2026-12-11T22:48:52-05:00

Range: 738c5b85..18b332b4

- c261a190 - v0.6.6: async Tripo H3.5 3D hero pipeline, 29 class/race/style animations, WASM Brotli pre-compression, Campaign Spine, battle blockers & df-rig weapon sockets
- 18b332b4 - v0.6.7: 3D battle weapon rigging & 20 SRD weapons, WebP/caching/bridge network optimization & optional Living Storyboard Collage mode

## 2026-12-11T15:15:39-05:00 to 2026-12-11T20:02:18-05:00

Range: d7642a87..738c5b85

- ff87d78c - v0.5.9: tempo cooling/crossfade/ducking, fast NPC, live clues/talk-to, journal, hard move plate check & +3s dice hold
- d76171c4 - v0.6.0: wire live 3D battle engine sidecar, session routing, autonomous combat & Host controls
- 27cfca7b - chore: sync Cargo.lock workspace version to 0.6.0 and add AI companions blueprint
- 76daad5f - v0.6.1: direct NPC-to-NPC loops, post-roll reactions, mobile Talk layout, dice fade & Chrome halo fix
- b5a6cb23 - v0.6.2: SAM3 fal.ai metering, persistent bags, editable input, gaze/staging & room-scoped plates
- b06e3935 - v0.6.3: Roll Initiative button, Hero-3 & ref-3 fix, child voices, stinger lead & clue-flavored Act
- 65c68266 - v0.6.4: battle human pre-claim & UI/UX, ElevenLabs v3 acting, plate/clue/music fixes & NPC portraits
- 738c5b85 - v0.6.5: dynamic SRD 5.2.1 battle roster & standees, narrative spellcasting/healing, unlimited visual clues, FIFO speech queue, cooperative plate cancel & polish

## 2026-12-11T08:37:03-05:00 to 2026-12-11T14:02:51-05:00

Range: ff61c52f..d7642a87

- 4b827312 - fix(alpha): v0.5.4 round-3 playtest fixes, prod parity & Codex backend
- 7d10bd33 - v0.5.5: Codex image speed, SAM3 NPC bubbles, TTS 1.2x + gender voices, live resume, cover crop & atlas core (ALPHA-049..061)
- edc47993 - v0.5.6: Room Blueprints, Living Atlas 1B map/travel, 60s clock plate, banner restore, music auto-prepare & mobile hero picker (ALPHA-062..067)
- 80e5ba65 - fix: isolate NPC epistemic knowledge, lock 35mm photorealism, add cinema lenses & fix Story speaker names (v0.5.7)
- d7642a87 - fix: Look Studio UX & trait translation, creation button/background polish, lobby hero inspector, player speech bubbles & NPC gender alignment (v0.5.8)

## 2026-12-11T01:01:40-05:00 to 2026-12-11T01:01:40-05:00

Range: 4b0c9608..ff61c52f

- ff61c52f - fix(table-host): fix session host check, HTTPS cookie helper, and remove unused bounded_requests (v0.5.3)

## 2026-12-10T18:53:54-05:00 to 2026-12-11T00:40:09-05:00

Range: de6ef243..4b0c9608

- 9ffea554 - feat: wire alpha dev login, live df-table Docker deploy, and SRD/perf fixes (v0.4.1)
- 1a8fc859 - fix: extract playground WASM packager script out of Dockerfile (v0.4.2)
- 7dc32b25 - fix: install cmake in demo Dockerfile for joltc-sys build (v0.4.3)
- cf8a300b - fix: install clang and libclang-dev in demo Dockerfile for joltc-sys bindgen (v0.4.4)
- e438ea85 - fix: link libstdc++ for df-table joltc-sys binary in demo Dockerfile (v0.4.5)
- 94f96f82 - feat: session-scoped TV/player URLs, 3-tier video finisher ladder, full model pool billing, and TV media signing (v0.5.0)
- dd0512b4 - fix(alpha): resolve playtest issues ALPHA-001 through ALPHA-011 (v0.5.1)
- 4b0c9608 - fix(alpha): autonomous DM loop, live scene plates, STT, rolls, spells, QR scan & session fixes (v0.5.2)

## 2026-12-10T12:32:26-05:00 to 2026-12-10T17:45:41-05:00

Range: 435164d5..de6ef243

- 7ad46e7a - security: Round 4 hardening (v0.3.5) - remediate all 41 audit findings (1 Critical, 16 High, 17 Medium, 7 Low)
- d8d6298b - security: remediate Round 5 adversarial audit findings and CI fixes (v0.3.6)
- 19f61c59 - security: remediate Round 6 adversarial audit findings (v0.3.7)
- f66db7b1 - security: remediate Round 7 adversarial audit findings (v0.3.8)
- de17a56c - security: remediate Round 8 adversarial audit findings (v0.3.9)
- 5d06e963 - feat: SRD 5.2.1 5-layer Reality Gate, full hot-path performance optimizations, and R9 hygiene (v0.4.0)
- de6ef243 - ci: add CI-test-gated Docker Compose auto-deploy for alpha host

## 2026-12-10T06:25:27-05:00 to 2026-12-10T11:08:52-05:00

Range: 72e93b96..435164d5

- 2511b3c1 - Add hero chronicle choice, cross-campaign carry-over, portable passports, and hero management
- 1505122b - Enforce SemVer pre-commit/CI guard and wire GHCR versioned Docker CI/CD and rollback (v0.1.0)
- 3d15d3d8 - Include runtime system libs and ldd verification in demo and portal Docker images (v0.1.1)
- 164cd12c - Wire signed account sign-in for hosts and players with persisted characters, gear, and fears (v0.2.0)
- 20d1ca6f - feat: add model spend ledger, Stripe/PayPal wiring, and legal/FinTech compliance (v0.3.0)
- 9859d9a7 - fix: production-readiness hardening across FinCEN caps, security headers, DB readiness, and CI/CD (v0.3.1)
- 48a12e95 - security: Round 1 hardening (v0.3.2) - auth, battle proxy, Lua sandbox, spend reservation, CSWSH/CSP, nginx
- cef37824 - security: Round 2 hardening (v0.3.3) - remediate all 31 audit findings (13 High, 12 Medium, 6 Low) + CI fix
- 435164d5 - security: Round 3 hardening (v0.3.4) - Lua ReDoS/heap/xpcall sandbox, standalone battle-host auth, docker-proxy hardening

## 2026-12-09T23:08:40-05:00 to 2026-12-10T00:52:18-05:00

Range: dd6a9a21..72e93b96

- 852102dd - Enable 1-6 player LAN/HTTPS playtesting with same-origin 3D battle proxy and host controls
- 72e93b96 - Harden production builds, security guards, rate limits, and health probes

## 2026-12-09T13:12:55-05:00 to 2026-12-09T13:31:45-05:00

Range: a452ad15..dd6a9a21

- f7c86738 - Fix live gameplay loop, 3D battle handoff, gRPC WS upgrade, and CI gates
- 05902ec0 - Fix Windows CI: suppress SDK C4865 for joltc-sys and canonicalize temp_dir in build_set test
- dd6a9a21 - Fix Windows CI: use -wd4865 in CL to avoid MSYS2 path conversion

## 2026-12-09T07:00:35-05:00 to 2026-12-09T07:00:35-05:00

Range: 2fd11878..a452ad15

- a452ad15 - feat(gameplay): live tabletop-to-3D-battle handoff, gRPC-over-WS playground streaming, pacing & test fixes

## 2026-12-08T22:24:12-05:00 to 2026-12-09T01:31:23-05:00

Range: 60533695..2fd11878

- 77ac2789 - docs: add Rust style guide, subsystem status matrix, and update AGENTS.md & README.md
- c6df234f - chore: prune 13 unused/superseded crates and legacy plan artifacts
- e8048a78 - feat(workflow): implement df-workflow SQLite queue, devlog, and safe cleanup crate
- 4d90944c - feat(server): wire df-server production composition and df-runner binary
- bce566c2 - feat(narrative): wire df-world, df-experience, and combat gauntlet bridge into df-table-host
- d0cff31c - feat(battle): add gRPC-over-WebSocket streaming, 5-wave gauntlet, and TV/phone UX
- ab050855 - feat(mcp): wire structured df-observe logging and JSON-RPC 2.0 MCP toggle CRUD
- f0071a18 - style: enforce planning/rust-style-guide.md across all 53 workspace crates
- f5cad682 - chore: commit remaining playground, planning, and countersplat updates
- 1ccdacb0 - feat(battle): add df-rig crate and battle host models, narration facts, and feed words
- fae53bef - feat(table): add audio cost tracking, music cache, and seat saves
- d6a7369f - chore(assets): commit playground media, layouts, personas, saves, and settings
- 35ae1069 - docs: update README build commands and directory table for current workspace
- 08f64538 - Add Bell Before Dusk climax battle tech demo and fix narration, handset sync, and music toggle
- cda6871b - feat: require hero portrait & reference pack before start, 3D Jolt tabletop dice, and gpt-image-2.6-flare default
- ec89b1db - perf: hot-path optimizations across battle render/script, table engine/rules, RPC bridge, providers/imagery, plus idle-plate cap & 3D dice zoom
- 85923a4d - perf+ux: Wave 2 hot-path optimizations across battle/narrative/world/tempo/observe/table-host + hide 0-ware shops and seed Turn-1 map place
- 08903b73 - perf: Wave 3 hot-path optimizations across battle-hand/rig, encounter/interaction/content, playground DOM/audio, and layout/model/types/session
- 2fd11878 - perf+ux: Wave 4 hot-path optimizations across persistence/server/hosted/runner/auth/campaign/customer/commerce/finance/portal/account + Story Map Turn-1 fallback

## 2026-12-08T11:12:31-05:00 to 2026-12-08T14:52:28-05:00

Range: 331ee561..60533695

- 65b843aa - Battlefield: Bloodied and bleeding show red blood drops
- acc062b8 - Battlefield: stand-in figures are near-black with a rim light in their side's colour
- 5708076a - Battle models: Maren's Tripo mesh, a fal generator, a turn-to-+Z tool and the rig-reuse design
- d374d137 - Battle models: Maren rigged by Meshy (mixamo skeleton) with walk, run and a spell cast; the battle animation set
- 65859e33 - Battle models: Kaelen, Wren, Vex, Lyra and Bram meshed by Tripo and rigged by Meshy (mixamo); the ledger writes under a lock
- 60533695 - Battle models: six Meshy battle clips (stance, attack, heavy chop, archery, hit reaction, dying) and the generator's --clip-only

## 2026-12-08T05:10:53-05:00 to 2026-12-08T10:59:59-05:00

Range: fa76ddea..331ee561

- 65132f53 - Battle UI: house look for the battlefield, phone battle page with server-checked legal actions
- baa1dae3 - Battlefield: Vex, Lyra and Bram figures cut from their reference sheets
- b5b7d378 - Battle host: 4x faster ticks, play/dev routers, HeroSeats port, integration plan
- 9b4e82c7 - Battle: physics dice, camera feel, condition shaders, church demo, audio, music, opening, finisher
- bedfeb6b - Battle: the battle waits for its dice moments; panels clear the dice surround
- c2ca9e63 - Battle feed: climbing moves, falls and cancelled moves have words
- 9093b2b8 - Battlefield: golden glowing grid with waves, ripple reveal and fades; turn order stays up
- 331ee561 - Battle: Bloodied status, a poisoners preset with --preset, designed stand-in figures

## 2026-12-07T20:28:34-05:00 to 2026-12-08T01:23:00-05:00

Range: 09620c3f..fa76ddea

- 8306750f - Story play round 8: finds, repeats, refusals, companions, dangers, endings
- 67fc7c38 - Story play follow-up: run 7 results and the round-9 items
- 63faac26 - Dev fight command: run a seeded tactical fight and print it or write an HTML replay
- 50336346 - Battle in Lua: owner decision and the four-agent contract
- 4497891d - Battle dev server on 7890 with CounterSplat's splat engine and the Lua runtime
- 8b0f4c50 - Battle contract: what the Lua runtime settled
- d284a469 - Battle in Lua: first rules, stat data, gameplay scripts and scenes
- e3a4dbdd - Battle contract: floor heights, walls and pathing split
- 51548298 - Battle dev server plays the Lua battle on the splat battlefield
- f5b67c84 - Battle grid: floor heights and walls from the scan's voxels
- 7617cf6c - Battlefield: 3D avatar stand-ins, grid at floor heights, wall and climb marks
- 96a0cc27 - df-battle --party: the game's hero sheets join the battle
- 46670100 - Battle in Lua: hero sheets, Cleric casting, pathing, presets, smarter tactics
- a3dbc6ad - Battlefield camera follows the active combatant
- acf698b3 - Battle: tilt-shift pass, caster tactics fixes, every-rule plan
- 9856fbe3 - Battle contract: line of fire and areas of effect
- 7865e103 - Battle grid: 3D sight and cover queries (cover3d, sight3d)
- f342856f - Battle: Haiku worker slices and a cargo-free Lua test script
- 571b56c9 - Battle: 3D sight and cover from the voxels; worded feed lines
- a14613b9 - Battle: feature hook layer, use records, recursive Lua test runner
- 867ec2ec - Battle Lua: Rogue, Fighter, Wizard features; class data; spell and monster slices; play-style tests
- c45f88e7 - Battle Lua: Cleric and Life Domain features with tests
- 8427aa6c - Battle Lua: Paladin and Oath of Devotion features with tests
- bcc94c29 - Battle Lua: Bard and College of Lore features with tests
- 6d3a9ccd - Battle Lua: Ranger and Hunter features with tests
- 502e8444 - Battle Lua: Sorcerer and Draconic Sorcery features with tests
- cc7f38e2 - Battle Lua: Druid and Circle of the Land features with tests
- 5acd2995 - Battle Lua: SRD feats and epic boons with tests
- e54c245b - Battle Lua: Barbarian, Monk, Warlock and species traits with tests
- 54585af1 - Battle Lua: melee weapon tests (every weapon, properties, reach, thrown)
- 00952a2c - Battlefield: line of fire, area templates, inspect; class play-style tactics
- 0c9b47bc - Built interfaces: df-battle-host, df-battlefield and the Lua test runner
- 7636f823 - Battle Lua: area-of-effect engine and 3D line of fire
- d0ddbfde - Battle Lua: ranged weapon tests (every weapon, range, ammunition, cover)
- b0a74b5a - Battle Lua: area placement, Evasion and Pack Tactics play-style scenarios
- 6653e8f5 - Battle Lua: 1st-level spells M-Z with tests
- 63881a95 - Battle Lua: 6th-level spells with tests
- b9a1bd25 - Battle Lua: 9th-level spells; weapon mastery, unarmed and improvised tests
- 6b459cf6 - Battle Lua: 5th- and 7th-level spells with tests
- c5f1e1d6 - Battle Lua: 3rd-level spells A-L with tests (Fireball, Counterspell, Haste...)
- 77c71dda - Battlefield: attack lunge before the move when the attack came first; line lengths
- d9ef4f98 - Battle Lua: 8th-level spells with tests
- c355a434 - Battle Lua: 2nd-level spells M-Z with tests
- 0ecf1875 - Battle Lua: CR 1/4 monsters (32 stat blocks) with tests
- df104f18 - Battle Lua: 1st-level spells A-L with tests
- 772c0abf - Battle Lua: 4th-level spells with tests
- 4d1305b6 - Battle Lua: 3rd-level spells M-Z with tests (Spirit Guardians, Revivify, Slow...)
- afbbbcc2 - Battle Lua: CR 1 monsters (27 stat blocks) with tests
- 866acdd5 - Battle Lua: 2nd-level spells A-L with tests
- 58886b94 - Battle Lua: weapon proficiency, Two-Handed and shield, Loading, sight rules
- 231b7140 - Battle Lua: CR 1/2 monsters (27 stat blocks) with tests
- cb98dc2e - Battle Lua: hero builds for all 12 classes at levels 1, 5, 11 and 20
- c4772667 - Battle Lua: tactics use 3D cover; Spirit Guardians and cover-seeking scenarios
- c85aac0b - Battle Lua: CR 1/8 monsters; Cleave-on-a-kill and Pact Magic tests
- 8f2d8cb4 - Battle Lua: CR 9+ monsters (61 stat blocks incl. dragons and legendaries) with tests
- 1d0d8b9c - Battle Lua: heroes get every class, subclass, species and feat feature, levels 1-20
- 66be65ee - Battle Lua: broken data slices are skipped and reported; shared monster traits; CR 5-8 band
- 1334c044 - Battle Lua: Goblin Warrior AC already includes its shield
- ea764320 - Battle Lua: Erinyes and Marilith use the shared Parry trait
- a85664dd - Battle Lua: CR 2 monsters (42 stat blocks) with tests
- 1ee2b42c - Battle: a fixed data file reloads its dependents live; CR 1/2 on shared traits
- 056a8773 - Battle Lua: monster actions, recharge 4-6/5-6/6, attack riders
- 3100cd9a - Battle Lua: tactics use monster actions; dragon breath scenarios
- 9efb07c0 - Battlefield: a data file that fails to load shows in the feed and as a badge
- 0063f49c - Battle Lua: tactics score fear, charm and other condition actions
- ba9cc96d - Battle Lua: spell engines (zones, summons, forms, Counterspell), legendary actions
- 0a188e44 - Battle Lua: weapon choice scenarios; attack riders and Cleave in tactics
- 0fc00ba1 - Battle Lua: cantrips live (range refusals, dice at 11/17); level 1 M-Z pendings named
- 4d055abd - Battle Lua: level 2 M-Z pending reasons name their real blocker
- 1bb5fa3b - Battle Lua: Greater Restoration, Telekinesis, Divine Word live
- b92c4894 - Battle Lua: Animal Shapes, Mind Blank, Power Word Stun, Acid Arrow and level 2 A-L live
- 406321e9 - Battle Lua: level 3 A-L tests live (Hypnotic Pattern cube, upcasts, Dispel Magic checks)
- ed14234e - Battle Lua: Chain Lightning, Harm, Blade Barrier and Wall of Thorns live
- 365820b4 - Battle Lua: Shapechange, True Polymorph, Wish (duplicate a spell) live
- 86f61485 - Battle Lua: level 4 live (Black Tentacles, Wall of Fire, Guardian of Faith, Polymorph, Stoneskin, Fire Shield...)
- 700f8192 - Battle Lua: level 3 M-Z live (Slow, Sleet Storm, Stinking Cloud, Wind Wall, Revivify, Protection from Energy, Plant Growth)
- ff50439d - Battle Lua: level 1 A-L live (Entangle, Grease, Faerie Fire, Ice Knife, Chromatic Orb, Hex, Guiding Bolt...)
- 4bc2dcca - Battle Lua: mastery scenarios (Nick, Slow, Graze, Vex, Push) and hit-chance Graze scoring
- 8cc22feb - Battle Lua: core hooks wired, monster spellcasting, walls, banishing, Time Stop
- 484a1790 - Battle Lua: cantrip tests run unguarded; spell kit status-hook probe marks itself a status
- b5c42d92 - Battle Lua: CR 1/8 band complete (crab grapple DC, Flyby, Noble Parry from data)
- 8855f6a8 - Battle Lua: level 4 spells that wait on summons/hooks are refused instead of resolving as plain damage
- 45070a2e - Battle Lua: Searing Smite, Mage Armor, Protection from Evil and Good live
- 392c60b3 - Battle Lua: Wall of Ice panels live; Gate and Prismatic Wall refused until supported
- 8c17f47e - Battle Lua: cleric and rogue negative scenarios also assert the turn did something
- 0bb47858 - Battle Lua: Haste AC, Fear repeat save, Gaseous Form, Bestow Curse, Barkskin, Blur, Flaming Sphere live; CR 1/2 mephit spellcasting and charges
- b6b6225c - Battle Lua: Maze banishes, Antimagic Field zone; CR 1 breaths, Dryad spells, Goblin Boss Redirect Attack, Life Drain, Web
- 54aa7357 - Battle Lua: Wall of Force, Wall of Stone panels, Dispel Evil and Good, Mislead live
- 1346313f - Battle Lua: Divine Smite, Ensnaring Strike, Feather Fall, Hellish Rebuke live
- 03e25a24 - Battle Lua: CR 1/4 band (charges add damage, condition durations, Steam Mephit, Giant Owl/Priest spellcasting)
- 6d4ee77a - Battle Lua: CR 3-4 band (wyrmling breaths, visages, hag/couatl/incubus spells, grapple riders)
- 763c25dc - Battle Lua: Magic Weapon, Mirror Image (a die per duplicate), Warding Bond, Protection from Poison, Ray of Enfeeblement, Shining Smite live
- 7676411e - Battle Lua: CR 2 band (dragon breaths, charges, Ghast paralysis, grapple DCs, Cultist/Druid/Priest spells)
- 29bd19b2 - Battle Lua: class and weapon placeholder tests become real tests or printed PENDINGs
- 28ad9235 - Battle Lua: Finger of Death zombies, Divine Word banishing, Fire Storm, Delayed Blast Fireball live
- e9886f63 - Battle Lua: core hooks wave 2, class features on hooks, monster bands complete
- a576fcea - Battle Lua test runner: a test with no check fails; PENDING tests are counted apart
- 377661e6 - Battle Lua: tactics choose Metamagic (Quickened, Twinned, Heightened, Careful) and Sculpt Spells
- b8cbd45e - Battle Lua: tactics counter big spells and let cantrips through; Repelling Blast off a ledge
- ace77a2e - Battle Lua: spell tokens, per-beam Repelling Blast, Extended Spell everywhere, Font of Inspiration
- 61d2aed1 - Battle Lua: token spells, monster riders wave 3, class follow-ups, dragging and swimming, style coverage
- c1af03e9 - Battle Lua: token commands for the AI, Arcane Hand options, Conjure Elemental trigger, Roper Reel
- eaf81fc1 - Battle Lua: cr_9_plus actions run from the SRD; replace-one-attack save actions; suite green
- c28353e0 - Battlefield: colour grade, film-shutter motion blur, replay with seek and divergence, spell VFX
- fa76ddea - Battlefield: panels draw above figure labels, perf panel width cap, feed words for saves and class actions

## 2026-12-07T05:16:17-05:00 to 2026-12-07T08:40:08-05:00

Range: 1d587602..09620c3f

- 4fd659f2 - CHANGELOG: record the commits from 2026-11-30 to 2026-12-07
- 1e33a896 - Story play follow-up list from the 2026-12-07 phone playthrough
- 09620c3f - Story play follow-up: add the unbuilt and never-exercised mechanics

## 2026-12-07T05:16:03-05:00 to 2026-12-07T05:16:03-05:00

Range: 50090fc6..1d587602 (one commit; shorter final block)

- 1d587602 - Story play from the phone: the sampler runs to its ending (rounds 2-7)

## 2026-12-06T17:12:44-05:00 to 2026-12-06T22:34:51-05:00

Range: 430910c1..50090fc6 (shorter final block)

- 04b4de2b - Work in progress before host controls: TV page role, room privacy, lobby music, story kickoff
- 35e57f6f - Host controls: host link, host menu on the phone, New adventure chooser
- 81e33fa1 - Rewrite the sampler story The Bell Before Dusk: four scenes, real dusk stakes, three routes to each fact
- 50090fc6 - A story picked in the lobby drives play at Start (first cut)

## 2026-12-03T08:56:42-05:00 to 2026-12-03T08:56:42-05:00

Range: 982f4892..430910c1 (one commit; shorter final block)

- 430910c1 - Live tables admin panel, launcher top layout, checkout and test-path fixes (#2024, #2025, #2021, #2012, #1828, #2023)

## 2026-11-30T19:54:00-05:00 to 2026-12-01T00:42:57-05:00

Range: ef5141ea..982f4892 (shorter final block)

- 95c171d5 - Admin controls phase B2-B4: child deletion, suspension records, money check (#2014)
- a2f66de8 - Admin controls phase B: console screens and review fixes (#2014)
- 0a710ba2 - Admin controls phase C: reverse a suspend, unsuspend or staff deletion (#2014)
- 4da28a49 - Console tables: wrap long ids inside their cell on phones
- b1f703b4 - Live tables design note: admin phase D (#2014)
- 982f4892 - Live tables D1 in progress: operator reads of the placement directory (#2024)

## 2026-11-30T13:54:00-05:00 to 2026-11-30T19:54:00-05:00

Range: 0c700fbd..ef5141ea (the bookkeeping commit 25b10fc2 is carried here)

- 25b10fc2 - CHANGELOG: record the 2026-11-30 production-readiness commits (session paused)
- 863fae42 - Hosted game launcher: Play now opens it in a new tab, with settings and Start (#2021)
- 7c3f58eb - Game launcher: sound and pictures stay changeable after the start (#2021)
- a132a16f - Staff access part 1: design note, authenticator codes, sealing, role presets (#2014)
- f38c3580 - Staff access part 2: two-step store, fake and service (#2014)
- 1930df62 - Staff access part 3: routes, hosted wiring, staff command, console fixes (#2014)
- 1e3686b1 - Staff access part 4: staff pages and preview (#2014)
- 8468afd3 - Staff access: critic fixes to the code throttle, lock recovery and audit (#2014)
- 339625e5 - Admin controls design (revision 3, after two Opus critic reviews)
- bf5ecb49 - Admin controls part 1: codes, migration 0087 and the staff roles file (#2014)
- 70e39795 - Admin controls part 2: the staff action model and suspension (#2014)
- 393c21a1 - Account app accessibility: named buttons, linked radio errors (#2022)
- 19b4b180 - Admin controls part 3: console staff actions and the hosted audit log (#2014)
- 07a59338 - Admin controls part 4: the console's staff actions panel (#2014)
- 51f4c4ea - Structured logs for customer and campaign actions that logged nothing (#2022)
- 8c7e2162 - Admin controls phase A: critic fixes (#2014)
- 4eb244ec - Console notices: fix two long strings mangled into runs of spaces (#2014)
- edfcce9c - Console confirm step scrolls into view below the top bar when it opens (#2014)
- d34f8157 - Account app in Spanish, German and French (#2022)
- ef5141ea - Admin controls phase B1: reset profile, delete and restore (#2014)

## 2026-11-30T11:20:46-05:00 to 2026-11-30T13:54:00-05:00

Range: 2551917d..0c700fbd (session paused by the owner; this is a shorter final block)

- cfc79a0d - Account logic round 9, F2 round 4, refund hold-back and hosted rounds in progress
- 71719068 - Signed-in pages redesign (frontend-design skill), public site round 8, hosted account round 4, T0 round 4
- 208a0195 - Site close-out: redesign fixes, account logic round 10, public site round 9, hosted account blockers, refund hold-back round 5
- 81f52660 - Account site logic: Opus final pass (round 11) PASS; H1/D0/F2 in progress
- 8c175067 - Hosted placement H1 (host production start); hosted export follow-up; D0 and F2 in progress
- bae9fa8b - D0 table directory, F2 round 5, #1974 round 6, H2 in progress
- 1a2504f3 - D0 round 2 (table directory race and safety fixes); H1/H2, F2, #1974 in progress
- 1e1708ba - Hosted placement H2 (credentials and boot module) and H1 round-1 fixes; F2 round 6
- 0c700fbd - Pause checkpoint: partial rounds for #1974 (8), D0 (3), F2 (7), H2 test fixes

## 2026-11-30T05:22:21-05:00 to 2026-11-30T11:20:46-05:00

Range: 23e8d337..2551917d (the bookkeeping commit 0ac43bae is carried here)

- 0ac43bae - CHANGELOG: record the F1, production build and hero creation commit
- 887c4ba1 - Website and account site redesign, hosted account pages, session page, refund hold-back, runner F0/F2 (checkpoint)
- 0b80d945 - Public site: restore the truncated pricing pages
- 58b680f9 - Account site round 7, export admission and proof, hosted export adapters, refund hold-back round 3
- aa693420 - Runner F2 round 3 (world truth) and self-hosted fonts
- 51f49994 - Account site round 8, hosted account pages round 3, refund hold-back round 4 (in progress)
- 21d18519 - Hosted placement T0 shared contracts; public site round 7 in progress
- 77d6210a - T0 round 2, plus in-progress rounds (site 7, hosted 4, refund 5, F2 4, account 9)
- 2551917d - Hosted placement T0 round 3

## 2026-11-30T03:49:44-05:00 to 2026-11-30T05:22:21-05:00

Range: 70daf3a0..23e8d337 (the bookkeeping commits 88a9d99f and 999d1bf8 are carried here)

- 88a9d99f - CHANGELOG: record the hosted launch commit
- 999d1bf8 - CHANGELOG: correct the block end time
- 23e8d337 - F1 commit protocol (#1856), production build (#1834) and hero creation (#1850/#1851)

## 2026-11-30T01:22:16-05:00 to 2026-11-30T03:49:44-05:00

Range: 69a42951..70daf3a0 (the bookkeeping commit 1792d2e7 is carried here)

- 1792d2e7 - CHANGELOG: record the #1952 commit
- 70daf3a0 - hosted launch: credit (#1829), sign-in hardening (#1340/#1358/#1346) and Play now (#1830)

## 2026-11-29T16:45:51-05:00 to 2026-11-30T01:22:16-05:00

Range: 0076ed6a..69a42951 (the bookkeeping commit ab6317ca is carried here)

- ab6317ca - CHANGELOG: record the phone and explore free-roam commits
- 9320b188 - planning: pre-combat play decisions and the owner's five principles
- a963730c - docs: plans follow the hosted launch decision (#1823) and the pre-combat decisions (#1917, in progress)
- 69a42951 - persistence: a fresh hosted database migrates to head without the local demo (#1952)

## 2026-11-17T18:30:04-05:00 to 2026-11-18T00:30:04-05:00

Range: ef6f88cbe159e152e789c05dd8439d167be91410..0076ed6a

- 9729fc03 - build: fast dev compiles (rust-lld, line-table debug info, no job cap) and the affected-tests helper
- 569f631f - rules and creation: hero building, spells not in play, SRD prices and coins, unarmed strikes, creation in df-table, imagery noun search
- 49db7d72 - explore free roam: Jev intents for every phone line, approach and running, doors and going inside, poses, honest deals with change, people from the painting, a cleanup pass
- 0076ed6a - phone client: taps queued across link drops, typed text kept on redraw, stale roll line cleared, hero build pages and looks

## 2026-11-15T18:44:02-05:00 to 2026-11-16T00:44:02-05:00

Range: a1c1a372ed8561a79f9b3111edec81c7b38371a6..ef6f88cbe159e152e789c05dd8439d167be91410 (the bookkeeping commit 2fb1ce1a is carried here)

- 2fb1ce1a - CHANGELOG: record the final gauntlet commits
- 20598324 - phone: player listener, seats and joining, and the phone kit in the concept-art style
- ef6f88cb - phone: clickable demo with working tabs, and tab switching on the live phone

## 2026-11-10T15:52:29-05:00 to 2026-11-10T21:30:00-05:00

Range: 6daa741190cb62251fd541a566633536647165ac..a1c1a372ed8561a79f9b3111edec81c7b38371a6 (the bookkeeping commit b7558d1e is carried here)

- b7558d1e - CHANGELOG: record the dice gauntlet commits in six-hour blocks
- 3af8fa1c - roll card: dice pair gap and a clear strike, strip waits for the exit; healing bonus is named
- f25fdceb - roll card: full-strength target, larger mode chips, shadows land with the die, contained tally
- 62df55d7 - roll card: tally says how many of which die, breakdown digits have headroom, verdict words lifted
- b0b4e9fb - roll card: a tally tray grows to hold every face, a long sum keeps its ending, a short one stays on a line
- 3ab016db - gauntlet: ranged stations use the ford plate so the opponent is in sight; runbook state
- 773813b6 - CHANGELOG: record the roll card and ranged station commits
- a1c1a372 - runbook: the final gauntlet run, the toggle click check and the open items

## 2026-11-10T12:06:09-05:00 to 2026-11-10T15:52:29-05:00

Range: 4bb3b98cb4a82214caf0184ee1f9dcc35515cef9..6daa741190cb62251fd541a566633536647165ac

- dbf56d44 - dice gauntlet: roll card and dice art, every check kind, a check judge and a vocal DM, a warrior and 45 stations
- 6daa7411 - dice gauntlet: 48 stations with stakes, fresh flourishes, judge names opponents

## 2026-11-10T06:06:09-05:00 to 2026-11-10T12:06:09-05:00

Range: 5bc540b7dda9730c8c96da1e22b507d33b4bdbb7..4bb3b98c

- 075244e4 - CHANGELOG: record the free roam commits in six-hour blocks
- 4bb3b98c - runbook: the free-roam run procedure, log lines, Codex timings and open items after runs 8 to 10

## 2026-11-10T03:41:14-05:00 to 2026-11-10T06:06:09-05:00

Range: 572e2dac220b8064ef4b5e90ec209a155934ff27..5bc540b7dda9730c8c96da1e22b507d33b4bdbb7

- 5bc540b7 - free roam: judged lines apply whole, the show steps through every piece, Danny recognises himself

## 2026-11-09T21:41:14-05:00 to 2026-11-10T03:41:14-05:00

Range: ce4b6c83ae335d1660bb30d2591c32720fbc4a4e..572e2dac220b8064ef4b5e90ec209a155934ff27

- 572e2dac - roam fixes from live runs: perceived things, fresh declared plates, market trades, painting studies, no reduced motion

## 2026-11-09T15:41:14-05:00 to 2026-11-09T21:41:14-05:00

Range: 39299fd91194000d8d465df72821b68fad999607..ce4b6c83ae335d1660bb30d2591c32720fbc4a4e

- a8bf04db - CHANGELOG: record the 47 commits since 750afe95 and the fair-puzzles commit in six-hour blocks
- ce4b6c83 - free roam: a lone painter's day, with the standard inventory, memory, perception and declare APIs

## 2026-11-09T09:41:14-05:00 to 2026-11-09T15:41:14-05:00

Range: f0bd97dac7277dd28133be0cef9f1367276330e7..39299fd91194000d8d465df72821b68fad999607

- 39299fd9 - puzzles that play fair: server-held clues, judged pace, a strike and an end game; the way between places; owned frame judges; runtime image-vendor swap; neutral engine prompts

## 2026-11-08T14:24:05-05:00 to 2026-11-08T20:24:05-05:00

Range: a8b0ad0c32ab37d7a77fc7e9a88936d95886d59e..f0bd97dac7277dd28133be0cef9f1367276330e7

- f0bd97da - the quest plays to its end: clean replays, judged pace, a trap that springs; Forge as an optional provider; the speaker's outline

## 2026-11-08T07:42:50-05:00 to 2026-11-08T11:43:24-05:00

Range: 0e9839577d595239b7d954ab9ffe6e92ab115488..a8b0ad0c32ab37d7a77fc7e9a88936d95886d59e

- 63062f61 - the whole arrest story played from the plot; no names or hidden parts reach a scene
- daddeb33 - frames keep a bound, kneeling prisoner; titles stay with their owner; a goal's speaker is you
- a8b0ad0c - stories that flow: the storyteller prepares, a live game master steers, secrets wait for their conditions

## 2026-11-08T02:07:33-05:00 to 2026-11-08T07:42:50-05:00

Range: 618ca2fa44162aada2acd2e40117e390dcb6f7f6..0e9839577d595239b7d954ab9ffe6e92ab115488

- 0e983957 - the storyteller plots each scene's moves; exhibits on show; a photographic look

## 2026-11-08T00:35:14-05:00 to 2026-11-08T02:07:33-05:00

Range: 8a4fb3f01408c18fec710370802bd8f1b80b6ad3..618ca2fa44162aada2acd2e40117e390dcb6f7f6

- 618ca2fa - the storyteller plots the story; the arrest of Kael in three scenes

## 2026-11-07T19:34:53-05:00 to 2026-11-08T00:35:14-05:00

Range: 364517ca7f43242308072061c2ec8887cadb821a..8a4fb3f01408c18fec710370802bd8f1b80b6ad3

- f8f1da82 - events files run dev commands; the whiplash scene with live frames
- ad77f9e4 - persona refinement 18: varied openings, period voice, shock and public shame; converse survives a refused addressee
- 8418dab5 - names are learned, never given; a rules pass over the session's code
- a7feba5a - move design: people the context places at the destination become residents
- 1387fb64 - blade gauntlet: coins and price slots, persona watch frames, Codex prompt over stdin
- be0b0aa2 - camera on items: inserts that fill the screen, details from the backfill engine
- 8a4fb3f0 - names never leak into prompts; inserts never lost; the judge decides new looks

## 2026-11-07T13:45:02-05:00 to 2026-11-07T19:34:53-05:00

Range: b6ce8b7ccd08e2ad26f6c8a1c11382641d55c55e..364517ca7f43242308072061c2ec8887cadb821a

- 2a624d02 - persona refinement 12: grief before courtesy, news limits promises, a number for how much, stronger loss and flirt bands
- b460d671 - persona refinement 13: the bar at night; names on SAM tags and bubbles; state triggers fire once
- e339b174 - persona refinement 14: romance edge cases; affection and jealousy; event triggers fire once
- 8698762e - persona refinements 15-16: standings set by hand; headroom above 50; parting and jealousy bands
- 716de661 - frames that follow the talk: a judge gates edits of the plate; camera shots; the soap-opera medieval look
- 364517ca - scripted events, overlapping frames, betrayal bands; runner switches stances mid-scene

## 2026-11-07T09:11:03-05:00 to 2026-11-07T13:45:02-05:00

Range: 2f86d35e011562bde17300b18a7c0d24e2e2e0ab..b6ce8b7ccd08e2ad26f6c8a1c11382641d55c55e

- 19dfd7b4 - art style: one BriefStyle for every plate (realistic live-action TV look); converse plate= reuses it
- f2a0160f - runbook: the dev playground, personas, move transitions and plates
- 2a513a18 - movement: the scene design is a model call that can invent residents; market walk-through in the runbook
- 3c56a3ef - plate swap drops bubbles of characters not in the new picture; market thread script and runbook
- 4c473616 - no string matching for gameplay decisions: Jev judges privacy, who a line addresses, and the engine's reading
- 566fe75a - keep generated plates: market and balcony assets, fixture, Mara's persona; a stored plate is reused, not rendered again
- e5b33237 - persona voice, expertise and packs; world bible with price quotes; recent lines and public prices in every line
- 55d3aa2d - persona engine: emotions, mood, attention, attitude and emotional triggers; one call per line; leaner Codex calls; viewer-scoped world and quotes on totals
- 72c10dcc - persona refinement 1: appraisal guide as data, precise repeat rule, deltas in the state log; market thread reads beat files
- 876acdcb - persona refinement 2: conduct as data, intent on say, spoken gap fills, three more emotions, experiment log
- e886683d - persona refinement 3: provoked emotions do not fade, advice amounts allowed, stated prices must be quoted, no-filler conduct
- cc1d88d2 - persona refinement 4: sharper appraisal guide (data), guide default generated from the shipped file; Mara answers only what was said
- a0905fdf - persona refinement 5: appraisal guide covers every emotion; each emotion fades at its own rate scaled by temperament
- fe7bc282 - persona refinement 6: a wrong stated total is worded again at the stall's price; intent is the speaker's own goal
- 63ebcfe3 - persona refinement 7: the reply says why a line was worded again; run 10 verified correct totals and asking customers
- 141c782a - persona refinement 8: quotes as a list, unknown behavior/trigger ids dropped not fatal, asking intent explicit, no stage directions; rage verified; refined personas saved
- 46d548c9 - persona refinement 9: intent self-check in the line call; a missed intent gets the one retry
- 66f48d45 - persona refinement 10: sharper intent self-check, de-duplicated price retry reason, ask beats name the person and the question
- c85e2666 - persona refinement log: final verification run
- 3021ff71 - persona refinement 11: keeper sees a price table and a price rule; an order total is one entry per lot
- 8891435b - persona refinement log: runs 16-17 and the timeline; mid-sentence ask beats reworded
- b6ce8b7c - persona refinement log: runs 18-19 on the final build; pear beat verified, heart weak spots noted

## 2026-11-07T03:18:21-05:00 to 2026-11-07T09:11:03-05:00

Range: 750afe95a49cea93ee3dfb3a92f4cdeb2a88a109..2f86d35e011562bde17300b18a7c0d24e2e2e0ab

- 0559133e - CHANGELOG: record the Responses out-of-credit commit
- 9f40719e - persona converse plate=NAME: a plate from the talk, with a spinner chip; clean scene fixture; scene-transitions plan
- b72998ed - movement: the frozen contract of a scene transition (types, stage stubs)
- 0b6d4bcf - movement: stages, move verbs and the elf-triggered scene transition
- ad9fe1b9 - movement: honest transition trace, title_remove edit, naming beats we, wider verb table
- 2f86d35e - movement: Jev is a model call (POST /dev/move/interpret) with speaker and context; word tables removed

## 2026-11-06T23:47:06-05:00 to 2026-11-07T03:18:21-05:00

Range: a1ca615d4ad76631dd3b38dfcdbcb609fdad06a8..750afe95a49cea93ee3dfb3a92f4cdeb2a88a109

- a8fc2ff9 - CHANGELOG: record the wave 4 follow-through commit
- f5ec7a30 - Speech switches default off; the last speech bubble stays until the next; no pop-in replay
- 4073f6c8 - Workspace clippy is clean: dead test constants, a stale df-portal test, explicit allow reasons
- a19190cb - df-campaign uses saturating_millis; handoff records why model names and one conversion stay
- 97cfb976 - Camera framing takes one request struct instead of eight positional arguments
- 70c11d18 - Owner decisions: interpret keeps a 15 s deadline; docs say 4096 characters
- 501131b0 - Distinct public voices for four personas; table-talk notes
- 1de8de39 - Handoff: the image service duplication is a project with its own plan
- e5c0be21 - Handoff: the image copies have diverged (Custom model variant, two error vocabularies)
- a69773a0 - Handoff: the df-providers image_edit copy has no consumers; deleting it or migrating is the owner's call
- 97de52bb - Review fixes: one shot request, typed TableError traits, tests and docs that match the decisions
- baff6793 - CHANGELOG: record every commit since the wave 4 block, with the right block times
- f08c4646 - Remove the orphan df-providers image_edit copy (owner decision)
- 4f7a65fe - Image route names are defined once: df-imagery re-exports df-providers' constants
- 3489d7fc - CHANGELOG: record the image orphan removal and route constant commits
- 6b2e53c5 - persona converse: the characters of the shown scene talk to each other
- 80847cbc - CHANGELOG: record the persona converse commit
- 3e31b996 - Persona and backfill live test: guidance reaches the spoken line; clearer errors; trimmed text
- 637a422c - persona converse: fix what its independent review found
- c2f0dbbc - CHANGELOG: record the persona test and converse review commits
- f470261f - Persona hardening, spend switches checked at the one supplier call, bubbles over the caption
- b5d17968 - CHANGELOG: record the persona hardening and bubble layer commit
- d14720d3 - Handoff: persona hardening, spend switches and the bubble layer
- e8a65bee - Persona and backfill: pin the guidance path and non-ASCII backfill; model_not_found on the HTTP backend
- 48c2c66e - CHANGELOG: record the persona gap-closing commits
- 5a23ec4b - Persona: tests for a line naming what the persona lacks and a strict latitude refusing a new secret
- a899307c - Persona: tests for every reachable ask failure, generate-cast with a malformed answer, run_owned cancellation
- 43f9dd83 - CHANGELOG: record the persona owed-tests commits
- 57fd4579 - Codex bad model: read the failure from the event stream, where --json writes it
- 7f032d56 - CHANGELOG: record the Codex bad-model event stream fix
- aca348a6 - Persona ask: a backfill that did not fill a gap no longer lets the line invent the missing fact
- 092c956b - CHANGELOG: record the not-established commit
- 750afe95 - Responses backend: an account with no credit is a configuration refusal, found by a live run

Reviewed read-only against AGENTS.md; behavior tests owed are marked TODO(DEV-12) (thinking-cue two-character test, bubble settle browser test).

## 2026-11-06T20:20:37-05:00 to 2026-11-06T23:47:06-05:00

Range: 873f215f..a1ca615d4ad76631dd3b38dfcdbcb609fdad06a8

- 02ad7a55 - CHANGELOG and handoff: record the persona commit
- ab0717df - Voice chat: talk to the innkeeper with speech to text and text to speech
- aa3d3d31 - Voice chat cleanup: one definition of the shared wire types, typed speech causes
- fee59dff - Speech: the number of kept voice clips is a setting (DF_SPEECH_KEPT_CLIPS)
- 5b8d3dbe - Elf and innkeeper talk by voice; bubbles clear of faces and one at a time
- d2a4ccfb - Wave 4: uncapped dev settings, one surface per concern, typed causes, TTS/STT switches
- e8d73131 - CHANGELOG: record the voice chat, elf and innkeeper, and wave 4 commits
- a1ca615d - Follow-through on the wave 4 review: timeline scan, typed launcher error, millis sweep, switch test

The wave 4 commit holds work from three implementing agents and the TTS/STT switches, reviewed read-only against AGENTS.md; the open review items are listed in development/cleanup-2026-11-06.md (Wave 4). Owed tests are marked TODO(DEV-12).

## 2026-11-06T15:56:58-05:00 to 2026-11-06T20:20:37-05:00

Range: fd23133e..873f215f1650fccd0e916ba8b5bb52f20338f50d

- f397c1c6 - Playground: a live caption sits above a roleplay card's caption bar instead of on top of it
- a310283b - Agent rules: read before you write, no duplicates or inventions, workspace hygiene gate
- fc6b50ef - Playground: bubbles never cover a face; eased camera glides; zoom_limit control
- 873f215f - Persona system: authored NPC personas, edit/generate/backfill API and CLI, chat pipeline design

The commits before f397c1c6 in this range are listed from the previous block's bookkeeping commit forward (fd23133e). The persona commit holds work reviewed independently; owed tests are marked TODO(DEV-12).

## 2026-11-06T14:25:21-05:00 to 2026-11-06T15:56:58-05:00

Range: d0104f6a..3e8f1c7cb6f6497484db7d7ab453fe2117466c29

- d0104f6a - CHANGELOG and handoff: record cleanup wave 3 (bookkeeping carried from the prior block)
- 3e8f1c7c - Logging and dev CLI reach: HTTP served lines, client and timing reports, read verbs

At the owner's request this was stopped before every review and fix pass finished. The CLI-core unit was not independently reviewed. Integration checks passed.

## 2026-11-06T12:32:12-05:00 to 2026-11-06T14:25:21-05:00

Range: a3304bdc..7003ce990186e2ac4abbb5927af47c127ec44d0e

- a3304bdc - CHANGELOG: record the cleanup integration block (bookkeeping carried from the prior block)
- 7003ce99 - Cleanup wave 3: typed CLI refusals, StatusCode, key() everywhere, typed errors across crates

## 2026-11-03T13:01:12-05:00 to 2026-11-06T12:32:12-05:00

Range: d0eba878..490ba5906d3beb4f96e5f7861ddcbe9b551a07a0

- 490ba590 - Cleanup pass: one surface per service, one interface convention, SAM scene layouts, testing studio

This one integration commit holds the SAM scene-layout work and the cleanup pass. The block starts at the baseline commit d0eba878 because the work session's start time was not recorded. Verification and follow-ups are recorded in development/cleanup-2026-11-06.md. Commits from d0eba878 back to the 2026-10-27 block were not recorded by their coordinator and are not covered here.

## 2026-10-27T20:50:26-04:00 to 2026-10-27T22:14:33-04:00

Range: 703267289d580d933e07b623fbea6fbba4ec4578..6d0ce07e1d775d8bff9f569b23826a0503e13035

- 6d0ce07e - WIP: checkpoint unified imagery implementation and pause handoff

Explicit user-requested checkpoint of incomplete work; known compiler/test failures and remaining integration are recorded in planning/imagery-implementation/CONTINUATION.md. This block does not claim implementation approval.

## 2026-10-27T18:00:00-04:00 to 2026-10-27T20:50:26-04:00

Range: 6c6c0d4a797fe817a474fb5dcae548a834879f4f..703267289d580d933e07b623fbea6fbba4ec4578

- 9da16bff376662ab470d4064fd8cf5d5d20a3a57 — Checkpoint portrait routing, dialogue recovery, and presentation changes
- d20ce3317f53796df9dabaf66ba370aeffbd47a8 — Import unified image and presentation architecture plans
- 10624f047f1dd2e99ead67441f049f7220b9e846 — Add versioned canonical image recipe keys without changing legacy cache identity
- 6fe8cce4358bf76b61787384b6f4719ad6abacbd — Introduce validated imagery requests, transform contracts and configurable execution policy
- 703267289d580d933e07b623fbea6fbba4ec4578 — Freeze durable imagery operation-store scope and record remaining dispatch prerequisites

## 2026-10-27T12:00:00-04:00 to 2026-10-27T18:00:00-04:00

Range: 35710242a2d3a5d0d7d6396daa3ae37aaaabe8fd..6c6c0d4a797fe817a474fb5dcae548a834879f4f

- 2842392d029fe5fb45d3b830311104fe9830d19c — Allow Codex storytelling longer bounded deadlines
- 4b47cd25ff2c1c4b6dd737e3371580e7f5ee6833 — Extend startup readiness for Codex games
- 6c6c0d4a797fe817a474fb5dcae548a834879f4f — Initialize startup Jev with the shared ledger

## 2026-10-27T06:00:00-04:00 to 2026-10-27T12:00:00-04:00

Range: c380efd384a2e89d0d84859c3b31687b19ae90e5..35710242a2d3a5d0d7d6396daa3ae37aaaabe8fd

- e1416642326b6cb87f9497cc4b52a01dfb947634 — Fix host-approved hero rejoining
- 6bc165208e2669d5a483e54ae9027020abd4cd17 — Fix market actions and gameplay displays
- b8fbba0d4c9f58c4261068c2352b679fe44e7f6a — Add experimental Codex storyteller mode
- 35710242a2d3a5d0d7d6396daa3ae37aaaabe8fd — Add scene plate cadence regression tests

## 2026-10-26T18:00:00-04:00 to 2026-10-27T00:00:00-04:00

Range: 1b55c4083958e90543fe4881af00908dfbc9896d..c380efd384a2e89d0d84859c3b31687b19ae90e5

- 71acc170c6d3fdf8e99f09589527225c57a614df — Phones join a per-session game over the Wi-Fi; its launcher shows the real name and date; child ports are self-chosen (#1459, #1460, #1457)
- 1698477cbbfc1cd333618e5ba6e64859f9cabbc7 — df-hosted: drop the removed campaign-wizard methods so the hosted adapter compiles again
- 5eb2249c34210a7002e5041ab44353b4553e6f59 — Imagery: stop the missing-presentation warning storm; prove session pictures through the real route (#1468, part)
- 6950cfe7a34017533a8b261fea63947c759858b1 — Tests: make 25 journey and tactical tests reliable (#1456, part)
- 872bd4ecd0d8069e87a691f910e03584a5ab1c6d — Tests: imagery, plate and preview tests follow intentional changes and stop sharing state (#1456, part)
- 75e524379f48ae7c398ca5b6e89b30982a106358 — Drop the cross-owner foreign key from campaign preferences; fix three gameplay tests (#1456, part)
- ad5c2315e47ed67b7d982e548b4ea1ee39be3c90 — Table display accepts signed picture addresses: scene pictures load instead of 404 (#1468, part)
- 2a3c1b2f533f858dbe4a033f4542b6cd718183b0 — Table display: the opening narration panel stays above the party bars (#1469)
- 8069c000a8f388b4f25cc6164997b7a3b811c7a0 — Seat recovery moves off the TV: a returning player asks from the phone and the host allows it in the launcher (#1466)
- 773dc6df2c1ce2e2f8f8a44f9133d8f2d8920819 — Player lobby and play screen: start action in reach, Share invite, next-step guidance, compact hero summary, readable gear (#1444, #1445, #1446, #1449, #1450)
- 4d03db43c87cb4a1e3c54376c6175e03a1ebc9db — Signed pictures and voices reach the table display; a grant refresh never restarts a picture (#1468)
- a00ee8ef892a2b861ae439a59b90fa9d88db0c4f — Free roam always starts: personas and neighbouring places degrade instead of aborting the city (#1472)
- 263021909af496314bcfdda383f5a58368936ba4 — A per-session free-roam game gets the launcher's ready limit, not 90 s, to build its city (#1477)
- 41544239bde2ede979e9464a9e126cf0f7beed08 — df-tools passes wasm32 Clippy: native-only items gated, test modules last (#1471)
- 8a15eff09fb1acd8516ba48eaf7253fbb2b8c803 — NPCs hear spoken lines again: the dialogue judge is configured after the cost ledger opens (#1478)
- f908f6d0c5b48c059a8b9309e0ea9d03f63f2fca — Free roam start: each gate and city attempt gets its own deadline and its rejection is fed back (#1476)
- c380efd384a2e89d0d84859c3b31687b19ae90e5 — Vendors answer price, origin and gossip questions within the reply bound (#1473)

## 2026-10-26T12:00:00-04:00 to 2026-10-26T18:00:00-04:00

Range: bcc59c01e943b2bcbb7f7ef24a5a9f556bdeb10a..1b55c4083958e90543fe4881af00908dfbc9896d

- 106f2e58f30b509968f30814051bedc04ba74c23 — Player rejoin: closed tabs return to their hero; TV-code reclaim; reclaim listing no longer leaks tokens (#1273)
- b8b5d6774efeaf886037f38a2e5f3fcde26daa73 — Local runtime supervisor: Start places each session in its own game process and launcher (#1422, part)
- c3774a5363c6231ab036a81753114cc75be04b78 — One name per game: saves and the preview catalog use the adventure's own title
- c8b75451fe90b21085445952b4adb958a734a822 — Table display: caption stays above the party bars, last place picture kept, quiet sound control, clearer lobby (#1426, #1427, #1452, #1453)
- d9d96b95def8fd0c804cf294c3f2dbd11a728312 — Player play screen: no unintroduced names, one clear action entry, honest submit labels (#1447, #1448, #1451)
- 4eab116e1c6616a389b87cde5dd62fad87c46a95 — Account dashboard: price beside Play now, Resume first, one spend figure, no broken thumbnails, compact phone nav (#1430, #1431, #1432, #1433, #1434, #1437)
- 10ccad0efe3f1999331e61ca4125664ae02fc554 — Saved heroes keep every creator choice, not only species, class and background
- 4b774eb5bd646e354f62cc7e52c2ffb8c9100e33 — Game launcher: open the table display and the room code without scrolling; honest display status (#1428, #1429)
- 4a983e9260198de24da3750ef81c6be9ad557651 — Fix six tests that failed on main (#1456, part)
- f9da7e75f2950cad828728a541946ecb21287668 — Account start page opens each session's own game launcher (#1422)
- 96ee53e9607cb1f4020b922b513d3f4d2b630858 — Planning: gameplay settings live only in the launcher; the website has no campaign wizard
- 299a1f4cbb992b110d80480899bf56c305400c15 — Planning: the table display is for gameplay only
- b9f02e1a7de6de9bd00fa2cf7a9f34a9d363d1da — Game launcher: a session the account started shows only gameplay settings (#1461)
- c784fbac3122e72b5ca8f8089213127054c36e1a — Delete the website's campaign wizard and gameplay settings (owner order)
- 5f020176a3406c636ea5b83d27aa0612413eb5f3 — Portal: remove the campaign wizard's endpoints (owner order, part 2)
- 433e023a5707e6eb7469ca0d6d89afd40c3ade21 — Remembered player seats expire with the run and offer "Not me" (#1458)
- 6d0a378a688b8e629efcaa8a17776d2d8cc51bfc — Hero creator: name and basics first, Next between steps, optional portrait, plain labels (#1438, #1439, #1440, #1441, #1442)
- 6a7b9504f9dcda05efd3697224dc77440e97c8b1 — Scene inspect list leaves out party gear; TV lobby invites heroes before anyone joins (#1462, #1463)
- fd31ef1b8c455adff053097c75bebdb711ba2972 — Preview: accept table display and player links on the host's private network (#1459, part)
- 6dc3b5299aa6d28f0b96ad610db884d471015a94 — Hero creator: say plainly which choices are still missing before Confirm; name the swatches (#1464)
- 919232c1e1e2a73b2fb67a41c3a5710f58a30b17 — Table display keeps the last place picture when a scene picture fails; no broken-image icon (#1467)
- 46c91e1712dee73b1484077adb15ffc892492a1b — Tests: repair dialogue and NPC dossier fixtures that lagged intentional changes (#1456, part)
- 1b55c4083958e90543fe4881af00908dfbc9896d — Account dashboard: thumbnails as images within the Content Security Policy (#1470)

## 2026-10-26T06:00:00-04:00 to 2026-10-26T12:00:00-04:00

Range: 39a3d5651380b01042efc0842e5a5da0ba855438..bcc59c01e943b2bcbb7f7ef24a5a9f556bdeb10a

- 0540e76b09a1969748bbc6ece754da57c0ee3e21 — Remove the 700 KiB account-app wasm size budget
- cd1b49ca5e4b5a29027d1e3db3f817d153912431 — Play now: one click from the dashboard to a session; one lobby, the game's
- 4be5cba32bd8a20d06b6a7bc72542a3379a4f4fe — Play now approves credit and starts the session in the same click
- 95433e9744ef26522a8b6b3b003446b996314a4b — Pre-game launcher: web account -> Play now -> launcher page -> table and player screens
- e7373cc67efe9b9e13a812f5cdfcbf002e0a22ef — Planning: the concrete game start flow (account -> game launcher -> display + players)
- 1c2cf77d8e5cc94991297cd7d9403a9448a5502b — Account hands off to the game launcher; tunnel tests fixed
- 2972acca949011842439c1048aea1b2b5c3c8ac1 — Player client: fix garbled separators (Â·) in hero creation and status text
- d1f791867e3728f6013d2477d7901e53cd6e40e8 — Start flow hardening: Play now resumes your running table; start page stops idle polling
- f9af19cf6f9cd4b47b835159c9055911764c525f — df-campaign: make the delayed invite-lookup test deterministic
- bcc59c01e943b2bcbb7f7ef24a5a9f556bdeb10a — Account start page: launcher link for session managers only; polling backs off and stops (#1421, #1423)

## 2026-10-26T00:00:00-04:00 to 2026-10-26T06:00:00-04:00

Range: 975667d8174ac7042895d48665e779c2b6a8c5c6..39a3d5651380b01042efc0842e5a5da0ba855438

- ff44a9f37e7a699b1e00537232310188330637d2 — df-tools: fix 29 long-failing lib tests (storyteller, plates, imagery, place music)
- be3814c2ba9e36fcfff28b48a6e4ec485e4c5217 — Launcher: player-facing install errors, developer detail only in the log
- 39a3d5651380b01042efc0842e5a5da0ba855438 — Text provider: an OpenAI account out of credit is denied, and the log says so

## 2026-10-25T18:00:00-04:00 to 2026-10-26T00:00:00-04:00

Range: d3d45ce2c53bee8d22bdb27665505b80c109a745..975667d8174ac7042895d48665e779c2b6a8c5c6

- 2cd49ec6234f17aab86e54905fb8866aca4a6e1c — Deploy: hosted portal release, provisioning and rollback; private logs; account switches
- 3383f8927b90dc04bb338b46123651b123295358 — Add the end-to-end flow suite and the direct Google sign-in design
- e88a1ff407bd878333fcc7a331c60022f07af372 — Site: stop the how-it-works steps and status pills overflowing at phone width
- 7be7af979abd3f5e4ad82768c9fad792ef045c8b — Pin the e2e Playwright version; customer MFA and locale decisions
- a56af1379ad38aa2fd01330fb6b93ae1202ed4ed — Finance: refunds and disputes through the ledger boundary, host funding hooks
- 794491d23a9ae15414e524d284e2483585c6303c — Save store: tenant-scoped row security, epoch and parent checks on checkpoints
- 136511436ac97c4e7b3b55600498d4aca6ce6e53 — Accounts: direct Google sign-in, personal tenants, account store and migration registry
- 82bce6157995392fd7dc9cacd655b11078cfe92e — Portal app API and account app: guards, OAuth routes, campaigns, operator bootstrap
- 6018a3a64d8f1cc7e0247a610a5ea342fa7e7bd6 — Support inbox ingest with Jev triage; telemetry export
- f7325332ea0cc209ff4473ef567000f955360540 — Prices content, portal env names, coming-soon and operator e2e checks, issue triage
- 8f1b01e0f8783923e789bee93694dad48c5d301d — Integrate remaining lane work: gameplay tools, hosted funding, portal, refunds, bug-hunt fixes
- 34942d33509a58a42d25256bdc18b8e0ba471998 — Fix CI: rustfmt, test-only tunnel authority constants, demo image target dir
- 975667d8174ac7042895d48665e779c2b6a8c5c6 — Clippy-clean workspace; df-tools test suite no longer aborts

## 2026-10-25T12:00:00-04:00 to 2026-10-25T18:00:00-04:00

Range: 404dd5820c9924f64d480231402ea713f0d0b004..d3d45ce2c53bee8d22bdb27665505b80c109a745

- 73450c2de90cef563559fd0182918ec61a8dbf26 — planning: design the support inbox queue for the admin console
- f134d06f272e2709674725de0a85ba58b4b845e1 — deploy: demo image on GHCR, nginx edge, deploy by digest, and production/development profiles
- 3a42996d9ea07ca675381e6a884b17f74e050da2 — release: baseline revocations on every verified release, never a movable tag
- dc272dbbde340c8d9cfdbc1b402b4db27974f516 — licences: per-target dependency inventory, third-party notices and a licence check
- 7980557beb01b971dca18ac061eb08d75be6bc98 — core: shared identity, auth, observability, protocol, session and UI types for the launch stack
- c468a126a3e96cf590e07bccbdc05d43b82fc867 — persistence and money: account, campaign, media, runtime and finance stores with migrations 0005-0024
- 0ea6949af6cc074516fa02cae63d598c761b98dc — accounts, campaigns and the account app: df-customer, df-workos, df-campaign, df-portal, df-account-app, df-support
- ed9586d4b70a9a1cb21f15b268a5c9bac4dfa6dc — media, providers and runtime: df-assets, df-providers, df-server, df-runner and the transport
- b7d58e6528d6b71aa1d6c8ce45d3e92905c2559b — game: metering, imagery quota breaker, SRD guard, latency and test fixes in df-tools; acceptance tests
- c53f3d8908b3a489628daea581fe3866d0b16aa7 — workspace, CI, ops scripts and planning updates
- 3413e866045df3cf6c2d479853a8155c8d0f28af — providers: use expect_err in the fal media refusal test
- bc4e78cd0afad7f123e7b0f5634dfe196420bd8f — imagery: tell the table when the image quota breaker opens, once, and clear it on recovery
- 032f6bd19a6cb329e3be7f19ffada2aa8c0b93d7 — transport: exact fault boundaries, an owned reconnect loop and seat fencing on reconnect
- c1b6900c45f29be00b001818eb1641176287cb5d — tests: complete the player view initializer with the new notice and spend fields
- 3b88179e4618a0385e174fa6f804c6cf2a5a232a — support: df-support contracts, ports and fakes for the support inbox (SUP-A)
- b05d677a17c1004a5a52f4d5a096a87ab7d2e14d — finance: per-period reconciliation and a read-only journal verifier (OPS-04)
- 865923161ebdd0b19a3adba39a9db7657d8befe8 — persistence: enable and force row-level security on every df_game table that has a policy
- 4917a176b209ec1918a8856589866ce8d24ece1f — finance: bookkeeping exports, reserve report and bank and payout reconciliation
- 86dab2f886e9eee88a1a5fa98900385b1be5c4e7 — deploy: business identity hooks, seller line rendered at deploy time, and Resend mail settings
- e09cbafe541d63cc2b40b5bc3a8420993d26b6e9 — game: meter the SRD guard's own calls and never price an unquoted call at zero
- f2e7fbe4ce4b41e805ada726707e70f085867ab9 — tests: measure the free-roam view budget in thread CPU time at the original 500 ms
- 4a91b790efac5e06f8e13e4cff7f6100b8e21299 — game: signed short-lived media links on every private gameplay media route
- 299a0c913837b6d41ab192c3dd60620d1c85033b — accounts: sign the user in after verify-and-set-password, explain why, and switch site copy when the pilot opens
- 48bafb5d199d7f2456bbbc990a7890badaa370a8 — campaigns: session link from a started session to its game room
- 2a572f4bc4098ad659385008454b9b1b965de02b — Upload demo deploy files to a private directory with hash checks
- 4127bf9a319d88e3c5ae1586f79681492b81efa3 — Add df-hosted: the portal on real PostgreSQL accounts and finance
- 0cf762ccdcff944eabcb638ef8789462a7645e51 — Bring Cargo.lock in line with the committed manifests
- d6a1c0e51da4e7a6caff62e8bce42655c7c5d656 — Site in Spanish, German and French, with a language switcher
- 60d77b917048b5a677ac53630db9bef3f07a59e7 — Fix French page asset paths and add translated 404 pages
- 2d44e0297801d3f398d5eb150860aadbf29521e0 — Stop media grant tokens carrying the raw seat credential
- 39fbf5bf586f09f935c426b11d28a9272df7cc30 — Wire hero choice, campaign drafts and the lobby on the hosted stack
- 9dfea641d94350fe3b4ab95bc27ad8f77756b76d — Take Stripe test-mode payments in the hosted portal
- 0dc8f571f9836d07dfcd20e29ce3568767dd40a8 — Let a started campaign session allocate the game room and enter it
- 681cee3bf1a2ca0c36c10244dec3fc09b4fbbc65 — Bound idle and long-lived game tunnels and cap them per seat
- 8d943fb6af3ed2879d1d5415ed26b8437869a14a — Bind media grants to their route and to the real seat credential
- 1ab58e1847126e788056de53cc7fc5258bc00b2d — Call Stripe without holding the checkout database lock
- df9f3ed2b46938d9c6d2c7d9a26616737243fc4a — Restore seat-only creator portraits with per-route principal allowlists
- 52bc4b30d83ec06e599e2e41bdd8447f57d2b19c — Test tunnel idle, lifetime and per-seat limits on a paused clock
- 9ad3c68dde6b6bd851e33db02c67f9639c6582e9 — Mark the shell scripts executable
- 651f46cb0aa9b14122f0a53906d13d3ae574e846 — Repair HEAD builds: lock file and renamed verify contract callers
- 32bb500b8694031ad4e66d50af7534534e6b7e27 — Fix five browser-client lint findings that fail CI
- bc87938a41a9b82b90e5c5665baf6c4407c00efb — Add the hosted server entry point, save points and the support inbox store
- 415c76948366dde1d46fa534f5244b32939c639d — Site: coming-soon accounts, operator hooks on legal pages, new org links
- cfaafdf49955dc8f1dd772abcfd2b2c73e7a237e — Repository presence for the dungeonfluxgame organization
- f9a8e571cefc8865ac72dadaa0b52b594a967ffd — Clear wasm and customer clippy findings that fail CI
- d3d45ce2c53bee8d22bdb27665505b80c109a745 — Nightly PostgreSQL backups and a scratch restore drill for the demo host

## 2026-10-25T06:00:00-04:00 to 2026-10-25T12:00:00-04:00

Range: 99c865809e11d7fe836086626bf480cfc04c5cb3..404dd5820c9924f64d480231402ea713f0d0b004

- c78f8816b379f884e58caf7dfc605814c6a76053 — imagery: keep held pictures servable without exposing the shared cache
- 559269470d2d3dd59c9c2cd55309b67b3983fbc3 — campaigns: add membership, invitations, display pairing and the event feed
- 5c06fc863043dedf97bfcac5e06ac986dd71adec — deploy: refuse duplicate binds and add a staging qualification list
- 2a07f4b5b388d1818d280049803709317156d881 — planning: design Google sign-up and sign-in through WorkOS
- 6dd065d88f3daa6100e64f34bf6946d72b39a350 — site: link to the account app, and make every page previewable and search-ready
- 41963498247965b4c85522f3fcb200d1f4894257 — planning: research compression and resilience for gRPC over WebSocket on poor networks
- 127134c8a9b0b1b25ab0e6bb625711621c0cea5a — planning: design the integration API, session embeds and share links
- 03c376b4da53dff7d699551e2a4071c7619e81d9 — planning: legal risk review of rules use, trademarks, libraries, providers and money
- 78250e2ec5c50a60aea2517951eec10f1174dd41 — planning: privacy and online-service compliance review with build tasks
- a3133bce36a6e837543a2d2cbc03213e9ac13188 — rules: bound level-one hit points by the recorded character and keep legacy saves resumable
- a7748329a8ab3071fc415b471e3053fb938dedf4 — Restore the gameplay view delivery test build
- f888dfd3754bbf6b563149368935eb84e69a0fa1 — site: say what is live today and add account placeholders for the static host
- 53dbaf75b237c12a79c4535f2b3e602dc6332772 — Format the df-tools files that rustfmt flagged at HEAD
- 3f94977a0ea555c5d5c7ec0cf40c55bdbaeaf3ea — development: one tooling entry point, editor defaults and the versioning policy
- 55130c9258443ece8cc911f7465efbc8d1f6c12e — ci: pin the signing workflows' actions and refuse to sign without protected environments
- 3f990907273c80f893ec01d113255b13457ab5cb — gitignore: keep an owner-only /private/ folder out of git
- ce938ef91d6a206da50f96c4d691149c9acd6b9b — tests: restore the gameplay view revision peer test build
- 364a37dbeba8f69bd08d57e5c4bfd03cb0efa368 — site: publish support@dungeonfluxdnd.com as the support contact
- 404dd5820c9924f64d480231402ea713f0d0b004 — release: find the previous signed release automatically instead of trusting the dispatcher

## 2026-10-25T00:00:00-04:00 to 2026-10-25T06:00:00-04:00

Range: ea2a8b94710aa3512552ce515b8e25c2f08e247a..99c865809e11d7fe836086626bf480cfc04c5cb3

- 31420f68545203d093ed4a56d56f1ee1cbb957dd — docs: redesign the public site around the game's own imagery
- 817f5d3d0aecf386a17ea1e11d024ba5f47204e2 — planning: add the campaigns and table design
- 1c9692d17461bad9f1ac49497fa6ebb73a6ababd — deploy: add container, staging, secrets, database and Terraform setup
- ff3c0fe2cd74f8274effb1fda0290f329e095094 — rules: stop Goliath reactions from stalling a fight
- af1fadd6628ef6f906c2f1b538c08984e8dd168c — planning: add the money core and accounting design
- e6e098c24f43c2810937221cb753f2dfd8df01d1 — deploy: add production stack, Docker API proxy and signed releases
- 600ab603b94cbcab8b989e55337be1aa19e41a26 — tests: add the launch acceptance suite and a sharded test runner
- bb29291640964744ec55ea5ea80e9895f3caa5ab — gameplay: never take a ride fare while travel is blocked
- 63de9f9e5e43d223aaecd36b6f14ae8788a4fd9f — deploy: gated activation, monitoring, backups and PKI hardening
- 3fcfac09561477b619d9e7495fd1a02b63942135 — cost: parse sources to prove every charge is metered
- 869a2ea0e5631dbcdfe593de917408ab1011be8a — resources: settle only the active attempt and bound idle entries
- 30b20537f26710d1bb47f934078c6b474a35e440 — deploy: limit the database bridge to the cluster's own addresses
- 99c865809e11d7fe836086626bf480cfc04c5cb3 — telemetry: use the right O_NOFOLLOW value on ARM Linux

## 2026-10-24T18:00:00-04:00 to 2026-10-25T00:00:00-04:00

Range: 95ca8684a62f6c0966b3477b44ac347fcada3a63..ea2a8b94710aa3512552ce515b8e25c2f08e247a

- 231bd4e6a257d2fe15cc0d47a474d24fb4518634 — Narrative and NPC dialogue: names learned, personas, concrete answers, item looks and requested rolls
- ff640c034be7c08e64719434f3a8384ea1a6eb00 — Pictures: item focus, foreground pools, measured plates, plate cadence, lore-aware rooms, dev image profile
- 7fe4aa0e249a4a5963336914e68fcfde0f6a1a72 — Places and free roam: stall walks keep the market's people, background look-ahead, stall owners, personas
- e208377bf429f90129003a3b7fb900462a979888 — TV client: speaker close-up, focus layer, thinking dots, arrival mural, narration once, no scroll bars, tuning
- 5fab25c0f04657ec31c0dfb05e988d1bc614506f — Launcher: picture cost profile, display tuning path, fal key for scene pictures
- 41cfebc802715f65c1dd1f744275a3603dd7166c — Planning: issue triage RP-103..140, REF-070 item focus
- 9ccc1e26a9a7c5c4e8707815d0be5563d9971c63 — Server core: lore and social memory persist per run, look-ahead owner, view-size guard, voice casting report, dev control
- 422f2d11b5a9565299036cb2d826094b5024d7a1 — Dev pictures: every kind at low quality and the smallest size the provider accepts
- 7d6bb6f16f8ec42175e49d2d87c0f86146f610ff — Providers: table-driven PNG CRC-32 and move request bodies instead of copying (W6 round 1)
- 4cfcad33ad206610181a0757482dba86bc2412ab — Client: outcome fingerprints include the outcome sequence; drop the inert catch-up impact branch (W5 round 1)
- 50bdb5c7903b995fcad2b0fab8733dd1e31c833a — Coding style: one governing standard (naming, comments, structure, typed errors, performance, defined patterns, tests, reviewer checklist)
- 1f946f65a9753e814b1608811a2e50a3afb9109c — Planning: observed image spend 2026-10-18..24, triage RP-141
- 57b5432b08542bb28da9a9d31c94102cad3ffc38 — Pictures: per-frame clip gates; the presented and shown plates keep their layouts (W2 round 1)
- ca083756e9d516cb6263c0b6835ae17d91c0c2f5 — Style sweep S07 batch 1: clearer private names in the TV client (units, MAXIMUM_ limits, domain words)
- 26d9d8d96177d54b127c8f8737e8a899e8bfa088 — Style sweep S08 batch 1: two comments that state why (server-owned health variants, the camp-art override)
- eda2113e82a20d46a68594783a298d228cf054a7 — Style sweep S07 batch 2: units in TV client names (real_ms vs development now_ms, intensity_permille, maximum_bytes)
- 69183d7f61852c32e88d2be77f36c46f35188cd8 — Research server concurrency for hero-line latency
- 6a81e5b2533be35886f0e1d9f40a319a8177ebcf — Sweep S07 batch 3: units and booleans in TV client private names
- 727c6c2a30c911af3e24d71c672869c5f9056ae8 — Launcher review fixes: bounded log tails, poison-safe records, request lines
- a215e2279a49c1faf610e8e86a131858e5ff8e91 — Keep a native-only music test out of the wasm test build
- 648aaa4b2481d76359fee7d8c20f594ddebf082f — Server core review: pin the 4 s Jev approach deadline, share the journey audit
- 4d39adf82f2771203152c12f87e4326f2def0954 — Sweep S08 batch 2: drop banner and restating comments, clearer TV names
- 9337388537eabccd2c9a20a84fdc2b39ee540d0c — Fight witnesses: validate the observation before asking anyone; bound dice pools
- ace8bba0c9ce1f392f7f5a1f1f04425502a74b45 — Sweep S07 batch 4: permille in head-box parameter names, MAXIMUM_ bounds
- acabba76a70ed96b5a968ab230a9edcf699bc42e — Sweep S15 batch 1: byte units and bounded-append names in df-ai and df-assets
- 183e506f4f1f2c6b44f45779c8949312420f18eb — Sweep S16 batch 1: byte units in range reads and capture bounds
- 35d98173976d5c9cd4689b0deefa30a2213969c5 — Sweep S16 batch 2: descriptive parameter names in df-audio and df-content import
- b55fa98612459494134383598af8188de8a36fee — Sweep S15 batch 2: clearer fixture helper names in asset and audio tests
- 441908c461975453090eb0c543dab0ffd7b74131 — Sweep S01 batch 1: clearer locals in courier, foresight, witness and combat entry
- 10de8c09abf9fa1f2fb786d8b4a1b795cc59e852 — Sweep S15 batch 3: name the graph walks and their state in df-content
- 3b2a95af3e3709fef55ab13e4a83b6fc93f5a1cf — Sweep S16 batch 3: spell out closure parameters in pairing tests and launcher keys
- 742762a2f62a07274634ffebc26deadb24acc91d — Sweep S09 batch 1: clearer names in combat beats and dev CLI dice and place
- b959db663c436935bddbeb22fa69637841372f1f — Tactical AI: one route search per cell shared across targets
- b509d6cdd7e70a0ef55d57d0dfdf1c8edcfeb748 — Sweep S16 batch 4: MAXIMUM_ bounds and byte units in the launcher
- 404cfa39e253c3449d34ac4ced14f18cde89193f — Sweep S15 batch 4: predicate and helper names in df-display
- d46b41e1766ab2cd75a0938316f70edecc0b874e — Sweep S08 batch 3: share units in scene placement crop math
- 715c2156a7404afdb3e7fe56008978984d01caf3 — Sweep S02 batch 1: result names in affordances, encounter outcome and fight lines
- 9c23c3794be72cb7273ec16c10974a0309bbc739 — Sweep S14 batch 1: clearer names in combat candidates and utility ranking
- 3b6f4436579cd4cf8b07adb4e22de64423566a36 — Sweep S15 batch 5: MAXIMUM_ bounds in df-experience
- 8f40025694e7b095521f19ba7a478873881fc494 — Sweep S16 batch 5: predicate and unit names in df-locale and df-media
- e0380be9ef0296fac0bd83005d8d56995c574190 — Sweep S13 batch 1: feet and byte units in combat movement and tactics names
- 61e4f20068f84ac383a004df92e846d459864cf9 — Sweep S10 batch 1: byte units in build-set manifests, step limit in dev play
- cd3bcbc43e8aba2b33870b2fd7ffaa44403f7f4b — Sweep S15 batch 6: descriptive buffer and offset names in the launcher
- a937e45c8f8cb7341d79b8095fe0340f0edbf7fd — Sweep S14 batch 2: next_state and admission names in commerce and encounters
- d910459805f72d5c7c11d0be6c2ce94d31aba974 — Sweep S15 batch 7: unit and role names in launcher platform, saves and server
- 87f44ffe75a8dabdd4cb13513742a91f43a6b354 — Sweep S16 batch 6: role names in speech tests, checkpoint transitions, observe fields
- f221895c4fdb25f3da33a547c4c9cdb36d9b7790 — Sweep S13 batch 2: liability, ammunition and fixture names in combat and commerce
- 1822647bb0815a613905012d56a955ec14edf6f2 — Creator portraits: drafts open only with a per-draft capability
- 6e6c20d1b65bfff63bde05ec3ef516b424ba4614 — Sweep S14 batch 3: initiative, basis and byte names in df-engine
- bd6ae1089f88b1e7d19e1bfcf58c2ce83eb59dc1 — Sweep S13 batch 3: byte and id names in encounter escalation and fixtures
- 0fc8b9b98a5c86fd981a3477883590b7a0a15837 — Sweep S15 batch 8: selection and dependency names in df-media and df-model
- 77c7a4f0f644a7a060ed28450ee91dd2b3f99282 — Sweep S07 batch 5: units in TV clip, party and seat-recovery names
- 208b4f11db1195d38fb159be45c5c2578e886607 — Sweep S13 batch 4: basis, byte and selection names in df-engine staging
- 1431143d68ce2dc19b22e6a38b5325a3b8559c3b — Sweep S14 batch 4: record and byte names in world staging and fulfilment
- 2ca661a479c48c10504ac38cdaa90c453cfbc0f1 — Sweep S15 batch 9: MAXIMUM_ bounds in df-observe
- 43c915d58687c219113baa97f8076fd9600066f9 — Sweep S16 batch 7: fixture helper names in observe tests and persistence
- 4ddb4e4ee299f36f4fadb1afd6eec39592b795d8 — Sweep S01 batch 2: clearer names in journey sessions, outcomes and rewards
- eade3ab2acd666f4717662af288b6859908330ce — Sweep S02 batch 2: predicate names in enemy tactics and narrative phase
- cceb2687732335122012a28fae3fb8593aedd822 — Sweep S10 batch 2: units in roleplay wait, fixture sizes and approach timing
- d5632b980fdd7a9368b439e016fb97ed303b220f — Sweep S08 batch 4: hit-point names in presentation tests, drop banner comments
- 248f475825bae1e410f181d182d89a7082ef79a6 — Sweep S09 batch 2: units and a named deadline in courier NPC qualification
- 7b9eda175ef1a3f9e644a7911d350eec329cf449 — Sweep S16 batch 8: count and byte names in persistence fixtures and scopes
- 4148440dae43d78b59d06c37f9e33765fe9fd363 — Sweep S14 batch 5: fixture helper names in df-engine tests
- 04ea98bb08dd827018b119692109d582093e788a — Sweep S13 batch 5: basis, byte and limit names in witness and tempo staging
- f2742e5169b67561e8ecc778ab36f9eaf86b7dac — Sweep S15 batch 10: schema-check and unit names in persistence and observe tests
- 8ec111715210c120db54c3b393a2d65bbfe1c505 — Sweep S14 batch 6: byte and destination names in df-engine test support
- a99cd89d0f98cb7f073ec558cbac667313dbcc64 — Sweep S15 batch 11: result and id names in native persistence and action drafts
- f3c33265ebcf4e17e404ee27bc10ce555f4ee350 — Sweep S14 batch 7: retained-byte names in df-intent tests
- 536c004c0a02a0e3473f4dd6246a0f05ccfcac71 — Sweep S13 batch 6: name tempo policy and limit tuples, byte units in plans
- 1217d10f77684d39fde7c9cce3e869585dad2a7e — Sweep S14 batch 8: predicate names in knowledge perception checks
- 776bf874094a229d928598c58034bdb93cc6de3d — Sweep S16 batch 9: proof-reader and backend names in persistence fixtures
- e861bcac3093bf0ca4de879da529cf9af15c5afe — Sweep S08 batch 5: brightness, opacity and seconds in home video names
- e3d746bfb759bd96d11de072665a6835feb0bdf7 — Sweep S13 batch 7: record count name in intent targets
- bfce3955534454b071feb6e9f0e2af250f5d12e2 — Sweep S15 batch 12: is_ predicates in df-player and its test fixtures
- c3a62bdcc28ca03a00d853f792c51241d338b9c8 — Record the owner's concurrency decisions
- b311fe204b18d54bb3871f2bda4798c72ffc6f97 — Sweep S15 batch 13: count, byte and tick names in df-presentation bounds
- a521fcc03a8d3496f46fc0c871f980ff54cff143 — Sweep S13 batch 8: retained-byte names in rules command handling
- bb8b3f8a00a7fab40ca9e82ac1096e254e843e0d — Sweep S14 batch 9: byte, count and scan-unit names in rules preconditions
- 64f2b227d38ad0750e04c8d8e0243e8e5bc24e69 — Sweep S15 batch 14: stop-count and duration names in the battle director
- 43aad2787e5844d96308d00f31026d91a40b70c6 — Sweep S01 batch 3: drop section banners in scene fights
- 34a479994d0b0376bef13f9e49dd9fe26779d7a6 — Sweep S10 batch 3: millisecond names in courier qualification, rating parser
- 804dab3e5db2b45d8078221ce05a2a2ce939a588 — Sweep S13 batch 9: feet units and geometry names in tactical rules
- 6e9a1984f4a7e817f26b0aae1781518f42c39e99 — Sweep S13 batch 10: unit names in tempo recovery policy and its contract test
- 97d8fe770f14cb612b21c04533933d9961d1ab9e — Sweep S15 batch 15: MAXIMUM_/MINIMUM_ bounds in battle rendering
- 4e4b0ee5ec2be31bb114c894297ec71c9f23e978 — Sweep S13 batch 11: reduced-motion and policy names in tempo tests, world bounds
- 15d0a9e32f8c8f6164c93658dff43449e770871e — Make every wasm-only fixture and test target compile again
- 9e2d058011fdf2a1152347fa91e64fee5d9444c7 — Sweep S16 batch 10: result, sibling and mode names in df-player overlays and fixtures
- 24e12b02912f5ced336d36620421f3a294088388 — Sweep S15 batch 16: frame, progress and height names in battle rendering
- 824bc0b329b6f1b70c8a9f52c87dc73c95783069 — Sweep S13 batch 12: fixture helper names in df-world tests
- d40596f0f8555512850624a1883fb5c7111c1525 — Sweep S14 batch 10: spelled-out names in offer expiry tests and tempo
- 7350b151e863b2797d16f3999579f48453cfd5fe — Rewrite the README for the current state of the project
- 1445b9f082f7b865ccbc4c19a6729b77726e6d9e — Sweep S16 batch 11: fixture and unit names in presentation tests and splat tools
- d5e9f5dfa6c1babd7f915238cd06d02f9ad9b211 — Sweep S10 batch 4: hero, step and count names in dev economy, heroes and jumps
- cb6fedd587bcf5371c9ec301839e223cdffb6b1a — Sweep S15 batch 17: asset cache name in render resource lifecycle
- a08b77fb9bd8f51215e1758faaf19b45496df008 — Sweep S02 batch 3: sanitized fact text without an extra copy in kill shots
- 702f1926a84657ee5dcdb85c78b100126c342c10 — Sweep S14 batch 11: ms, permille and share units in tempo presentation and world
- b2101cdfffac098ba82accfff422c3a62c05dba0 — Sweep S14 batch 12: fixture parameter and state names in df-world tests
- c6dbbd4df6a6feefc65f873091c85632795a14b2 — Sweep S16 batch 12: count, index and axis names in battle colliders and feed
- 8a188e0ee822c901fc67633ede16539219508abd — Sweep S15 batch 18: result and byte names in render tests and telemetry
- dc38b89f797694e57e2f8d2a1b165daad65edd98 — Sweep S15 batch 19: fixture helper and count names in telemetry quota and replay
- ee297625c390e7306dcff7b6be31a995a15fcd04 — Sweep S16 batch 13: chunk, splat and ms names in splat streaming
- d84d89a65bee4691e5d68d481804c83d8800a462 — Sweep S16 batch 14: delta-time, instance and clip names in battle effects
- 61d9fe83af31395db638abf14e039f55f6717b5e — Sweep S10 batch 5: hero, NPC and diagnostics names in dev roleplay and social reads
- a2d8e4dff75bd31634be09dc09eafc8ca894f77d — Sweep S02 batch 4: journey_phase local in the session machine
- 5713248a8d3f75d2671ad1b7803db12f97ae98b4 — Sweep S15 batch 20: revision and identity names in df-types tests and df-ui phases
- a680b0d2b0ad19824a5ccc528fddc2cbff8ad4b6 — Sweep S16 batch 15: status and metre names in battle status and world grid
- 5fa35fe91d52de4104807ab492e0a3ebb36a29dd — Sweep S10 batch 6: character units in line cleanup bounds
- 4a0d8eb1dad7f3143f7922a4794d2f4c3556b595 — Sweep S15 batch 21: MAXIMUM_TEXT_BYTES in the scene transition phase
- e8d22ace3372d6b77972198a1d4a34b5115239bb — Plan customer accounts, billing, operator dashboard and the business site
- ffec3e42d7a41b8a1f8476e8b617b6d38dfe4d2e — Sweep S15 batch 22: fixture helper names in df-ui browser fixtures
- 0826ff036e87307b6a1236adb62c49004bfac03b — Sweep S16 batch 16: work_bytes name in the render resource lifecycle fixture
- 44b2a13bc8c8721cd43e991031ee22ed252f00c3 — Sweep S10 batch 7: page and candidate bounds named in story memory
- 9d2b28af79014f7da05f18d9e6a7ef0890c10350 — Sweep S16 batch 17: byte and argument names in the telemetry store
- d6a6226a16806a8f83a116d887187489b0a68e82 — Sweep S16 batch 18: timeout and fixture names in telemetry tests and evidence
- b236f1ae5cbabc88430535925a676f82126df67e — Narrative engine: kinds of conversation and SRD Influence for generated people
- e7842ab7b9a270e712e7f75782c9240e0fa090a1 — Sweep S16 batch 19: drop getter comments that restate names in df-types money
- 5331f697d99706b210957db251bb87891a00bac1 — Cost engine: meter and record what playing the game costs
- cbe10e425df744f5bbd7edf7444b59488d6d28bb — Sweep S16 batch 20: validation and art names in df-ui campaign and exploration
- b7dab941e8ea62233662fd4f061e5d38df44e695 — Home page: a strong sell with a $10 free trial
- 4975bf3942871eeff18c376228b64f76cd818abe — Creator portraits: one size bound for drafts, constant-time capability compare
- 2db972206d9767eba7fa7dfbb5f25579f0fb8855 — Home page: critic-reviewed copy and layout refinements
- f011f1463adcb1e94a82d655013899c6629b707d — Transport and providers: no lost owner wakeups, bounded pinned fetch pools
- f37032428deca9281e28d847c9c217235efe37f0 — Add the master launch plan: business, billing, hosting and storage
- 9d5c990ea848f8afdd965e9e7e3adbcf6e773494 — Transactional notification copy for the hosted launch
- 76aaff7f6fd75f3af357773c6d392c10ca961492 — Home page: everyone signs in; only funders pay
- 3cfa672c24f6b7ff0c001d4d27436de43f2b33ca — docs: add the public site pages and honest home copy
- 11e21435b8e5e10c85bd6ddda2489ab164fa0ccd — docs: show only what a table pays
- d35791ac467c80a35cf8960530a573e8502e5276 — docs: add news and a player-facing changelog
- 10373d0801bef7650b98b76ea00203e03b90d544 — planning: add the asset, character and storage design
- c2e93007016315c112f7ac38a80e4d427a5f39a4 — planning: add the hosted runtime and production server design
- ea2a8b94710aa3512552ce515b8e25c2f08e247a — df-tools: keep TV telemetry alive and placement finite

## 2026-10-24T12:00:00-04:00 to 2026-10-24T18:00:00-04:00

Range: 84a230ad824a62fd8e3e654da45f616d61739b2d..95ca8684a62f6c0966b3477b44ac347fcada3a63

- d04dd99bf22dd1058a975be41db33f0d61964fa6 — Add free-roam adventure choice, start free-roam CLI, and dev_overrides setting
- 0b0d68a48da87e7cb87b02b35e1c9e74b24db50b — docs: REF-066..REF-069 and six-hero roleplay findings RP-16..RP-87
- 5a220949fe9a64f96aaad41685001a4e01213850 — Restyle TV and phone stage CSS for dice, portraits, party strip, and stage
- 1c6c927f4c4225c678d0b2cf0a762e0197a97b8b — Add the free-roam adventure content (city schema, pack, tuning, persona)
- fcffc056365bd6cda4c10b03be7eaae8498984a9 — Refresh TV and phone client for mural, plate masks and seat recovery
- 46ab0b883b01fc416c71b8542995cf462cad16b2 — Update species, dialogue and NPC rules with fact backfill and social flows
- f54a2b79cc876ea2c473572e66e0246058d34ec3 — Add free-roam adventure flow, city generation slots and place look-ahead
- c050f956dcd1ef747d094bbf31dfd5c9997092a7 — Build SAM plate masks, party mural prompts and image review for scenes
- f7d1de0855290a018ad0c87938d74fc5f1199f35 — Rebuild custody, merchant bargaining and journey phases from source receipts
- d361f4c582f8b1128936d85f21e1dd523d881e77 — Add place music pacing bands, voice casting and character clip resources
- eebe59e6ea37b0185e66435b7574417de530bfe2 — Add roleplay and tempo dev commands with seat parsing and audit logs
- 50aea37c6508abf8711e492e5d894f28a7edcae6 — Refresh scene content, dispatch diagnostics and hero and room state
- 95ca8684a62f6c0966b3477b44ac347fcada3a63 — Hand the fal key to games with scene pictures for figure segmentation

## 2026-10-24T06:00:00-04:00 to 2026-10-24T12:00:00-04:00

Range: ce32e4d4ced880d8e56ca4d87d49d85b70be804d..84a230ad824a62fd8e3e654da45f616d61739b2d

- 84a230ad824a62fd8e3e654da45f616d61739b2d — docs: REF-062 map exception, REF-065 exact hero count, six-hero roleplay findings (RP-01..15)

## 2026-10-24T00:00:00-04:00 to 2026-10-24T06:00:00-04:00

Range: e4205952da4055391db08869734ac82249588026..ce32e4d4ced880d8e56ca4d87d49d85b70be804d

- d9f725cf817c817c8a2bc69030312bc567f15993 — Player heroes from their own character sheets, with a long-term hero library (REF-046-049, REF-058)
- 0ac7d9b6dfb49e16ba9c6ab653b26e554b693f0c — Let dev direct plate work while phones hold every seat
- dedceef751818f1e64b7afadef6ac069963bddf3 — Name the exact cause of every refusal and log each portrait, library and reconnect step
- ca09026282c1ff90c604d793de605fe8d931479a — Let heroes have names of several words in any alphabet, and redesign the saved-heroes strip
- 7f802f3dbe6bb823156f48ad98c0d76bc3701b21 — Show all six seats in the TV lobby
- c9e9b19ef5da77a2454b5df34f553d1618f4251e — Record REF-059 to REF-063 and the custom-hero play-test findings
- fe3dd82350ad70fd7f2606b3dffd6c51a762432e — Give a running game the launcher's Play page to itself, centred under a flickering lantern
- 74a5e9df1a55f733b52dc5fc1592462f8ef7e546 — Show live session and total play time and the heroes at the table in the launcher, with interactive motion and dust on every Play page
- d70b5eaf76661bd7ff787748931b44c748b053ec — Turn the launcher's Play backdrop into a random slideshow of ten harbor scenes
- ce32e4d4ced880d8e56ca4d87d49d85b70be804d — Log every launcher failure that used to pass silently

## 2026-10-23T18:00:00-04:00 to 2026-10-24T00:00:00-04:00

Range: f2af44f7e4fc9334ff21d7ee344c7d611fa4d390..e4205952da4055391db08869734ac82249588026

- b122518b9834d51346706fc4af7c26aaf2cb281f — Add the DungeonFlux desktop launcher (dungeonflux.exe)
- dadbe225f7fbdf1b6ab4f759191e736cb2b7c32f — Keep provider keys off the launcher's Play page
- f5fb28bb892b77b96447151db79a731b35d0bf07 — Log every launcher action and fix the launcher review findings
- 5ac9ffd0b94e38b3b48981302962c35a5cf20e03 — Let agents read and set every launcher setting and window property
- 5a0f038d3b50233705da52f99eac76464d57a8f2 — Add the BFL FLUX 3 image adapter and actionable provider failure detail (REF-039, REF-041)
- d47ca07e7ad5507eed1cd7692d68762191593de9 — Turn generated video off by default and prefer OpenAI for images (REF-027, REF-028)
- 47aa057cf247e451415d9486ab44a7fcf34f4659 — Character workshop: catalog design, explicit portraits and portrait scenery (REF-032-045)
- bf96551c59c886409665602f437a78fd15919589 — Development launch cleanup, direct screen entry and a Windows desktop entry
- 4efab15d933e4e55e943d7754979ad9838b4a568 — Validate dev economy edit requests before answering unavailable
- 4ddab36d29a12a320e8f8156182245ecd4d1b7f6 — Game refinement record, character creation research and catalog notes
- 9023232ae2f177730a11ee86a16e898acb1d53d8 — Hand the game server only the provider keys its enabled features need
- 3bddfab132d0d97bfeb4816f2affbbaf4a9f8866 — Gate every paid server capability through one Gates structure
- a5b20b33fd6f0e0c3954871ee310eb78641e2a94 — Make the Play/Settings transition play, and add a launcher animations setting
- 5638521f4810612e5f82cdf9a4d9cb52327072ed — Let the dev CLI read the generation gates
- e4205952da4055391db08869734ac82249588026 — Record the launcher, gates and transition work in the docs and todos

## 2026-10-18T12:00:00-04:00 to 2026-10-18T18:00:00-04:00

Range: 12a32d3a841a1bd66547fa6ca0e826fc874c9038..f2af44f7e4fc9334ff21d7ee344c7d611fa4d390

- cfe072f00b6bc315b3529b57317e9ffc470d3a8c — Battle presentation, home camera, full dev battle control and character clips
- f7eb2782930f5ce9144d5953fd2a003d277c8e26 — Keep tests that touch the forced-dice queue or the dev overrides setting from leaking into parallel tests
- 1868ae81e5686bc29773d33e72e2db20f70033e9 — Fix server startup refused by the character clip providers
- 43a53447751471f7d58e23ae8c2239bb8440467b — Fix the server deadlock at fight start that froze the TV and dev tools
- 2ed94f3d9bc816ccab84d230ecb61362caf7c338 — CR 2-5 SRD foes, a dedicated Action Surge action and explicit group initiative (MECH-02..05)
- f2af44f7e4fc9334ff21d7ee344c7d611fa4d390 — Continuation notes for the 2026-10-18 battle play-test session

## 2026-10-18T06:00:00-04:00 to 2026-10-18T12:00:00-04:00

Range: 0aeaced73fcc8d6bff612e4e917566474b4fb5eb..12a32d3a841a1bd66547fa6ca0e826fc874c9038

- 6017891eb4eb8b271d77fb021aecd3ff1a241a70 — Give people in created places SRD stat blocks so they can be fought (B-01, part 1)
- d8e58fe1205cf0c738a91057edd74c2b5357cf0f — Generate requested World Labs worlds in play and judge each line where it was said (W4)
- ea8cfe8735705baafc778789b8556fd8ddb1ebed — Report combat presentation through the DISPLAY timing log (TIME-03)
- 8f78b21bde66d1aa28f4efca744c56b9426d12ef — Give the blow that ends a fight its kill shot (KS-02)
- 3b3977570bdf5746c8c4d2b687ec0c6e9058724c — Word a missed attack like every other attack row (LOG-05)
- 3d27397602b090d0e84ea17928b6dcc2998a66df — Make the browser test target compile again (TEST-02)
- 99b07fab9b3adfb9806a05ab0495c7c9fe1a59d4 — Commit and recover fights with people from created places, and refuse unstartable attacks out loud (B-01)
- abd23dbcbe78bb90b66fb64cf58bbf54a64f97c5 — Repair four long-failing living-scenes test fixtures (TEST-01, part 1)
- c0b17a882a32f0e476750f3873639bb3386a4897 — Move fights out of small rooms into a large space, and build a world only for that space (ARENA-01)
- 67027770802824224cab2fd6b79000568ba491d3 — Keep a spilled fight's fighters and name its new place (B-16, B-17)
- d230fda6213cfa461353486955fd6464ae2c4175 — Keep retrying a place's room photo, keep the rejects, and prepare a fight's destination early (ARENA-02, ARENA-03)
- 361dba34cbfdbd53cd6846268165c543a7da8228 — Repair the last eleven living-scenes plate fixtures (TEST-01, part 2)
- 95cd03b564928c72797f98f5bcf60059ab328c1b — Never address someone who left, move the party when a hero leaves, and never drop a line (NAV-03)
- 7cdcd3132eddaef9fd47bbdf7e918e06f3f67f95 — Record what a fight did to the room and its witnesses (SOC-05, SCN-07, SCN-08, part 1)
- 8994058da9e5fa93f2f17415c21fd3e25e089655 — Title the battlefield from the server and hold a figure's picture while its new one loads (B-16)
- d149ad44fa7ce12861e265dd79973e845f454e82 — Restore the pack's enemy stats in legacy fights and bring stale journey tests up to date (TEST-04)
- eed43437cd07f787cf0c7275209b189314b4d83b — Give legacy enemy turns the pack's own creature, and repair five stale journey and script tests (TEST-04, TEST-05)
- 8af3f3985e988e6b933b168a9190eb7c8323e4ba — Send the dev CLI's --knockout to the server (CLI-08)
- ab4f1b15d708a635d87bccfd9a9df3a97f56a5ee — Pass a good empty street photo and ask for empty, period-correct places (JUDGE-01)
- 7096f1137ed5d896fea4a6a91c81430f5027aec8 — Play out a fight's aftermath: the room, the body search and the witnesses (SOC-05, SCN-07, SCN-08, part 2)
- 3a232ff36e77344d945c346fc4a7d67893bfed78 — Level-5 Fighters: Extra Attack, Action Surge and the Champion, from SRD 5.2.1
- 12a32d3a841a1bd66547fa6ca0e826fc874c9038 — Research video-model character clips at the battle camera's home angle

## 2026-10-18T00:00:00-04:00 to 2026-10-18T06:00:00-04:00

Range: 8f6b896fdfc8f230a4727836431ca92516f4b725..0aeaced73fcc8d6bff612e4e917566474b4fb5eb

- 910bd37c2cb5a1d5d1dec37b700f48aa9a76a30f — Add a native World Labs Marble client for splat worlds (W1)
- 94af3e5b35c83b77f29d36bb90f7a3f44f45ed3a — Make the flat battlefield read as the photographed place on the TV (B-04, B-05, P6-68)
- 09abae5af5065dd9272dba2939bb3ec7ded760ad — Add kill-shot videos: the clip spec, engine, view field and TV player (K1)
- 63e561b6cdcb610184e5840cedb82566affd2e51 — Seat the battle die on the side away from the fighters
- 7b906ed90fe29a536dff4f63530078640929fd11 — Tell a fight's start before anyone acts and its end one line at a time (B-02, B-03, P6-66, P6-72, P6-73)
- 929b0791f9fcd548076f36a40de2e11766b42bcf — Generate, store and serve World Labs splat worlds through the resource hub (W2)
- ce18b9ff2c1751558dca61015ac7a19c3850d442 — Dress every hero on the battlefield in their own picture (B-08)
- 21a0e267c08e88b93c22e6519477511eb61f1e8a — Keep the battle readable while the camera moves (B-13, B-14)
- 516dc912a16fd7b616045f1db0bfd4dca1708712 — Request a kill-shot video after every committed killing blow (K2)
- 53ff8a40a451f9e6cc5b81bd11f006400a2cc0ea — Load World Labs 3DGS levels into live fights (W3)
- d6e71a8239973f39ecb1c519a6b2f4f766a43ebe — Stop posting turn ends and the story opener as table rows (B-09)
- 02eb52a48fb0255488c75f9dcdcb1f0cc1ec0865 — Let the dev CLI choose the knock-out option on an attack (CLI-07)
- 84f22c6b7df1eb742046f8179439e81cd613713d — Ask the photo check outright whether an empty room has anyone in it (B-12)
- 0aeaced73fcc8d6bff612e4e917566474b4fb5eb — Never let a battle beat outrun the figure walking it (B-06), and keep the finishing blow whole

## 2026-10-17T18:00:00-04:00 to 2026-10-18T00:00:00-04:00

Range: 9ae91811319fd746a2205538846bc7507e3306cf..8f6b896fdfc8f230a4727836431ca92516f4b725

- 53e59dfda5f549f5ca147d1dc272fa416cc1abd8 — Turn an accepted merchant quote into a purchase request (lane L24, P6-94)
- f9eb26845ae3d5c435a5e649d1ee16a2357a36a7 — Serve .ply and .sog splat worlds and key world requests through the hub (lane M6)
- 0c8b483c59baf6c8b4e4de750eee3cb490ed5c5f — Show every roll as a die on the TV, and let the party leave through real exits
- e33455161b27be60ff785d3fb6ba22e178a3adb9 — Phone dialogue: keep refused drafts, Enter sends, portraits by actor id (lane M2)
- b0a9c2fbba7ade6f622d5f860aee7f66e3f76aea — Name the acting hero in investigation narration (lane L25, P6-90)
- 9a8062623263be8ae856ed0eadc7c4c5d31570aa — Repair the imagery prompt tests and restore the hero scale rule (lanes L06, L28)
- 2a815a0390f388b89b2d2c7e01fa29ee3a1702bd — Show a scene's place line only when it differs from the title (P6-108)
- 981724209e16da294919d22167b347c38273156e — Align the NPC dossier tests with Jev's question reading (lane L05)
- d29863451acd00efabdf950ce5686977f59f5467 — Knock-out choice, declared target first, provoke warnings in combat (lane M1)
- dd41448e6cff361330ca4181de19bb5d896005d7 — Accepted quotes buy, services in words, speech with an act reaches the NPC (lane L29)
- 71237c8feaebc31fa05df6a4af9c5d122f5802e5 — Judge a handover as give, never quote the player's words in narration (lane L30)
- 45983523f82a0be6e6e02b100a0a87ab57b2a2de — Backlog: rebuild 8-9 play-test findings and landed fixes
- a3453a08719b52ec07c5c089ed3bcd14b068d5f4 — Let NPCs decide what is theirs to decide (lane L31, P6-103)
- 8309f43da8ddf39642e33b7fab392942575ed588 — Keep plate identities whole and the cast in period clothing (lane L32, P6-110)
- 4cee8946a01fbd902a5cd0b938dd182235cdc744 — Answer a pending reaction from the dev CLI (lane L34, CLI-06)
- b5d7ce2a9ac1794f567ee3b21af2181d6613ba4a — Drop the battlefield at once when a fight ends; no stale scene pictures (lane L35)
- d2abdee31f6203dec0ceac6168553df0676d7b39 — Route attempts to the person spoken to, not to a search (lane L33)
- fdf377fc36fd3eb957a670a2fa4ae4fbbc574021 — Let an offered action carry four input groups on the phone (P6-141)
- 591e25b01158c5f1f95e44c0b0d602dfddde70cd — Combat rows name opportunity attacks and critical hits (lane L36)
- 5789eacf8144d6f2106707555906e7abf936163c — Allow the closed service-choice labels in the phrase-table guard
- d444400eb87d5a30b9934c62ec60339bd54933f2 — Let a fight action carry four choices on the server (P6-146)
- 0fde4c705e14c614a2f5fb8ff6ed9881b0a90252 — Keep a strike on a person an action; bounds and a reply for trades and services (lane L38)
- 6aaf613cd4101529988f5b1de05bc35210685a28 — Repair the adventure suite: scene roles, custody fixtures, unrepeated endings (lanes L26, L27, L37)
- bcc12759e7357c20dd08af4ca032322dae48ec17 — Name coins and the seller in trade lines; capitalise NPC sentences (lane L39)
- d052b5b42d771e7f7a58f757000a39b4532e0b66 — Expire an unanswered reaction after 17 seconds (P6-80, CLI-06)
- fdcfa6e15a5bdad58d0f3279a82ab9d13c906afd — Route typed lines by Jev's explicit addressee, not the default speaker
- ffb4bd5d19e42c9efed2c2f395a5a3806f543e23 — Restart the TV timeline after a restore and keep sound attached (lane L40)
- 73b316aafea3c2d4a7fb01ea057cda39c5a9929f — Give people in created places wares and services (lane L42, P6-126)
- b3123d5b9d1d9181d4b7efbb1ee48a7a7eef42d5 — Clear the TV's line cache when a restore arrives (lane L44, P6-109)
- 8ff0597f78542b68af5c99eec6b8b2c0fbd464d0 — Close a fight with one short, current account at the table (lanes L41, L43)
- fd99faf6d48a2660c5dac4f7e1204a1915b87c99 — Check a merchant's price before the reply is spoken (lane L45, P6-97b)
- 201fc51f0dd4709dd2a478c18687022a0284c108 — Honour try-on consent; third-person self acts; people by role (lane L46)
- 38b9e678deec0b3e2828cee33e5ba18096a03fd4 — Readable condition badges; hide the DM caption while a die shows (lane L47)
- e4c425172ea44cafc21c311f27adb682f837fad0 — Phone: keep the responding NPC on the chip; name the attack target (lane L48)
- 6d7ba5fbdc7250dd6db5a3a85feceb9ce697281e — Third-person ownership and visibility lines when examining things (P6-167)
- 644932548e2d1ce5801c7d15e0274e2f6fe415e1 — Show the TV's pictures as photographs: painting effects start off (ART-01)
- 51f51c0d5093acb191c82a99326d82147a312bbe — Replay a created place from its own record so a purchase there keeps the game alive (P6-169)
- abf2cfcf36bced7521c791c2e8e830acafc87655 — Show the TV one reconnect notice, not two (P6-173)
- 91d70affd19447950525d4cb18f5edb0a8ae3350 — Travel the country from created places, look around without rolls, and answer pleas and paid services
- 26c98b29770808be70802251b15fa3211f815fdd — Keep every picture a photograph: no other medium named, one frame, and a photo check before a plate is kept (ART-01)
- 5fd09ef4d499fd5e1ba8c47cbcdb9db8aa5a8433 — Keep the last plate on the TV while the next one renders (P6-181)
- 903e2c6c90eb8865d707eba460cb58de1218821b — Keep a retried picture whose only defect is lettering (P6-183)
- 02409626512bcf0d8a6cdaf40de0795879d4bc37 — Stage a plate when a reference is too big, and keep modern places out of a pre-industrial town (P6-184)
- abc42a238dc60c535f84f58a35279d198444cc77 — Let merchants of created places make offers that commit (P6-179)
- 5319a847f6899ff10668f50e5d3e8ad31fdcb3f4 — Seat the battle die beside the fight at 80% of its size
- 8f6b896fdfc8f230a4727836431ca92516f4b725 — Leave out the look-around offer when nothing is left to look at (B-11)

## 2026-10-17T12:00:00-04:00 to 2026-10-17T18:00:00-04:00

Range: 9f98619a3659dff3036e54ec9c0131bdb2186ce5..9ae91811319fd746a2205538846bc7507e3306cf

- 60fcb9bd372fe54a131541a5ef18567a613b6944 — Changelog blocks for 2026-10-16/17 and backlog statuses for landed fixes
- 17482111a458c34f8d20e7f4da76b66ae8198050 — Send each distinct FLUX Kontext reference once
- dcc6040d18ce97c9292358ba77e58c8212cdb72a — Capitalise sentence starts in cleaned lines, harden speech uploads, put lore NPCs establish into story memory
- 341221589f401844ac578e4ee5fbf60471abb6f6 — Show what is inside the starting pack on the character sheet
- 78acd2c01f5176fe2da2af35fe7041e792e4fb5d — Make the asset store's directory durability work on Windows
- 8abaadb9172023df3b5014b83005882ab325f026 — Clippy-clean the df-narrative scene entry test helper (lane L20)
- 137a983ae16a7de45f9ad188b481d444147fb597 — Merchant haggling and services, try-on consent, noticed thefts, sharper approach judgements
- 5aa15c0e03d131bbca20f034626674305e05ab42 — Clippy-clean df-commerce, df-intent and df-observe (lane L21)
- 3c97bf21ae1824e55fb79dc632a6680a0859d166 — Bound speech refusal drains and send STT keyterms (lane M5)
- ab1865efa900f468320df3a198499ec69c70e9d0 — Narrate investigation in the third person (lane L23, P6-90)
- 9ae91811319fd746a2205538846bc7507e3306cf — Judge dev lore additions like NPC replies; fix the layout round-trip test (lane L08)

## 2026-10-17T12:00:00-04:00 to 2026-10-17T15:46:31-04:00

Range: a221b240c0102a1e3375c7ca54b69a3378e63e68..9f98619a3659dff3036e54ec9c0131bdb2186ce5

- 99d55fc5ad04e5ef85839d7aa417995f9d5af54a — Show scene photographs on the TV exactly as the camera made them
- a2849e109e33f085fb28961a0b0f681374a90264 — Keep the colour grade and screen-space dust the owner likes on scene photographs
- 3f509f3a122cf2cef13c6b7d2135e85655b99568 — Make every image with FLUX and stop editing a blank carrier
- 7fd4398b9f61ae94d97c13f0c2d9b0fcfa998b06 — Format image_edit
- 54837cea574a8535ac47d70a5894887976d43181 — Add the hosted SAM 3.1 segmentation adapter and the plate vision judge
- aca6088e4e5e7ab7c18769984cf714964372d7cb — Bring back every TV screen effect, on by default, with a dev fx toggle each
- 369a81205535f44a538c205eb78dda6de5b17c91 — Add the SAM 3.1 plate segments module and its hub kinds
- 47cc90b8b2a1fc936ab23062f3636654322cbdd0 — Mark the backlog rows today's commits completed and add the play session r6 findings
- 0be6eaf94a0273c669d36826b66faf026ba0d1f3 — Print the full run id on the MEMORY startup line
- d375ab8be83a25b4ebcd3d3b585170761d5d21e8 — Keep the merchant's stock and prices when a question is reselected
- 508ff9cf6adba289e71b3b27fbf75c264728126c — Give investigation narration the same 8 s deadline as bargaining
- 12c591198d87febd53ad775e2dc10961f75f15d3 — Backlog the r6 play-test findings P6-20 to P6-50
- 676ac570233c1779bf6ef51f2c5ca26a4a4c9042 — Let heroes handle a present merchant's stock, and read smell as a sense
- aac8ee2b97ce7f24a7bb1d46e8d6b0942ee65271 — Let the dev CLI take back a seat a phone joined, and say why a join is refused
- 18b16b191aa65a7383dffae193a99d75e72ca725 — Request health faces only when a character reaches that tier
- 61f35a56777d7c0bacc1b5a46163af49e6beafd3 — Show speakers' real photos and the room's own picture on TV and phone
- 7c6f4e8432b297affc05de8641dec83fe363ebe7 — Show the hero's line and the roll for scene interactions, and answer gifts from the recipient
- d1896248c11e87c990e0ae23936d8f47aeaf2567 — Clear a refused phone join so the hero can still be taken back
- a2fa1b2728d442790893765e143b3b809e6d06d5 — Never record the seller as the buyer of their own stock
- 05412ca2f01e0421373b95064ceba2fe00df892d — Ask freeform narration for no hidden reasoning, and log why a text call broke its contract
- 9214d73f5cfe32d18a9e45e157a8d1f3ba159e91 — Accept an action answer that changes no state, and clear the composer
- f5b1dea61b6a1f230fa7ae3b3100e3e93ea3111a — Route a hand-over of a kit item to the freeform path, and never refuse an interaction silently
- bf743f1dd270c4f471ed60e62f4d6c9d039435b1 — Name each FLUX plate reference first and compose story beats afresh
- 9ec40ccb6f1ec91868985737a43a2f03ab7599a6 — Tell the approach judge what a bribe is
- e1f924e71753720eecc93c9203331a89bad61551 — Keep the narrator from speaking for another player hero
- 864f289b6af08b5271e3d5441bf4b14c2f9e880c — Research: capturing a player's face for the hero portrait and plate identity
- e38e40ce44714b8ab85b6a2f211fbb0870187242 — Let Jev see the hero's own facts to spot a lie, and show social rolls at the table
- 0aca24302a912276d6ee08c715206eb3dce307cb — Give SRD packs their contents and let heroes use what is in them
- 2ac10c67a8ff7b536329f328abcaa84f3d06e900 — Backlog the rebuild 1-3 retests and findings P6-51 to P6-74, CLI-03, DICE-01, TIME-01 to TIME-05
- a280cccb8c12e84862902af944f2d35465f52483 — Draw the battle with the place's own picture and each fighter's live image
- 966e6b33804bdd438cd42b6b6196a3d05e98b132 — Keep narration in the place the scene is actually in
- 9f98619a3659dff3036e54ec9c0131bdb2186ce5 — Dev CLI: control NPCs and force dice faces

## 2026-10-17T06:00:00-04:00 to 2026-10-17T12:00:00-04:00

Range: f81490e699a4abb0065dafa4c5c1114cebdd4df7..a221b240c0102a1e3375c7ca54b69a3378e63e68

- 4b291d437d6609a6dee53f64964ffc184a1b7064 — Add interaction-probe round 3 findings to the playtest backlog
- 263f6d26880f59c9d830a014966170214f967b4c — Close three NPC-reply leaks found by security review of aaa6a17f
- d1249ac07336275c2c36f1ccbb75202fc0983146 — Let the merchant quote every item and service, read without taking, and fix template grammar
- fb6bfd93bc17194516bd824d21ac1c50216cb34c — Let heroes start a real fight with any shop NPC who has a stat block
- 560b4afd55a014a9cf6e21bd608ea61b08146e90 — Restore doors and fix freeform misreads, refusals and thin answers
- 32bcad49926baf5be2bd367a02a036f1750929c7 — Say when an Insight read fails, and keep throwing out of give
- 69f6f60d373cccfa15dec09802629ed2b9727156 — Record the 2026-10-17 workstreams, owner decisions and open findings in the backlog
- 0dbae2c9434c24d0ab0f63d7df8167d040c20463 — Show lore, social state, fights, scene changes, the economy, audit and Jev decisions in the dev CLI
- 00e276d69306f87807b4795d73103eb8f5010eee — Mark the dev CLI commit and the bulk-ask LLM decision in the backlog
- 97aed77d4852960d0edbd4323dfa74846b6bb98b — Add the fal video-loop provider research
- cd51c9e8c8e3909b92a645393b47a8490193382a — Add the story-memory vector search research and correct the pgvector backlog row
- 7ffef027f4968a12d2884f99a97838c107312c24 — Add a pinned pgvector 0.8.7 build for the bundled Windows PostgreSQL
- 00d99915bc22b6d3796d24707f4183d2efaba83a — Add the World Labs Marble splat-world research
- 56ff77e6c7387ec13549bd89c29f1bde5728101a — Record the no-spend-caps decision in the backlog
- 57fa45300c292377fc89168299d8ba3efcdfea15 — Add the voice-input end-to-end findings to the backlog
- 40b0fac20856fec41a26d41aff29d95088f9e1a0 — Add measured Kling, PixVerse and Wan landing-loop results to the video research
- f29528c438a63be2f2160297efb96db00cb0713a — Add the hosted SAM 3 / 3.1 segmentation research
- 82dc403b2c4970b8b7d51461893e97742eb599f7 — Load World Labs Marble PLY splats and derive a walkable grid from their collider
- c2b403efe692a2839c50473cfcbd877d78b3bcbb — Let Jev and the model decide line routing and trade meaning, with no keyword tables
- 3aaebc9816181bddef2da07edc1f0ca3569c24c5 — Release the phone microphone after every recording
- 4684b8f63296a718a6b554aabe33e80a1d12afd7 — Correct the SAM RLE start indexing to 1-based in the research note
- 613839eb98ca3faa76840656a4088daf82b7d021 — Make every depiction photographic through one art contract and one resource hub
- 77e9a08a717892907e8920588ddb90fece13020a — Give every place its own music, chosen from content or Jev and generated on demand
- 0885e9f84a155d82a2900acd03a3ccd4080453c7 — Move video, voice, text and speech-to-text onto the generation hub
- 48a7439396a5a2d2feb4985577269517a93a9ff9 — Give the DM a story memory in Postgres with OpenAI embeddings and pgvector
- 76d68a627f5cebd3f0c158ef3f99bd661e54d6ed — Wire the art hub, place music, hub media and story memory into the server and protocol
- 09c911b495e28fdba9d37698409c8b9bd5f13ca2 — Let Jev decide NPC conversation meaning, with no keyword tables
- 8704b77220e71c11a0604b2aa10d0e59dbecbbd3 — Show every view on the TV whatever its base scene art, and keep the stream on a draw failure
- c4dd06f6020970f91b1c536153f093f2035de3e2 — Give the landing one generic photographic plate and keep its loop across runs
- 090b892dca4ba0fe9df0c1ad7e4c340b3ada72f8 — Key story memory by the game's database, not a placeholder run id
- 3457fad0c463ce510ae0ccef4192858495a6395e — Match the scene video prompt test to the current film look wording
- 8ed8683d9542955e112a5eec79354b02eb2f6764 — Log the message and location of a browser client panic
- 85d0f5e1f9829616fb2892d4afb54b558ee47ac8 — Ask for rooms as candid location photographs, not a film set or an architectural shot
- 4ba6c3bd7bc97ec2c982044f68be8488479eb3a4 — Shoot every image like a live-action fantasy TV drama set in a lived-in D&D world
- f317bc1157b204cc6eeed119013517ea45469454 — Add dev art: list generated depictions and clear or regenerate a room or cast photo
- a211f5668447dea872292db368ca62380d4bda25 — Stop the TV client aborting on SVG elements while it walks the view
- a11d4a3dbcf0bdfa921dfa9c0182328502273cf5 — Format the scene-art status calls
- 786aa399805e48946f9018870e33ec7c40d844b7 — Format live_screens and live_stage
- a221b240c0102a1e3375c7ca54b69a3378e63e68 — Keep the place photograph sharp on the TV instead of blurring it into a painting

## 2026-10-17T00:00:00-04:00 to 2026-10-17T06:00:00-04:00

Range: 8282d33413d2dfc49a9164a8f6e3bd11ad6b1e47..f81490e699a4abb0065dafa4c5c1114cebdd4df7

- 0d0f645c9c25052d44d4637e33b3c143587d4c61 — Add merchant buyback, lost-send and phone findings to the playtest backlog
- 04216a2e4149ced58bf16e2f39302d72d1151e36 — Correct the phone reconnect finding and add sold-out merchant findings to the backlog
- debf79bb2f427e57b991eae5787fa2b462aaa437 — Add party-note and give findings to the playtest backlog
- 73f7b6072402a0d917e2215d9c7f7a6b924003db — Add quote-mark, holder and whisper-label findings to the playtest backlog
- 48564b6165e879dcc63af75e6c2531d9d5b7ef87 — Add quotation-mark and not-for-sale findings to the playtest backlog
- bbf64b1f768bfdcd2643c6bfe134884846ba046a — Reconnect phones on return, keep their place, and fix the feed greeting and hero-card text
- 4f3c9c540046d7549809ae9c86d79962e4647cbf — Make threats and other wrongs stay with the NPC toward that hero
- 168c9b2d3171ffee75e48417be8637150d5af22f — Show party notes on every phone as soon as they are written
- 695aa060df54568e138047d0f7a39c2cca3828a4 — Keep the player's quotation marks when a line is tidied
- 32f58390d1d3f1e80c863af20d692d0edc1ed073 — Quote in-terms buybacks, roll for discounts and keep listed quotes open
- e36174d7f8f9248f9a75c3f9a21c1b49247808cc — Start the hero line's tidy-up while the line is routed
- f953b05a3a170c3fd08cfcb7fed618c666cba94e — Show table notices as the narrator's, not the NPC in focus
- 4cf5e66010b9432f4055393f2c5267376c45d512 — Add interaction-probe round 1 findings to the playtest backlog
- eda1bc3cca8aa72db0ff1e09c76bdb64c97a4cbd — Add interaction-probe round 2 findings to the playtest backlog
- 3710933109ff4b1f236b43d429bb53ada968116a — Let a hero use Help to give an ally advantage on an attack
- 8f8b451d7f8353f333083937927406aa31f1b52b — Restore the gameplay view delivery test build
- e1a8e3b79cdf5850706491218b82c5960a49b833 — Stock Marek's shop and make theft a caught-or-clean Sleight of Hand check
- 969290e79b9e1ae429afb3896150cb2c55638212 — Adjudicate open-ended acts: senses, handling things, performing, contact and moving
- aaa6a17fb219757b43b799e4acfc45e5882d8c30 — Let NPCs establish lasting local canon and roll Deception against Insight
- f81490e699a4abb0065dafa4c5c1114cebdd4df7 — Move coin and goods whenever the story does: gifts, pickpockets, services, coercion

## 2026-10-16T19:59:24-04:00 to 2026-10-17T00:00:00-04:00

Range: 8c5f7d8145c48a32885800e56b345a06f7f97ada..8282d33413d2dfc49a9164a8f6e3bd11ad6b1e47

- 593c7e0071a206bbd47e8f22fb4343fd59573b72 — Record merchant limit-test fix work block
- 4375a3ad79606d15880e02f578fad708f388529c — Let Jev judge merchant trade lines and give Marek usable price terms
- 4e84aa86dec157880618228bb17251b117d13650 — Let Jev read NPC questions, topics and private asks
- 747e841c127917db1d50d3d6114db6b1d4e1a3ae — Let Jev decide scene interactions, handoffs and question form
- fe771e0588c6aeb669195b1ac9c1ac12ab3e3922 — Pass the hero's stated buyback price to the merchant
- b50a4f2023a575ca98d1877cf1ecb66aaec5100e — Record merchant and multiplayer playtest backlog
- 1e00f096c5faf2f926e578bc2e98e4e42c86c75f — Retire typing bubbles when their scene line is dropped
- a3a047e9a59d1b9c4e5a49dba6398f790deb7a9c — Make hero line cleanup reach the model and keep players' casing
- 05ce81173122aab3b64bc1a3688f04b37293b813 — Add notebook findings to the playtest backlog
- da72ae57410c7799ad1ba9536c9b5b84e94933b0 — Add hero-directed action failure to the playtest backlog
- 00aea669cf7241948f31d48557560a0f3370b596 — Add party roster gap to the playtest backlog
- 0bb844477099f8d392d7a490d07b0e8f57b5c4fa — Keep hand-overs to party heroes out of merchant trade and name bought items
- 7990780618e0a51b0a1b354178c7425e4ccb734b — Let merchant quote acceptance carry its four choices
- 8a21a3298173e97934c8d26b7ef42cbfc0cb5f42 — Show every player's lines on every phone
- 76788964b273d0003fdab86d4d1a4da54dac85e2 — Resolve hesitant Influence attempts and let refusing NPCs answer in character
- 962d296c7b4664aaf79b6e45358e72ac8fb173ab — Let party heroes be the addressee of a line
- d41be284f20f1d41ebad43b0ed33f414ee8ac6bd — Edit scene plates from the fresh render so they stay photographic
- e70fe8a3d655002903c5f4344402ff3d3048c49a — Add lasting-consequence and regression findings to the playtest backlog
- cf08c614f090e6222be05f3554ea64a773091e22 — Add private aside and resend findings to the playtest backlog
- 9af6258255bc67d6d5424c2d401b44568b090f81 — Route lines to fellow heroes and write party notes reliably
- ff460540ccc81aee2e0647c2a1769ee8144b563e — Keep private asides off the shared table
- 8282d33413d2dfc49a9164a8f6e3bd11ad6b1e47 — Let unanswered NPC questions reach the model instead of a stock non-answer

## 2026-10-16T18:11:31-04:00 to 2026-10-16T19:59:24-04:00

Range: de410db1c92735315682fa0cc1420bf10d2357c2..8c5f7d8145c48a32885800e56b345a06f7f97ada

- 49b6c3eb2282688870f39ad478e72fb7e6442001 — Record Sigrun merchant assessment work block
- ad5fee7092c33018ac678fb80b15fd462b9e24de — Accept dialogue replies answered at a newer revision
- 00d33cb5ddfc91a7485711ec8d7247832bfbf840 — Keep pending captions on the hero's line and clear them once answered
- d1cb7ef7473e54efa4b4e0bb3ea7c631a12fe82f — Name the merchant in committed quote rows
- 1b804a559440e340e4712d885a53b03e4f6e5689 — Add dev ledger and checkpoint reads for phone-owned heroes
- 9b37a43ff235029b0f7c1b04745c0c9e06b5d684 — Let Jev decide intent, addressee and subject before keyword rules
- 8c5f7d8145c48a32885800e56b345a06f7f97ada — Trust Jev's skill and absent target in investigation

Fresh merchant run FURABO (build merchant-limits-49b6c3eb) with display and two
phones. Server bounds held for every limit case (floor, buyback ceiling, sold
out, selling another hero's item, rule-override injection); the purchase moved
exactly 200 CP once. Defects found live: phone rejected committed trade replies
and glued drafts, stale captions, the quote row named the internal id, Marek
never countered or used a stated price, and no CLI read of phone-owned heroes.
The fixes above were verified on a clean HEAD overlay (focused tests, wasm32 and
binary checks; the 28 remaining failures in those filters also fail at HEAD).
Not yet live-retested. The machine rebooted at 19:45; work resumed. In progress,
uncommitted: Jev trade intent (merchant_bargaining/dialogue/actor) and NPC reply
comprehension (npc_*). HELP_ATTACK has rules but no df-tools wiring.

## 2026-10-16T18:03:02-04:00 to 2026-10-16T18:11:31-04:00

Range: c0a18abb0cbad37a084e2e5996d115cc686f65d8..de410db1c92735315682fa0cc1420bf10d2357c2

- 30f249a91f3a23258ae061df5d07e9267acfeedf — Close merchant playtest work block at handoff
- de410db1c92735315682fa0cc1420bf10d2357c2 — Record Sigrun haggle purchase and checkpoint resume constraint

User resumed playtesting. Rebuilt 30f249a9, preserved ZOGAMU after a build-pin
resume refusal, and started ZAVAFO. Sigrun haggled at 150 and 180 CP; Marek held
200 CP. Her purchase committed once at 1:8; phone coin and permanent inventory
were visually verified. The current server remains running. No game source changed.

## 2026-10-16T17:02:55-04:00 to 2026-10-16T18:03:02-04:00

Range: ee72773235293ce1e0a6fb6d7f204f7dce6ed609..c0a18abb0cbad37a084e2e5996d115cc686f65d8

- 27d00d53d630ebae49f1e0572aa88e0e03265090 — Record six-hour shop and roleplay integration block
- a85860e23aadf457f79807e48728787eb0c33bc3 — Keep quickstart portrait metadata out of build validation
- 31858d928016bccd807e20fe3c3568a3d4699c5f — Use decodable images in goods focus fixture
- 5fa768c5f87be6935110a6025240490e82d5e5ea — Narrow dev seat credential helper visibility
- 42308e1d5563c9f4582bd16ebd97bddfabe88abb — Fix lobby caption lane overlap
- 25ddec74e67c5df2f92e88d7e16c8378d60437fa — Expose owned items in dev view diagnostics
- 19a03ceed360addaf5d8661c52719499c6825b01 — Journal merchant quote declines and withdrawals
- f8479a9dc69ff96083b6d31c962a0e25326fde2e — Expose committed merchant item history
- 7074f92b5d645399790734ecf692903d9a544ea3 — Wire merchant quote closure and buyback context
- 3fdc7a15470c7064d6387afccf8f1550aabb629e — Fix merchant bargaining caller types
- c212971455d04ec8fdca1574f10c3df9c054d7f5 — Keep pending scene replies visually current
- 4d7898224dff7312470fcc779fb2f146772a6bde — Carry exact authored scene variants into plates
- eb8eaf3fcfc3442bc9d5c1b48035e2cb5fd82a3b — Bind authored plates to canonical identities
- 2929489337e5ff96ac135bda7d9dd8ec037069b2 — Keep prior reply fixture available for assertions
- bda809f0f67023002f00816c06f1e2e471ccb0ba — Fix canonical reference consumer compile errors
- fe2a9042469305df20f7b89d1d2e9b78c20fdd0d — Expose plate lookup error to scene owner
- 2ed3411dbf4ebcf4eb184c16b5a7a9c0f9833c87 — Fix natural merchant quote parsing
- 0b13111efe4e62654522a3581dd750377e85d77b — Keep merchant quotes usable after dialogue log eviction
- 23900eb32ef469e161219b963deb1cfbce4bb4a1 — Model same-scene narration in reply regression
- f6cfefb72936e227554a6c277d8d2a2664eebbd2 — Keep source identity in goods projection fixture
- d5b679c2254db897444db8de8939978fc76804b5 — Return a refusal when giving unheld property
- fc356d89eca8964069464e76e7da451090addfe4 — Use entry API for hand card reconciliation
- 821dd030251f85f453fbabdfde8ad773815d1da5 — Use matching bounds in natural price test
- 563f848d8b096dfcfe6327dcccf16f5e9d8b1bfe — Assert refused item transfers keep custody unchanged
- ec521a83cb731db8d096d5df62d0f3cafaf12520 — Share NPC completion and protect merchant trade replies
- 4c4717b227e2eacefa2808b4ef2de6c7995b45d8 — Raise lobby captions above party status
- ac27b8b7cb62a96ffe35dea32d93d9c299a773c2 — Hide stale scene captions while replies are pending
- 7d534faa5c9f26c6324c5bf3542f991b6c5023d9 — Remove redundant merchant status clone
- 87d7b1b5c73190e4efbeb7eabd8e7d7f7731d674 — Preserve existing splat stream formatting cleanup
- c0a18abb0cbad37a084e2e5996d115cc686f65d8 — Document merchant playtest launch flags and continuation state

Session stopped at the user's request. Last running build was commerce-memory-v5
at 563f848d; default quickstart and natural purchase passed, but buyback dialogue
failed. Later shared completion/fallback and pending-caption repairs are committed;
final runtime acceptance remains pending. The saved ZOGAMU database was shut down
cleanly. See development/merchant-playtest-handoff.md for commands and evidence.

## 2026-10-16T11:02:55-04:00 to 2026-10-16T17:02:55-04:00

Range: 8b59f6013f446c368f87e74c85e562cc924fb1c7..ee72773235293ce1e0a6fb6d7f204f7dce6ed609

- 4b6028822e59ff2424799c28e7bc826d0ea35084 — Record NPC investigation playtest work block
- 29efb9622b982ce59e0c9fdf6c5a4601c9d25311 — Add deterministic merchant shop scene quickstart
- 6fde73acfa3560cd91abd6c125df7d52b51d533d — Record roleplay intent routing failures and merchant acceptance cases
- 505f1647d7d30b2075ad5fb573e2982bc054c7bb — Route merchant shop role vocatives
- f1c3c872716ac68d4f5ef1905f603b065a9ad29c — Persist purchased scene stock ownership
- bbe4436251087597b5f0716f70608718ccbd8033 — Transfer purchased stock ownership to buyer
- 6554880d970d895fbdbb083d1ed839ebd7a241e4 — Register merchant shop background cast
- a2c660f18845dfb13c434b70715ef750a73cfd08 — Route explicit roleplay actions through native rules
- 5d9c10a9304a2d3d819176e4ed6f30327ce0ed41 — Add authored Courier scene combat binding
- b909edd61edf03c94d9f67c3c07d7c2d94196f7f — Make Courier scene assault use tactical identity
- f2d8d6e5f100cea5a63f3cef512f10beae0166e4 — Harden roleplay target routing and action audit
- f6c4892825ba85a833d0c37828b8438b62a483c2 — Use scene assault policy for Courier enemy turns
- 58d335e2e7191f22476b97476c396a1819c945b7 — Keep scene assaults out of delivery rewards
- 52b421893cda1afc835e8f82cf00ae5270a59be4 — Admit photographic merchant shop cast
- 99a6a8d475b0e121c03e10f123f01674c0229d06 — Make typed scene interactions report truthful outcomes
- 2435ceb576e8b8910eaa197fc70aedabbf554424 — Keep quiet shop phases free of antagonists
- fdbeaf44ff6c427caf921f017dbbd242c1a3b7c4 — Widen scene framing and ground narrator dressing
- 8d3e881138fef4c8701a510b6e9649392f3e51fb — Ground opening narration and retain dialogue focus
- 809a8271c6bc833c16590583adf892e24402c3eb — Ground complete public scene facts and separate actor anchors
- 9e216853a4b123e0de5adafb1749e248b604bf90 — Bound public scene dressing and focused framing
- 16223705665be8419136c7989269dd214c3fc4dc — Align shop model with quiet cast
- 3d3b1f2aa7ca49bd0c1814bb8a7b91596cf33289 — Reconcile scene presence validation during integration
- 7538eb2e3451fd4f5ae28d9cf1f69c8f48047120 — Keep narrator facts public and preserve hero staging
- b100454a6dee8730388d7dc63051a1c299755a44 — Format scene dressing coverage assertion
- 1017aa89923fdba9bf708df7046403bc76b961a0 — Document focused opening scene selection contract
- a5fc3f44b57a961eee9ad13f675bbfd5b85a3ae6 — Scope threat continuity by scene presence
- 39a8d10d4cae78642bbecb81d0b5bc7503cdeefd — Add subtle scene plate loading status
- c561c49b10f1928c736cab03bc2f537d77c4b5dd — Show scene plate work while provider renders
- 8a72be97f4b235573086eb68ed2369368ce273ee — Tie plate indicator to server and browser work
- 489e656ea5cb158e14fa3b3b9a9227781fa33292 — Make plate loading timing edge triggered
- 61a32a9b7103e1e9068b538af7b251a9f5c6b112 — Replay purchased goods from canonical scene base
- 6ba9ec0f87a71cecbb64e50172cc4a0a8ce72302 — Preserve authored purchased-prefix objects
- 29275201e256f43a56b7590f373d5cfe672f462e — Complete native plate status projection and test-only dressing export
- 06edc5b4e3195ed17474c5f9307f0f6edc8bfc95 — Add plate pending defaults to scene fixtures
- e7961db8f2b7d0b8092490abfd7be1e10aaba1fc — trace final merchant plate prompt assembly
- edf717764c9cc4df14f3e82b268dea03398f5fc0 — align image prompt budget with OpenAI edit contract
- 3ca4d100acb17b950b3f85b2a8da5cec1f96a875 — name image edit prompt limit and validate full assembly
- 8a3ddc9474c5ab61428f6d7382429d4392a1e7b6 — Make opening narration natural without an extra development cap
- 3ef4fe65c05ce22cdfafd10195ec29cc04af30a3 — Document plate pending visibility and final prompt diagnostics
- 4af9ddc234df852cfa937b93dd888c1907817828 — Align opening fallback regression with present activities
- 2fd659b8d1c03a50291de44349fe6a5fe9696a97 — Smooth opening activity joiner
- cebdd8e05d08a2b38750b6c0a374a70fcdda67f3 — use provider prompt limit in photo edit test
- 18d47180aa0fbe7a27d09c2603ea9b1391103362 — reuse assembled prompt length in imagery diagnostics
- a10387b5cfcddd46ce30d713056761416a604771 — alias provider image fixture in imagery regression
- 0f106568e4935dcebecc48c79ebbcc61fe01b74d — Allow full storyteller style and guidance
- dd6e54a154eb5d27560a122304a46dc2d9a2a162 — Cover merchant storyteller request envelopes
- 94fd67dfc10ccfc2261c52f6f26923cd163e739a — Check merchant prompts against storyteller envelope
- 17c6c9c3ef9094cb7c280c78ac95ef252b304fde — Fix storyteller envelope test imports
- 27f31b791b9020202933d329b11492e75eacc331 — focus living plate on committed npc speaker
- 0a312dfda4f674eefeb3f96beca9b4b8c73ec87f — Route omitted dev speech through action classifier
- 24ae1a458e35d6a1c32e34c6d20d446f5e41810b — bind plate camera prompt to directed npc
- 8d079a4c85a46602386495040cfa678ef3b6adf7 — preserve scene narration and present committed interaction outcomes
- 2d95c07e286ca7b39aff3d47405773b06e17cd26 — restore newer npc reply ahead of an earlier check on reconnect
- 5f282c8db7a12347bae22cbe50bfde717db6892e — load an authored freeplay cloth shop with durable native interactions
- 7d6b17ec769db328ee05a0bfeb79f305cee92fc4 — validate explicit coin trades and cover pinned store startup and gifts
- 7537b587e01ae597ae03ae8977a4f95b53e7668c — start freeplay without random-story summaries and share finite stock availability
- 888dced47f846cacd238e0caf549a232c756d561 — resolve purchased goods as owned investigation targets
- 2ebf0eaeed491b434cf3aba50701d8612eeeea41 — register the shop speaker's approved photographic asset route
- 8200adf9e7ac49b264fa023cdacb2f1c3bc605df — keep pending authored rooms free of unrelated harbor and campfire art
- 656e456056364066dbea4fbfd7407fbf158bff23 — preserve authoritative item selection through media projection and reconnect
- 25664e5d36b25c0618feec48eebbcc92290a624d — Keep action hints on player devices
- e0b71632126ed46472863e636d54157866615131 — record the freeplay entry's accepted causal source without quest progression
- ce1cc3c1497192d0cc20fb3abaf710c73b3241d1 — remove unused harbor test import after authored-room fallback repair
- 71ab1502fab1996a06a98493dcdcbd28ef5130f8 — decode rolled item inspections through the registered rules receipt
- 94f8a0835fd8c90c60eb1d9217701e03fa2e79ba — keep ordinary shop greetings out of the quest notebook
- 9ec3779e28968621fbfedccfe5dbf0508daa1d95 — Hide action hints on combat display
- e129d423f765de53aff8a90886808aa0c2dafb16 — Generate and consume scoped canonical room and character references through owned media worker
- 6d7829d974581806a38c6623f223969c5bc6a0d7 — reveal canonical goods through committed narrative visual focus
- af81765bb6f625d29eb55d8525ddae23734a2062 — show taken scene items as temporary hand observations
- dd1a2cd64cb10c74215801c650d60fdfa298457a — project all temporary hand observations
- 9dbe4d6b5ad70ce2e0654aa8755735f3dd7b10dc — Cover canonical media jobs in existing living scene test consumers
- f2473583bdab3b5dd48235f801affa4b232eb04c — serialize freeplay as a standalone place without legacy quest or encounter content
- 0b03b93499e01772bfc8d06b3d237955530f8653 — use only party resources and causal entry selection in freeplay
- 6470b883238f0fa5e0947ba90e0a646c7de64455 — use ready canonical identities for narrative goods focus
- 214bdff7c014368ce269c0af29645734495c934e — stabilize temporary hand inventory presentation
- 48740bed278e480783ea5770c12bc514fd147321 — Pass checkpoint revision to hand projections
- a3dddc4c3bf30e63fc8886fcd93e1ad749a7fff1 — Fence authored room packs and expose terminal reference failures with bounded demand admission
- 0d3be8edda71192aefbb608e5c6a5614e86352de — Prioritize current canonical room and cast within shared imagery capacity
- 1addfcbe1abe5d7771190d25eee30db7ade276c7 — Initialize hand items in scene fixture
- eb73ffaf1b7e75fa874e1760eb96b568b52b47fe — Exercise actual canonical room admission without destructive fixture reinitialization
- 84dd4c5df87d833a3e790aa9a0b425042348af88 — Preserve borrowed hand ownership and visibility
- 82d85d9bc98503dd97bbccf5aa2467b19c4b4ab9 — Add reusable NPC archetype dossier library
- 2efcabd6e0c889464361b97bbc238e6cd1ada482 — Use archetypes in authored shop dossiers
- 0dd87be3e208dd807a7d6df837a3369d7c260ac5 — Borrow hero name when checking ownership
- f6fd5fc7ab143f078cd448b5d05c36fe49094897 — Fix archetype aliases and cover full library loading
- ff8130fd1e940c8533f19a207c0b38a825510a6b — align Story scene variants with authored places and expose regression context
- f74d8227fee7e7a2c119fba5c515118a31c47ea2 — feat: control component visibility through layout CLI
- b3e8b9d37d180522b476c30d45f778a1bcae7901 — feat: control component visibility through layout CLI
- 2236fa33281e41a353b3a8ed470c6b7f3dea53f8 — Remove stale TV choices menu toggle
- f6be3c9ce843ecb42ec16dc3af52129fca512feb — fix: split dev describe command JSON
- 3d054cbe2cc09fc701ea572e4e11574fc123f39a — test: cover live layout visibility recovery
- 0805f762c13cf5b9b436a46314fd027e618364d5 — Align canonical room revision with its photo source
- 43544dc58c62dc5bf7cb56b41916dfa83d3b7a5b — Reconcile hand observation cards and image cache
- 73cdb0f579bfaa4a79ab281abe195ff66c373363 — test: pass owned layout parser flags
- 04ae02296ad7d02e9fde2405303792bab66330af — Keep narrative goods and plate focus canonical
- dd5a0fa3da4ce16744b57b6feac7bb72d20be6b3 — Keep hand image cache test on public boundary
- aa3afaff51f272751c6c04b92783f4a16f27d966 — add canonical location inventory state and theft action
- 7951ad546a663604ab96c8f496f4ac89339dc376 — preserve generated item identity through inventory transfers
- 4c025bf59cde0c98649a1cf6019a69f65cadeac3 — add authorized NPC inventory transaction entrypoint
- 6212fe8be460e3bddfb33f60107331f26ba72a62 — Authorize actor-funded NPC inventory transactions
- 4f97dd915d5b0776ebe2b3da1fe5a1d256157dff — Fence NPC custody and persist theft intent
- fd417d7871c2af700757ed2cd7e95c730654df75 — Materialize stable merchant stock for NPC loans
- 9ca14b879d94394a92f405ccfb61bbab14846f49 — Fix scene model commerce compile errors
- 7bac72cb7cdb10ad75d59834d9f8012d0d8479d3 — Validate materialized stock identity and public scene contents
- cd345ba27a6bcc52c4c01bfde61805cc74747a64 — Add provenance to authored merchant shop items
- a4b6234fde5881b06d1de14d08d8d762540e8038 — Migrate legacy scene inventory models at load boundaries
- 15e816726dade3b7f1187e19135b194ca6e65f64 — Add quoted merchant trades and adjudicated theft
- 0c4a60cbefc5bf20d87eb9d9e45f203d287ec744 — Expire superseded merchant quotes
- 43f6fe0cb9c9ebb95210a7d5cc0efdd37fe01198 — Resolve canonical plates by authored scene key
- 397dde41fe307debbab70ffea5531d791077a52a — classify NPC replies into validated event proposals
- de30c39c842972c34f277dde24d2171a05455f81 — Route NPC Jev proposals through authoritative scene commits
- 20eba969152596bdf4c4541960328f946926965e — Bind NPC events to canonical speaker lines
- 1b04db85a66eb2c848b72846b68c4405d191c630 — Bind NPC inventory events to the spoken line
- fe5a27cdfc7f1005431e71610cdf49b37853311e — Complete canonical room test person fixture
- f0f4b70603f9c62767bd52834e4c64fa7e502f22 — Fix NPC event integration compile errors
- aabca299fbd218aa14997e973331587a561b1cf1 — Fix inventory compile regressions
- 3f088fae264cef5c9997646875007c210c54fcaa — Fix inventory change validation borrow
- 8621de35a0e1f2c97e0c234fb1850bcb24be197f — Keep NPC event restart fixture ownership intact
- 5cdd1a499a927083e4b98364b7f78132457c90df — Expose stable actor refs for inventory projections
- 222710b0f8912f0f94b9ac155b46b82c446f87ff — Test stable inventory actor projections
- 3b0c7c26d174c71cb0d5d122de6a9ebc25c67893 — Preserve accepted quickstart hero identities
- d385ddda7b48e5376e6dea38e811331cc77e5ccb — Recover dev seat reads after phone reclaim
- e0ac92f5e66e429db437d3d560e3f05505542bba — Document fresh merchant shop roleplay run
- 83aed86fb090b84e7d5db6205d7a42f6a88685db — Use canonical NPC attribution in phone replies
- f744013be68d33586f69b3e56fb7992479012d82 — Project permanent and temporary phone inventory
- dfd02e946705517c131162e95a25fa618df624ff — Add source-bound merchant bargaining validator
- 5e24e19b4101e46bf62f73aa6ad07fc1c13b43c8 — Bind bargaining context to authenticated hero
- 017e30a7b5db6dd0544f274be62032e30424de9c — Expose stockouts in merchant dialogue context
- 369fe61fdfdd75f1692d149483fd4f1917808221 — Classify natural merchant sale questions
- c0a925b825a056d6fabf2aff2c2aff0d6e66b7fc — Integrate source-bound merchant bargaining
- ea2fa49ebfa32032be8ad6c400b00a7f8b208fcb — Register durable scene transaction events
- 75e8f174b2da832773ddf4e52b519e0d94ad2a30 — Snapshot canonical jobs before test completion
- e623c8db027076aeb04b7288db5d398d8c79a90b — Repair integrated merchant quote caller errors
- ee72773235293ce1e0a6fb6d7f204f7dce6ed609 — Fix consumer tests after inventory projection

Next block baseline: `ee72773235293ce1e0a6fb6d7f204f7dce6ed609`.

Runtime acceptance remains incomplete. This block integrates the standalone shop, character references, item custody and phone inventory, and merchant quote paths. Retained playtest logs record creation, text-trade, image, and fixture failures; source integration does not imply successful roleplay acceptance. The bookkeeping commit is captured in the next block.

## 2026-10-16T10:33:59-04:00 to 2026-10-16T11:02:55-04:00

Range: 994b39044549af9c15682958ab83b5083c7160fd..8b59f6013f446c368f87e74c85e562cc924fb1c7

- baa407fa7578a0030c7e9b30cdeddc33676901bf — Record portrait dialogue presentation work block
- 8b59f6013f446c368f87e74c85e562cc924fb1c7 — Record NPC investigation and story plate continuation findings

Next block baseline: `8b59f6013f446c368f87e74c85e562cc924fb1c7`.

## 2026-10-16T10:06:52-04:00 to 2026-10-16T10:33:59-04:00

Range: e881a61e02ec62ea0047f7f854da9e29c951997c..994b39044549af9c15682958ab83b5083c7160fd

- 3ebe5e251f66ecc6352ccdc9eb62d3074d1cb705 — Record integrated dialogue timing and scene-memory design work block
- cf2c4cc15070e107e3133422db3ef74f9ed7191a — Route character dialogue through portrait panel
- 6c093eb85d0907097d5e14c92bb1c9bcc884a6b4 — Refresh portrait dialogue regression coverage
- ec334de7bdc11673517ffd0eea36fcaf71af0368 — Clear portrait dialogue stage markers
- 994b39044549af9c15682958ab83b5083c7160fd — Document portrait dialogue presentation and live retest

Next block baseline: `994b39044549af9c15682958ab83b5083c7160fd`.

## 2026-10-16T06:39:31-04:00 to 2026-10-16T10:06:52-04:00

Range: 4f9a7516b5f73c61818afb67dd8a5480b1431325..e881a61e02ec62ea0047f7f854da9e29c951997c

- d99afc5f6a214927c83fe9865071b2baa5cab7eb — Record HUD camera and dialogue refinement work block
- 73cd54a5d29893a2e6a4a2e5c0e41aa1ad2a0a1e — Ground NPC answers and preserve intentional withholding
- 5b1a3e0e9403e940f3d198d42b148e46d2859c61 — Keep investigation targets grounded in authored scene objects
- d9b9573613a8e8eb37f53843414a5379cc26f8d4 — Narrate roll results and preserve readable plate presentation
- cd046bb6f8733a3bea34b89f637bf0fa0175e78d — Exercise grounded replies through valid conversation fixtures
- 6adb3e5a1a846e661f77046db5725b88070d9c81 — Cover direct questions about following the courier
- 28e9415578b9f84e8b6c0547342b2d55555497aa — Accept empty directory markers when restarting gameplay
- 52af08583772903c62b10af6b3316ec3f856c9a6 — Speak check findings after reveal and retire managed results
- 7b81b3083bb80381d2971d8c08fcf3f4ad6efb71 — Direct photographic plate coverage from public story beats
- ac4575e9545ad035cc45609b4fa0abbfb1ae324a — Show the accepted intention and complete clue on check cards
- f6d69ecdee425d8228bc6562479602b861216b7d — Vary dialogue coverage with public speaker continuity
- 7a7cc13cb5356372d7533bc1d5c56d5b101b1ac3 — Track filmic coverage from successfully published public story shots
- d4109e5f3efbc95368eb571b345932300a066208 — Recompose check cards around intention and a bronze die rail
- 74a3adcfe31362ed93adacfb0ce945a214c21e1d — Compile the settled check clock query only for the browser
- 31a7527bbcb6aaa636f5089ca176a6b40df78a5d — Keep measured plate serialization fixtures independent of camera policy
- 88a7febed0a2a32f6e79fcf85d36301e317e863e — Wire intention signatures and browser regression imports
- 9162f2fdbe06d065480349abdace37a3d1ba170a — Use the standard bounded camera cadence predicate
- 16877d072436728cdb94f45eb281b2f18a5ebb2e — Tighten check intention grouping and remove redundant roll chrome
- e29c9fceee90333c972cd0917ec1ff964c563b92 — Record check retirement with the shared reading reason
- e3caa3f1ad6664e0549ccaea60d71171325e86ed — Resolve caption and voice speakers through canonical case-insensitive names
- 97eeb9e69dc93c85277c0a395ec80700b0d71f42 — Give managed check results their own voice and reading lifetime
- 30a4857ab698dded5b06440a16ce850b50bfa786 — Authorize NPC name disclosure from authored identity facts
- fc916aea8335ef7c3e58d7bdbfcef51a5df5c21f — Fade managed checks and retire competing reconnect context
- a99bcf038e35547d96f4c5aecd3ede9b62c3732a — Preserve check-card entrance during reveal and DM handoff
- e881a61e02ec62ea0047f7f854da9e29c951997c — Document scene observation memory and integrated playtest evidence

Next block baseline: `e881a61e02ec62ea0047f7f854da9e29c951997c`.

## 2026-10-16T02:22:10-04:00 to 2026-10-16T06:39:31-04:00

Range: 33f5b3e51473781b300186f552bd0cad6feb10e2..4f9a7516b5f73c61818afb67dd8a5480b1431325

- 74c3986101614c7d493520f9366813cfa01b2dca — Record integrated dialogue routing work block
- facc4ca64413495533ca8a11eedf9d64d8a905fb — Redesign party HUD and phase fades
- 69dc4541ae30e737899cecebd82011c02e46a1c0 — Harden party HUD phase fades
- b9fc216bc5fc012c9998e0ee7c9f33d793347793 — Refine check-card readability and cinematic camera easing
- 0996445c6d285fdba82b6a9f5762a125e1dfd619 — Refine grounded conversational replies and add natural dialogue canary
- 4f9a7516b5f73c61818afb67dd8a5480b1431325 — Defer SAM character localization as a speech placement enhancement

Next block baseline: `4f9a7516b5f73c61818afb67dd8a5480b1431325`.

## 2026-10-15T22:31:46-04:00 to 2026-10-16T02:22:10-04:00

Range: 4a80dbb32322b829c7bbfaba473784d21ee51cee..33f5b3e51473781b300186f552bd0cad6feb10e2

- b66273f7f0203c860e1df74ab8c565539e543738 — Record integrated dialogue visual and diagnostics work blocks
- 9505c01360aa9096e031fdb5034883e63959cb8c — Constrain dialogue music to tempo and scene
- be01ddf0cac1ddcc1aaf644fc954c90b95b7d3c6 — Compile the shared music score for native diagnostics
- c0bdded0b1048721553c0493c93acf666e625e0a — Keep browser-only reading helper behind target cfg
- fc2b3caadf9df13fd3b31f6f226efe46d91984c3 — Keep dialogue readable and clear fixed bubble obstacles
- ac1304057019191b29acc772fdbd75e108d8da73 — Keep long dialogue visible and bubbles separated
- 9bdaa4e540da2d185b6d8bf8d03c45a8060d003e — Keep dialogue visible during readable check cards
- 2169c7c7176a24773ad692cc1a678b66cd9a42f9 — Queue check cards through readable result phases
- ab6badce6b498fcb0c3fd1cc5ab7bc941ae33c82 — Keep reconnect context clear of dialogue HUD
- 50134533be02647601c09af7c675a13617fa9e61 — Crossfade decoded scene plates and retain canonical photographic cast references
- 1132df8326e0b0c8500045e09f2de7b415c13b15 — Move reconnect context into lower caption lane
- ee6eeebe8c83cb66af071b7f9286274b636a3e31 — Keep settled plate jobs balanced after boxing identity snapshots
- 942c20182959f9ad5c798dec76d7cfbf35e21b19 — Record dialogue readability and live layout regression baseline
- 3ca2f4b57700dd9103c8c7801de94d261aea50a9 — Add presentation component lifecycle diagnostics
- abee6de0b5dd63ec4e2106479cb4ae00af0a2e75 — Trace presentation element lifetimes
- 91002add580d6645a5cbbe9483f40051de0c422d — Document live layout controls and component lifetime inspection
- 52a92cbdba43fe61b6e2f38aba0d5fa6724ce6aa — Save SAM API feasibility and access probes for later
- 74a7726344beacf86c41fc7df112e16eccec125a — Index layout ownership and cast continuity sources
- 5b59a17b81821bbbcc585e93e0a448eeb34276c6 — Add authenticated live display layout controls
- db015c5d3225926f036fcbfc2cdf82412ad56060 — Repair live layout readback and style preservation
- fbfc587c5bee6f6e41d680e839cf1a44188c6a37 — Complete typed live layout inventory, transforms, and per-display acknowledgments
- 4e00e958c596a3db1ef99def3a51b38a7b095c0d — Bound live layout readbacks to paginated RPC budgets and verify layout ownership
- c0ea5b1fee2eac1d6aca460982e3fc8c2537af18 — fix(display): keep decoded plate work on the owned clock
- 1bcb4d448b346a2f44e685e4de13f9107c843f16 — fix(display): retire check events and keep long lines readable
- 8fd307b8f80addbf2a508647502a3851029b7111 — Record live layout acceptance and presentation lifecycle regressions
- b6cb696d19ab1722ae7803f05684220122cd5ea8 — fix(display): refresh pinned plates for committed story beats
- db88e3faa6b13a942733825315e7de8fffc4cb5e — Record automatic plate refresh and caption timing acceptance
- 312aa2352189fe693c7373cc93ddaa8725834888 — Route NPC replies by canonical addressee and locate every plate actor
- 8eec2b6b532250d8653738bf3d54fb2b8976d038 — Keep failed plate measurements transient and bounded
- e1ec5e03045cfe2815866e17eaf9de26d514eac8 — Mirror plate head diagnostics and latch late bitmap geometry
- 9b42661f639508ac959c24397ca5f4f267a6e74b — Distinguish absent addressees from focus and discourse in Jev routing
- 0187f83e482680be669b7e693b877914eddedeae — Place plate captions close to their own measured speaker
- 33f5b3e51473781b300186f552bd0cad6feb10e2 — Record Jev routing, head traces, and speaker placement acceptance

Next block baseline: `33f5b3e51473781b300186f552bd0cad6feb10e2`.

## 2026-10-15T19:46:19-04:00 to 2026-10-15T22:31:46-04:00

Range: 3d7cd9696743eab2db27d06f71dd7b9bf9082a22..4a80dbb32322b829c7bbfaba473784d21ee51cee

- 5da6068965d5bfd2d022c7a31c531566e3f40154 — Fix paid credential imports in gameplay launcher
- d8f16998d7774dc20d81e802d37e69440e762a04 — Keep display speech clear of wrapped choice labels
- 45e33a1c0574bc33e226af2d552ac04ca3ebb9f3 — Make display voice media observable and attached
- 79b7bbd895867b06b5526b905f3b60405662d989 — Test second-player archer creation flow
- a2327cddd054eed92d6ca2c0c7cbe6e53fcb7fd4 — Enable generated plates for harbor scenes
- dae5b98b69773c7ae9e8e208d4ec6bff19345119 — Keep scene plate requests within provider reference limit
- 1800cf5e6f058934e7f799ce0001e6aa5dc22b2f — Mute display music output immediately
- 37ace03e8be0199b207a42fadf0a164644716c83 — Keep scene cast visible outside the battle lifecycle
- b9eb4f0cd71cd90880fb96b301c85cc860353254 — Keep local rejection receipts within the shared bound
- e7a713117daf823186e416492eff3cf8c0dc1737 — Make dialogue play quick-start create valid heroes
- f2ac4ed5b3364a3506846379b6ea99550158dad7 — Record dialogue quickstart and display regression findings
- 589afa713ea27b5141597a68bf8c54dc5f18c7f2 — Make scene plate references style neutral
- a6cdf22c5670eb10bdf4681d31729e64da7ca06d — Exclude painted art from photographic plate references
- 6002bb15c4f9351c2fd91b97c52f49f3e88afabd — Fix photographic plates without identity references
- 614fade5a901c90bb746f6118a6705c1f354bd2b — Use photographic scene and hero fallbacks
- b766b8342a04013bedd35cee212444a5cf723d16 — Keep existing fallback for hero three
- 9fc47616d9e00ceb10d92d0c4f29c6394842ac44 — Serve photographic fallbacks through generated routes
- bce05f717fa05c4d7a1b20acc5b9c02a31f431ad — Route all dialogue cast art to photographic variants
- 6ce95f95b6aa17c33ce6f2330ce1e7d41dbb0557 — Prefer photographic art in the lobby
- 179e9c85a5105c3f7a235f292b42c57e5de2c3f3 — Keep dialogue fallback photographic
- 7b08c2574b4996b234f22408080558654368f349 — Use medieval photographic sprites and harbor
- a3ecd0f87a5e79bc954a990895562a0dd4ae8ab1 — Prefer photographic sprites in the live stage
- eb4ba5bcf0fa3e639fcba63af958708bddc306a2 — Remove illustrated stage fallback candidates
- bbe08771dc2660f098844b7668528f5a3711949e — Fix browser photo candidate type
- fb50e7a3e8f9dc058b3f307589ad9b7113cca8d5 — Direct plates toward candid cinematography
- 67cf0d8b30ff6aadfda7f599571b3fd91a6fe251 — Add visual pipeline diagnostics
- 790bbd10c398acc76d749545472a5d70a6b55c6c — Use display plate revision in diagnostics
- 1e6d0d5007bc796d6911bb93617c23f2316f0ebd — Replace polished CGI references with documentary photographs
- 97f88c5651faf16a8ab03a06572d5ed2c76fba80 — Scope documentary cast fallback to its harbor scene
- c0dbaad1e66db2f10d963b58b78f4b121e5a5b02 — Document visual resource inspection workflow
- b0dcecefd3eb0476c53c663d18958929477a2aa2 — Clarify conditional imagery provenance
- bd8643c87e8122df2f515dc1c98a54dd64bf564f — Document visual trace identity gap
- 337ec64ee0b535b76601fb3dcf02ad5bc2f3848a — Add correlated runtime resource timeline
- 02e8e656eecfe3d1ed0e63f73c91c2515332bbd4 — Edit the candid harbor photograph as the runtime plate base
- ee633e73eff4f91d0aba4882852c5242b6630d13 — Document resource timeline filters and gaps
- 196d72e18156e6a92d7467001c53606287e57c85 — Repair diagnostics test and index photo edit source
- a45dcca99bbb2520e97edfddb1759be80ad19a81 — Link visual resource manual from repository overview
- a7d0c6365eda1ba52cf7cb9b5e93079826571774 — Keep both heroes in the photographic harbor edit
- 4a80dbb32322b829c7bbfaba473784d21ee51cee — Record photographic plate acceptance and cast continuity gap

Next block baseline: `4a80dbb32322b829c7bbfaba473784d21ee51cee`.

## 2026-10-14T20:33:27-04:00 to 2026-10-14T21:23:21-04:00

Range: 5e52f893f54fa146673dc9a9e6c18e875f66d818..3d7cd9696743eab2db27d06f71dd7b9bf9082a22

- 67d54be14387950b5352cf35c6a9acf461fc1981 — Integrate the day's remaining work: characters who know their room, a reachable ending with reward and XP, heroes defined by menus or text, SRD rules, the TV at a person's pace
- c1bfa27745866298f995883a8b96cc4cef5b2d2d — Backlog: a full session on the pushed build (painterly pictures from painted references, the opening narration repeated, a search that describes nothing, a true answer thrown away, exploring buried on the phone, the item card without its picture)
- ac877f29612d28b48ca4b25862613e69b3895777 — CRE-10: the phone's hero creator loads again and a described hero can be confirmed
- 10d63be2a30799973601a969d8ec17f47eefd7bb — Backlog: the rest of the session (the promised gold is not paid, stock sentences repeat, the named kobold never fights, a subtitle on the wrong person, an honest rest label, the contact not knowing her part)
- 8af367769194fe92e824283c7d51a8153a966555 — Backlog: the scene picture never changes (every plate edit refused as invalid_request; the picture budget spent on health cut-outs)
- 5c3ea45d5aa79fd251ea2eae287f02fda40a539a — Backlog: genre-specific loaders and spinners (the waits the game has and which loader fits each)
- 024f395214880a6c5fc2aebeabab2613cae18abe — Backlog: a benchmark of NPC dialogue and scene exploration (the story model's budget runs out after about ten replies, slow replies end in stock lines, questions about things get their cards, check cards flash past under quick play)
- 3c54ca999d4e30398c8ad998af0b14fcad4d0c22 — No default spend or rate limits: characters keep answering after the tenth reply
- 3d7cd9696743eab2db27d06f71dd7b9bf9082a22 — Backlog: the TV shows no text while a check card is up; DLG-11 and DLG-12 fixed by removing the limits

Next block baseline: `3d7cd9696743eab2db27d06f71dd7b9bf9082a22`.

## 2026-10-14T13:38:07-04:00 to 2026-10-14T16:53:08-04:00

Range: 27d0e2f127476f8011df25982f1bb707f5ea4811..5e52f893f54fa146673dc9a9e6c18e875f66d818

- 58cf6e4b507dbe17be2a81fb6c62e90c1b101566 — Triage: a fight and ending from the phone on HEAD (the fight turn is a form; the ending turns the errand round; no reward on the end card; the epilogue's contact drawn twice)
- 64560aede20217b24cce4d958c0fb9fa83d75ca3 — Triage: the hourly independent review's rules findings (TV and phone hit points disagree; a rest promised but not offered; range wording)
- 5ef2b09229da483f7c19cf034350164d1618d47b — Triage: the phone's hero sheet, notebook and menu (a hook in the reward's place, one place twice, sheets that block the tab bar, no saves listed)
- f1794dbfa75757afc92481244e923c1241a4aea8 — Filmic, not painterly: one shared film look for every picture, clip and screen
- c855bcfdddc0a15dc2225bbe8b119e80332de4d2 — PHN-12: the phone and TV show 'Setting the tableâ€¦' from the first paint instead of a blank black page
- a6385f4aa1894a6159d0f10272a1a5587be975be — DEV-11 (part), PIC-16: picture and voice timings in the server log, line timings kept on the TV, no cut-out drawn over its own picture
- 675020f058170a083f2f7143d6d43e3169b0a23e — SYN-10, RUN-04, SYN-12, SYN-13 (guard), SYN-08 (part): the TV fight frames both fighters, asks for a reaction only when they are in view, and plays one fanfare
- 1af7806e3061dbdb0f08755f067db8e200fc6c84 — DEV-09, SES-09 (part): a burst of watchers no longer closes the TV's and phones' view streams
- 5e52f893f54fa146673dc9a9e6c18e875f66d818 — STO-01, STO-02, FLO-05, OBS-17, FLO-02 (part): the generated plot names its job, stake and reward, and only a threat the players have heard of is fought

Next block baseline: `5e52f893f54fa146673dc9a9e6c18e875f66d818`.

## 2026-10-14T06:28:57-04:00 to 2026-10-14T11:09:59-04:00

Range: 126dde132f0b3e6cabdd1e9a645c28e84606c68e..27d0e2f127476f8011df25982f1bb707f5ea4811

- 5d6c96fb08a9f6efe8cc61cc053c0cfa7d5929d5 — ENV-06, ENV-07, PIC-13, MOT-02 (rendering side): the picture is drawn from the scene model and redrawn once per settled change
- 221511f9f63852ba6e3ced158e687f6b81fc3eb3 — SES-05, SES-06 (part): story text is not refused for a forbidden term inside another word, and a slow group no longer holds back the rest
- b44a9198be118cc43bbdb08b33ecef4d1c9b8a09 — RUL-23 (part), DTH-04 (part): Hit Point Dice per hero, spend-or-keep at a Short Rest, a dead hero takes no aftermath turn
- d5d76e2abd8427f1f940ac7989696be724ae346d — TLK-08, TLK-11 to TLK-22, ENV-05, ENV-11, RUL-19, RWD-01 (part): characters answer from this adventure's facts
- ae3f2ffe88fddb7e3534d644161fff86d518b7fa — RUL-04, RUL-16, OBS-44, FGT-10: the phone's fight panel and roll card tell the truth
- 4562905a6b2422610b6d499bfd451ece5380dfdb — Triage: a played session at human pace (ten rows: a dead end after a won fight, unreadable lines, the background replaced every line, feelings that change too often, the check read by no one, silent fights); AGENTS.md: measure scene and interaction timing
- 7ba7ba976fc7400f9d39a0146e7c4cacb3aadd8b — Triage: play-through at human pace from the phone (ten rows: hero creation cannot define a hero, the phone's send button under the tab bar, a blank first load, sound off by default, the patron not knowing his errand)
- 95b58798a7f32bfcffd8ad38b32004c7b0e5e6c7 — STO-04 (part): the storyteller grounds who is present and any injury in the scene's facts
- 0b86bba345685263396518f8f1ed85784fcf5811 — INV-07 (TV side), END-06, TVX-06, TVX-07, PIC-07: the TV shows a check as a roll, ends on one composed card, and keeps its bubbles clear
- 43e3251c1239f2b4a211d7306436c0995f9b5739 — HNT-25, B17 audit: every creature's core stat block pinned to SRD 5.2.1, and what is not modelled is disclosed
- 38826ea2c355b2757de2676f74dd1362e91aa271 — Triage: play-through on Q01 and Q02's work (Ilsa knows her room; a search with no target still rolls; the TV's check card names the wrong hero; a late TV has no context; a purchase reads like a log)
- 151709c547d4a8d120aabc609483eb217bc10cb3 — Triage: ENV-12 is a recorded improvement, not a severity-1 fault
- 8d09c41f264e3a405fa97576928f4c27b50db3f3 — TVX-10, PIC-14 (part), AUD-01 (pacing): lines are read and heard in full, one background per scene, figures stay
- 27d0e2f127476f8011df25982f1bb707f5ea4811 — DTH-01, DTH-05, FGT-03, FGT-04, FGT-06, FGT-08: the phone shows the fight's rulings as they happen

Next block baseline: `27d0e2f127476f8011df25982f1bb707f5ea4811`.

## 2026-10-14T00:53:42-04:00 to 2026-10-14T05:39:59-04:00

Range: 1ad51941a0603222b0ed11f5905750594b3f206d..126dde132f0b3e6cabdd1e9a645c28e84606c68e

- b4e06d086351aa4f4c398c23e9460fef7f701dbd — RUL-14, RUL-17 (part): the latest enemy policy approaches instead of dodging, and a goblin keeps its shield
- 4c919660a35a226e91aa44e02a05ba39bd344c83 — HNT-14 (server half): cancelling a spoken line stops the transcription
- 59ee1ebafed5632080046b3daebdd258d61422af — STO-07, STO-08, RUL-09 (part): the story's own words
- 85ed4b4ff3db21f03ecc6767c0df2d74c6906142 — SYN-13, SYN-14: the TV's health cards never go back, and headings are not replayed
- 6299d7f20265d9d00b59b3062a6b9ffcf7c308ea — INV-03, PHN-11 (part): looking, searching and watching do something, with Jev reading the line
- 3729111d04aa7616fbc180bf94d335b192128dba — Triage: investigation after the first fix, six rows (INV-04 to INV-09)
- 4705e2f0228e9f71fb948e4a2a99e4f241b54a11 — SCA-12: a server that refuses a game stored by an older rules build says how to go on
- 14f2157bb461cc6e95a5859d678d11b58ce46068 — Triage: the speaker does not know her own room; items refused; four rows
- b2f9c4b5a1d3022051841e658a1dfe5fa4f14e03 — FPX-01, OBS-42 (part): the dice are seen landing and stay long enough to read
- 68130965ba74cf38a145f350ffce3def2f04e14d — SES-06 (part): a story text retry tells the model every refused slot's reason
- 9668deca55ae07d8444dae3e687db81baa89f9e7 — NTE-03, NTE-04, NTE-06 (part), FGT-10: the notebook and the table log read like a game
- df97598092695de012bb92917c805cf2c7a8ca38 — MOT-02 (part): every scene picture can become a short looping video of ambient life
- 5fe971bcbd683e6f295995c481d124dc90d930a5 — EMO-01 (part): characters have an emotional life, written by the models and grounded in their history
- d487302e43bef1dd44c529f7bdd8f5223a5e0a6f — HNT-14 (phone half), PHN-04: cancelling a spoken line stops the server too; the send button reads 'Say it'
- b1ab3ea0363fc29cb8499b11b056247a0b870230 — RUL-17, RUL-12: a goblin shoots its shortbow with its shield on; the javelin's Slow is proven
- 14a3611e99181d984fca278be848eafa9db3ecf1 — ENV-01, ENV-06, ENV-09 (part): every scene has one model of its people, things and ways out
- c6d7248200543d9231c64d93bba27d81fdbb4a6c — MOT-03 step 2 (part): the scene graph and a layered stage on the TV
- 66f36415b12aa51813f345c6d89934b577cf0f8d — Fill the scene clip fields in two scene literals so the committed tree builds
- b0040be7bb907d991a490d32d6568e95e44d88d0 — Name the new outcome and setting fields in three test literals so the committed tests build
- d9d6befebfc3bbcb64549ee2462125c672310433 — The server starts again: a scene's setting is bound to the record's by everything but its model
- a41f5c0678721cd5b6a30268374ff0895b44ca6a — CRE-01, CRE-03: making a hero reads like a game, not a developer form
- 79efebe3007dfd09be7449ab12228054bd7deb24 — INV-04 to INV-09 (part): an investigation module that binds every attempt to its target
- da7beec03e1d1ea704ff4c4da0f93d24768c6782 — The eighth failing test: retained courier wire witnesses no longer collide between test processes
- a64fee3a46dc31bd3cb443c144325f655793c8b0 — PHN-10, PHN-11: the phone says plainly what it did with your line
- ad6ed69297d0862116331e96b264088acc0f49de — Triage: HNT-14 fixed by 4c919660
- 7f4b9a30ef68eae6a653d920c706064c5486a961 — FPX-08, FPX-09, RUN-04 (part): upright initiative numbers, labelled status pips, no stars over a fallen hero
- 126dde132f0b3e6cabdd1e9a645c28e84606c68e — A generated adventure up to 1 MiB is stored: the 256 KiB bound refused the grown pack

Next block baseline: `126dde132f0b3e6cabdd1e9a645c28e84606c68e`.

## 2026-10-13T21:24:34-04:00 to 2026-10-13T22:40:03-04:00

Range: 06e7a7e4a618890ec6677566fee5c64db5a2718b..1ad51941a0603222b0ed11f5905750594b3f206d

- fa616c01ce9febe46722ee1f9e8afd94bf098ebd — Changelog: 24 commits from the afternoon and evening of 2026-10-13
- bc36f3b5471ea89244d2e3741fb46e6bc17afbcb — END-06 (part): the TV's end line has no scroll bar
- 90e8d6021d9b11ca3268946263d6fd92f200deda — Triage: anything and anyone in the scene (the owner's direction), six rows
- 68c1b48f5bce28387d7edcd983cc27e0dac0066d — Triage: scene state, items in detail with clues, pointing at the picture (the owner's direction)
- f8d7a95dd71a715b0d1080a5628112083e7b7406 — Triage: the emotional model of characters and enemies (the owner's direction)
- f43d3fa767eb5245399e9f5b1735b89c38d44a92 — TV scenes: a living camera (layer 1 of more motion in the scenes)
- 32767710bfd061f9d2bf34e61d158e26ebb623c9 — Triage: motion in the scenes (the owner's direction), three rows
- 3002c60b4d83a78a3a0fc987dbf9838dde07984f — Plan: scene rendering engine v2, a layered stage with baked frames
- 1ad51941a0603222b0ed11f5905750594b3f206d — Triage: MOT-03 points at the scene rendering plan

Next block baseline: `1ad51941a0603222b0ed11f5905750594b3f206d`.

Integration history through 2026-10-11T15:25:07.071270-04:00, reconstructed from Git at this session close. Six-hour blocks use first-parent integration timestamps; each newly reachable branch commit is listed once in topological order. This history records commits and does not replace task acceptance. Empty intervals contain no commits. The bookkeeping commit writing this record belongs to the next block.

Integration history from 2026-10-11T15:24:05-04:00 through 2026-10-12T04:33:02-04:00 on the integration branch `claude/playable-20261011`, generated from Git by revision range: six-hour blocks by first-parent commit time, each newly reachable commit listed once. The last block is open and shorter than six hours; the work session is still running.

Integration history from 2026-10-12T18:31:36-04:00 through 2026-10-13T06:51:17-04:00 on `main`, generated from Git by revision range `558654d38a30..e5034d48311b`: six-hour blocks by first-parent commit time, 173 commits, each listed once in integration order.

Integration history from 2026-10-13T06:51:46-04:00 through 2026-10-13T10:55:22-04:00 on `main`, generated from Git by revision range `e5034d48311b..cefa2864f788`: six-hour blocks by first-parent commit time, 26 commits, each listed once in integration order.

Integration history from 2026-10-13T10:55:42-04:00 through 2026-10-13T14:04:49-04:00 on `main`, generated from Git by revision range `cefa2864f788..493477ca31cc`: six-hour blocks by first-parent commit time, 14 commits, each listed once in integration order.

Integration history from 2026-10-13T14:16:31-04:00 through 2026-10-13T21:24:24-04:00 on `main`, generated from Git by revision range `493477ca31cc..06e7a7e4a618`: six-hour blocks by first-parent commit time, 24 commits, each listed once in integration order.

## 2026-10-13T20:19:48-04:00 to 2026-10-13T21:24:24-04:00

Range: 2d2504f7252f5a2c898b5f8ec37d33f53423d660..06e7a7e4a618890ec6677566fee5c64db5a2718b

- f3f65bb01620bec869d362976f601d2256968f43 — Triage: dialogue and investigation in depth, and the owner's questions
- 4b4c8dcd6e54f41e78ca512e6b08fd1e6209a16d — TVX-09: a drawn screen while a new adventure is prepared
- 83ea51fd5b230a6f379bcdd463cf69465ccb6557 — Say why a stored game will not load
- bc7461e040fa48d2e7781aeeedeec36aa9196dbd — Triage: the preparing screen is fixed; the TV's end screen, creatures as people, rebuilds ending games
- 801358ba605d9f0a14738e6334be67f0ffbe96c5 — Triage: the TV does show replies as spoken; an attitude change is shown as speech
- 30cbf3599fca466fa5b541b0befb0e61f1f2d485 — Integrate nine workers' changes: notebook, dialogue answers, scan start squares, enemy rules, and the unfinished rest and stabilise flows
- 06e7a7e4a618890ec6677566fee5c64db5a2718b — Triage: the phone sends an attempt as speech (PHN-11); the Short Rest now dead-ends; notebook statuses

Next block baseline: `06e7a7e4a618890ec6677566fee5c64db5a2718b`.

The commit writing this block remains pending for capture in the next block. This block is still open: the work session had not ended when it was written, and it is shorter than six hours.

## 2026-10-13T14:16:31-04:00 to 2026-10-13T19:29:55-04:00

Range: 493477ca31cc41a14d0ac0a32c59787ee9817cfd..2d2504f7252f5a2c898b5f8ec37d33f53423d660

- 6d6b5d29359cc1da0fd344b883ce5385f01f7359 — Triage list, roadmap and changelog: the scanned battlefields looked at with the owner, and the day's other fixes
- 94ba35ab5b0a4154906f3bb8d4158cf15995a710 — Triage list: play checked against the rule book (SRD 5.2.1), first twelve rows
- 7fc89b5056088ff80e204ec3fb5600ec50793608 — Triage list: seven more rows from play checked against the rule book (stabilising, enemies that only Dodge, a pocket start square, hidden dice, the goblin's shield)
- 45ea9a22aa89eee01ab2fa8ac154e906c5474b95 — SYN-01, RUN-03, SYN-07: the TV shows every blow of an enemy phase in order, each under its own heading, with no stall
- 147a995e06303d0a83b712b740596e4a4ee2bca8 — END-02, OBS-53: after "The End" a seated player can start a new adventure
- 0086ff8ecc1e81210d008ed624452244224e5941 — RUL-01: a wolf's and a mastiff's bite knock a Medium or smaller target prone on a hit, with no saving throw
- b5117626a5391fc1dfd94e41071f3edecdeb2e75 — Triage list: a new adventure after The End seen working; the enemy phase shows every blow but takes 49 seconds
- b9beccc0a3d554d882f8447d10a01a0ab7d36dc1 — Triage list: what agreed with the rule book in ten creature test fights and an archer's game
- c775d7b29e3e99d27587ad1fd2b02a1d4881a587 — Triage list: the Influence action, Search and the unoffered actions, checked against the rule book
- e5a7f734ee563e667001bca6a95dd0f9f61bbe9a — RUL-08 (rule only): the Short Rest's Hit Point Die healing rule
- 455cd56e1d9b6392fc5e49bfabce1bba9ce44977 — Triage list: dialogue, investigation and notes played with the story model on (ten rows)
- 60a76918ee1ee7cef9af1901a0a6758ef0129644 — RUL-02, OBS-37: enemies take opportunity attacks; a stored fight replays under the policy it began with
- 91f5f24c23e006763b2e1b24025fffa6b5dfb2b4 — Triage list: a lost fight played to its end (death saves, a dead hero's player, a raw rules label); opportunity attacks fixed
- 4a03f813f0422f62a42a0596e964434d2b29e58f — Triage list: characters are not told what happened in the game; the villain has no stable identity
- ca629d0007201827df4bd5d714d7ad87d93278a5 — SYN-01 (second pass): an enemy's turn on the TV takes about four seconds, and nothing replays after the last blow
- 0d95857b3ebf78ccb192153078edd09745016fc7 — RUL-05, RUL-10, RUL-03 (layout): Second Wind warns at full hit points, the TV's floating result stays in frame, the phone sheet is grouped
- 2d2504f7252f5a2c898b5f8ec37d33f53423d660 — Triage: second play round on the combined build

Next block baseline: `2d2504f7252f5a2c898b5f8ec37d33f53423d660`.

## 2026-10-13T10:55:42-04:00 to 2026-10-13T14:04:49-04:00

Range: cefa2864f7887557351490c88279a4112ca52c1e..493477ca31cc41a14d0ac0a32c59787ee9817cfd

- 929063ff693318d9ff354da81d1feb493e226ee1 — Roadmap and changelog: the fifth playthrough and its fixes
- 5a18675ca860d99bfdd2c8ee25a9b438075b8104 — Provider tests: the closed-port case is given time to be refused on Windows
- 432709201c4b409c3310b82d667b594587902490 — REV-21: seat activity is written at most once every five seconds per seat
- a97b36485b553c8bfe80c9b8186d2a3f4e4b4ce5 — RUN-13: the phone's page before joining shows the lobby's picture
- 9e53905c2bd71f5e6db09e562c765326647d59b3 — OBS-07: the two greatsword packages say what makes them different
- b4c7cbdf9a881c3f99bb1bb29e9815302d69876f — RUN-08, STO-03: the storyteller is told how many creatures take the field and what they carry
- 8b0967d41fe765615e4a63ead235fe92c0645301 — Rules auditor: a thrown javelin lying on the ground does not empty the hero's hand
- b1488ab86f2d4ccab65e78893abf7d746ec1df85 — Format the package ability text and its test
- fc1fc3f9d200169561f95df919f0cbc72ed50de6 — TV fight picture: tilt-shift on the figures, nothing drawn close to the lens, and a scan can end before its ragged rim
- d29a3a4f0a304b3497ff5f4980d715c4cb7e0ea2 — SCN-01: scanned battlefields get their walkable ground from the scan, so nobody stands in or walks through a fence
- 3b0e411488915ad25637d320590713081d73013f — TV fight: a thin side-coloured ring on the ground under every standing figure
- 23c8fa4844812694cfe5637a34fd39297286cc57 — RUN-03, SYN-07: between two enemies' beats the TV heading names the next enemy, not the last hero
- 050729eba7bf46dd87bff5e76c3a71c2bdeee22e — Combat simulator tests: supply the Strength save a wolf's bite now draws
- 493477ca31cc41a14d0ac0a32c59787ee9817cfd — FPX-03: the wide shot comes closer; reachable ground may run under the side cards, figures may not

Next block baseline: `493477ca31cc41a14d0ac0a32c59787ee9817cfd`.

The commit writing this block remains pending for capture in the next block. This block is still open: the work session had not ended when it was written, and it is shorter than six hours.

## 2026-10-13T06:51:46-04:00 to 2026-10-13T10:55:22-04:00

Range: e5034d48311bc22079174965b58199904c878ab4..cefa2864f7887557351490c88279a4112ca52c1e

- 503a541470578a5b53d70ebfa483719a55e74e89 — Changelog: the blocks from 2026-10-12 18:31 to 2026-10-13 06:51 (173 commits)
- b42aa199e256242ea74b2985141cd5a14590317a — SES-04: a hero whose phone has gone away can be taken back from another phone
- 9beca9560cbc1f6d8e9f7272b19635347787be0c — FLO-01: a new story scene's choices are withheld for four seconds
- 0b1fa9d11cffa34704044fcb4090f5a66b483253 — Triage list and roadmap: the seat take-back (the last severity 1 row) and the story hold
- 10a3c565989fbf632db4271a03a582b83ee6a52a — Browser code: four linter findings
- 103fe7a0bdfb886f4db69e5dbeca6d1c9cefa828 — After a won fight both phones went blank: a healthy hero's empty condition line was refused by the rest screen
- c5ba0b4de48aeb690849b0da8c973a4fb8f16a67 — Triage list: second hand-played session (room RUREGO), thirteen findings
- ff1dfb078608e32707f1eb2d9a317ce5d52542d7 — DEV-03: three long-failing preview tests pass again
- a9ea26a1f959c98fbc63e72edf4f783f11b78227 — DEV-03: the reply-cache and speech-capture tests pass again
- c4eeeb81caeb2a05ccfcb6f0104617cddf65ef43 — DEV-03: three stale pins and expectations in the generation and picture tests
- 7ecfbb17d98f5d7016a625b897730bd77bc0e472 — DEV-03: small talk and a private clue are answered again
- cde1bce117091c4615ba09df857a3bb7f8f01909 — FLO-07: the death-save and stable-hero choices are worded as what the heroes do
- 57f0bfdea70e63cca3849cd0cfb52cdc8208d52e — PHN-06: a story scene's log starts at the action that opened the scene
- 21d2f25cecb2c0683c5abbda960cb2a5710730bf — OBS-63: the phone says a refused request was refused, and stops re-sending it
- 8c0f9759f8bccd2c2f5015801291549dfb765318 — RUN-06: story choices in the table log read as actions
- 44792e864e4a366261b04976decadd414471ce3a — RUN-05, OBS-22: plain threats are recognised, a threat is not read as a bribe, and stock replies answer it
- 1db1e80e41800ea384a94c3f0b41fb655eb9b125 — The TV fight: health cards follow the presented beats, heals show, thrown weapons and bites get their own presentation
- eeeb2093fff466245cab88feb2ffe6b5f89893a2 — RUN-11, RUN-12: a look left as the only option is selected by itself; no composer at The End
- 6ee86b2fcc2ed27804c2b7af46065fc73739c5ed — Phone fight map: never a few enormous squares
- baa51c539c95062ed67be1e31137633a4262a023 — RUN-09, RUN-07: the continue choice names its destination once; no second 'Your turn' card under the controls
- fbe5a3ef8f734ea67c1f890928026a6492104e1b — Triage list: the second hand-played session's fixes, and ten of the twelve long-failing tests
- 8645c254332e829230a300ac911ba5bb1f0e1982 — RUN-02, OBS-31: a TV display running behind the server no longer stages a heal back to the old number
- 9c6886d278aa0440048eeda4ec4545e8ffe76d3a — RUN-10: a speech bubble is placed through the picture's real crop, so it does not lie over the speaker's head
- dbdcad0c8d3ec7e93f0f3e7e4443c3af70fd690d — DEV-03: the last two long-failing tests pass, and live replies are held to two rules only the transcripts were
- 7edf7afd05168b5091a1cf19a15e0414abf6dcb2 — A model, not a phrase list, reads how a hero speaks: Jev classifies each spoken line before the reply
- cefa2864f7887557351490c88279a4112ca52c1e — Triage list: the health cards, Jev classification, the speech bubble and the last failing tests

Next block baseline: `cefa2864f7887557351490c88279a4112ca52c1e`.

The commit writing this block remains pending for capture in the next block. This block is still open: the work session had not ended when it was written, and it is shorter than six hours.

## 2026-10-13T06:45:20-04:00 to 2026-10-13T06:51:17-04:00

Range: 07ac688e3ee33f0235d00fb90c6624045db5c9d8..e5034d48311bc22079174965b58199904c878ab4

- f911eb056741c427209a56e12ed180b1e8ae1d09 — PHN-01: tap an enemy on the phone's map to aim; the map stays when no move is left
- c67a8419fc41d3ff308c950f2c602691867b8feb — OBS-62: what a hero says aloud is added to the table log when nobody answers it
- e5034d48311bc22079174965b58199904c878ab4 — Triage list and roadmap: fight speech and the tap-to-aim map

Next block baseline: `e5034d48311bc22079174965b58199904c878ab4`.

The commit writing this block remains pending for capture in the next block. This block is still open: the work session had not ended when it was written, and it is shorter than six hours.

## 2026-10-13T00:43:37-04:00 to 2026-10-13T06:39:44-04:00

Range: dccea92ccebc34f586ea66f50ed9f9f12d1ef3a2..07ac688e3ee33f0235d00fb90c6624045db5c9d8

- 16819357776702321025bc389e29d44ad79d0420 — CRE-07, OBS-06: form text no longer shows under the confirm bar
- 98ba2bf2189669a2fb299cd6fb7ec5f4a723b50a — TVX-04, OBS-12: the scene title greets the scene, then leaves
- 209c7cd6162373b8b6afcc0e63c1dafbedb193f2 — END-03, OBS-54: the health strip is hidden under the end card
- ad9572a33b267a2bd45ce2388f7ddb287d35fed6 — OBS-44: hit point number stays readable at the edge of the bar's fill
- 49704baf8c0fba419818aff75a82194839f99e86 — CRE-06, OBS-01, OBS-09: a local-only game offers no QR code or address
- 283a76d64bb61219043896751dd7f787d4fff86c — OBS-33, SYN-06: the redraw waits behind the finishing blow
- c342181f213a9efb29a559b7fc25630476f5feef — OBS-36, FGT-03: the table log words a graze, a shot and a hero's move correctly
- 1026cc4ad8c4a9ae1afe8f9847e01daeb6cfc6ca — OBS-43, FGT-06: attack options are ordered best plain choice first
- c90814b647439c207a4ef8796101cd41e1ca0e7b — OBS-35, OBS-43, OBS-45: phone fight panel wording
- b787a80851dac1433ff236d0812637ceed7db191 — OBS-11: the narrator's box clears before the speaker's line appears
- 399e137991aad9dc0ca7c6a258ed27defd322c2b — Triage list: mark the first hand-play fixes and record the causes found
- 631ca1ebd4383eee4d5a1566ac95daa5552fd552 — OBS-55: the ending no longer asks for music that was never recorded
- deb37c2e98a84be7b6d626bf13029705c715368b — OBS-32, SYN-04: a heal during a fight survives the TV's catch-up
- c05f53c7d07fe240062ce0104839cfacfafbc4b4 — OBS-34, SYN-03: the phone's roll cards wait for the TV
- c4d94432734f1e939a165620095855e8bfa1d679 — OBS-36, OBS-51: the phone's table log keeps actions from its first view
- 79388033fede371c558558045ca89d29d2442686 — OBS-38: a creature with no language gets no spoken fight lines
- 847473bec02e48d58e4e99cd05d182d4a87eb29e — OBS-25, STO-09: a character's reply is told what is happening in the scene
- 0ac1d6710370749f7b203b3f58630b4e00a877bd — OBS-47: the victory card drops 'Awake' and shows the patron's line
- dd7954088ce5d3174ed90ce46687a978f4394098 — OBS-19, OBS-21, OBS-05: the phone composer says what it does
- eca342df2fb1eb5625612c39b89d6d518a268462 — OBS-13: a speech bubble stays paired with the picture on screen
- d62a3020d269186ae05ba80ac04be9a914e2b81b — DEV: the browser-side test build compiles again
- 70a9d60834130f6f3940667aee1862fd6257292f — CRE-03, OBS-03, OBS-05, OBS-15: player wording on the creation form and hero sheet
- 30ecf8b201d5602003b04fb2bb0114ea94e0ebfd — Triage list: mark the second batch of hand-play fixes
- 37f678d5a365a1f4e313f6c249ddf96937600cbc — SYN-01, SYN-03: opening enemy turns wait while the battlefield is still loading
- ef7747de75f1248dd078b353b321d887f3218dd4 — OBS-51: an action's log line keeps its place ahead of what followed it
- 06b4e213277225161d51a968f599f2480d74abc2 — OBS-14: the phone story card shows the newest reply, once
- ea9430a9ccedacb9a758211ddbb526f5dff30725 — OBS-52, STO-06: an ending does not repeat an earlier scene's sentence
- 9f26d62ae85b8fe695b7b28ab1349843a0774f47 — OBS-08: the tie rule names 'the enemy', not one adventure's bandit
- 431f24650f0754a6054ebe736fe6b62f689ebf8f — Triage list: mark the third batch of hand-play fixes
- 876d2fdef8e3942bce2b2aebe88a24e89a54b798 — HNT-26 (part): a mover paused on an ally's square no longer refuses the fight
- 0f97c59d7ac601965311421d38a2c52a726f238d — OBS-57: the server log records turns, heals, endings and story steps
- 7218c949ae93da94da5bb104b5d710df8c3127ec — OBS-10, FLO-08: the opening narration is not replayed when the picture refreshes
- f0a14bf48d65032d533e3554a6263790e2cd4746 — REV-03: a heal that follows a fresh blow on the same hero is staged after it
- 1a66b6be4fc35a3105bd2f37b0c33437776f8404 — REV-05: the picture setting is checked before the session is admitted
- 4852c21d395e3f7eaa4f7cca823142f0efa69344 — REV-07: scanned close-ups are fitted at the push-in the shot will use
- a6efb1374852a5c8ace36db6d7151af8226112d3 — REV-09: cleaned model text may not start with a list hyphen
- 14fc1fee5e5157d1cb4e44475390cd938aa47fc6 — REV-02, SES-05: story text that arrived before the deadline is kept
- ab0fc916e5885358664059371190bc98664035c0 — REV-04: a typed line in the lower strip closes before the reply's bubble opens
- d44deca02257c4214b6ae89637de84c03b69c016 — REV-06: the dice clip is a still under reduced motion
- 1cb72de375f801a056702ef0bfc4033be1132af4 — REV-08, OBS-44: the TV shows the rules note; the phone's fight controls are laid out
- 2d76c3e641730031df639b581c7ca85ffe1fdddc — REV-01: a rejected fight action does not leave the phone waiting
- 3042d02f408709fdf1604ac4dd64549d4c8a0dce — Triage list: mark the fourth batch of fixes
- a0ae78d60adf800a189582f13988f239aa5afa63 — OBS-46, PHN-03: the rules note for a fight reads as plain sentences
- 585d88ea5ac383b4f1711451d364323308d8c8c0 — REV-10: the play-and-record check presses only story choices
- 87950360d810d80d637de76f912908868ea897c3 — OBS-27: the fight's introduction is told before the first blow
- b2f7239f952d665ea3187070192b9419573b8b5b — SES-03: a refused action tells the player, briefly; creation page heading
- 807201f440ffdaf4f90d164641b3ef13d12d4429 — Triage list: mark the fifth batch and the items that need a design decision
- a98723ca30aea4779a74d2fa961b06c75f92ff0b — Roadmap: mark the hand-played session's items
- 270548ad6cfc1b5f9b9a6f57c9677bb7ecf31fb0 — Fix: the phone's waiting page draws for a local-only game
- ce75ec385ac63560fe454dc8f308be4d9a037427 — Fix: the phone's story screen draws again
- 134d711b4389c65b4a0bba169282e567afe81cdb — OBS-20, PHN-08: the phone's fight controls are updated in place
- a70bec667b5eee4a0378883159e38384bd63faa1 — OBS-34: at a fight's start the phone shows no roll the TV has not shown
- 918cdee31ba89a3401c0e8dcc16ea2f22cda5721 — Triage list: results read back from the running pages, two regressions noted, three new rows
- 1b5a67d302fd42900b4e26140c971a9b12dae2d3 — END-01 tests: the defeat text opens with the fight
- 7e524f80d9dab444bd5f2012bd7eef5fdd3079c3 — END-01: the defeat screen says what the party fought and who fell
- 761b5356bab4cb0cb20fe9e620e382e9001320a2 — OBS-58: a crashed game can be restarted on its database
- da21f17b9dd22e9bcde08ce22f5bbf4bfc626a88 — OBS-15, OBS-59: hero cards and the creation form use player wording
- aa982f700f5482caebaca5d8bac9480a30652a61 — OBS-60: the server log is in order at a fight's start and records the beginning
- 2cde9ae0ed938eb27b9bb4f847037acac71a5987 — OBS-02, CRE-04: the phone's join and waiting pages use the adventure's own place picture
- 4fc941ef970d40a74da156918265ed51126adcaa — OBS-40, FPX-07: the finishing-blow banner is kept for the blow that ends the fight
- af39b8bb8fd7451826d6ca6526c63220ce8438ed — OBS-39, FPX-09: a dead enemy keeps one mark, and it is not drawn over other figures or the health cards
- 00c6078571f6b7877cedff1bb0ce6bc29de40f89 — HNT-26: fights with three or more enemies were refused at the start
- a7673dd5f8f4dca7a47094350e129a68bddba143 — Fix: actions are accepted again (storage query keeps its lease column)
- 009bb09f4ff2dbf2d609d6f3e845faf7c71db736 — STO-10: a reply that draws on a hero's private clue stays off the TV
- 268e0180f0ff7bba48ccc6dbeeabb6b512961141 — Triage list: sixth batch, the fight-start bug closed, results read back from running pages
- 182fad8a3a0d52f8119baaa203d54a088ba2da8f — flow-a3 1: offered action kinds come from the session machine
- 9f58bedfaa428127c88f40b0f14c0ba0acc71f4e — OBS-45, OBS-56, OBS-02: small wording on the phone
- 6a013ebd93ce0d358cc7526bc6af8ff37cc37d57 — TVX-05: a heal's caption is brief and says what was regained
- a27da6471d32257b1986031da71650c0a30fbcea — OBS-41: floating fight text stays inside the screen
- 5067cda1d3db2f19679dcf7bb5d34b3d22107c54 — OBS-42: one die per d20, shown beside the attack card
- 5272a1755b12771967b2afe5dde531201b429a95 — Start-up retries the adventure database connection
- 8a9fe3cb9c58dcd52745bff2193514ca461cc2c7 — OBS-18, FLO-06: offer labels stay actions; the model no longer rewrites them into titles
- f81314b66f55cb5febe4df2ddcc24bb64a7abb45 — Triage list: seventh batch
- 8abe71b6205909a7070a559c49629a5a477286ae — Triage list: correct one row, add the start-up connection row
- 3d6eaa6b4476f36d5746fb2e5a3b06f10e0ce1fb — Triage list: seven faults from the second review of the fixes
- f3e9f99e6b31f394650a4f809d81bdc28bce27b3 — flow-a3 2 / OBS-48: the short rest is an Aftermath event, once per aftermath, only while a hero regains
- 05e96ab26ce10861a83b672b455f3e0d86781599 — REV-11: a speech bubble follows its speaker when the same picture gets a new layout
- 8309c3b1d5684adfd90f7119c64806d261965ad8 — REV-12: kept fight controls are bound again on every redraw and follow the refreshed offer
- 7726562898a13669fc8ecd06c77e48dcbbc715c8 — Phone fight panel: the button rows apply again
- 8b538a8256b0d38809e1ec751870bf64e5e46635 — REV-14: a character's line stays in the phone log during a fight, and the story card ignores the previous scene's reply
- fc5f7d6cc7c58a9b9a9c25390ffecb8b72adc864 — REV-16, REV-17: the rules note is for the phones only, and every disclosed gap reads as a sentence
- e62c349d8f825791f75a46c3811794725e50cda9 — flow-a3 3: the fight and the conversation are entered only through the session machine, and every staged outcome is checked against it
- aabe35a9fb9263acfcd4cdabe0ea25bc8202d26a — Triage list: second-review fixes, the short rest, and the state machine's third step
- 8ef03800d212162bb0579a132736c6a67c4842ca — PHN-01: the phone moves by tapping a map of the fight
- 523a00b8d27dfefb193e71a31075a5e86820f4b2 — The session machine's transitions and refusals are written to the server log
- 953f1462e52b41c419c48f5381e14854292f7bf0 — REV-19: the developer command line keeps its seats when the server restarts on the same game
- a30f6295d8214f9755a03b60e79ac1315d8c2525 — FGT-02: damage dice are kept, sent and logged
- 397e6e3d878eb71467a2ee2af91c81c44be5efef — OBS-22: a threat cools a character toward the hero before the reply is written
- 99f570030a5008e591a1997fa764fc311e0632a5 — OBS-43: the attack list has one entry per weapon and target; mastery and Savage Attacker are their own choices
- af3b71bb8b142c30f0b17d2614365ff5a76b2139 — REV-13: the page a phone sees before joining shows the adventure's own place
- 1e2bd33edd6b14d372ed0319027dec92c4ae58fa — OBS-53: the end card no longer promises a control that does not exist
- 07ac688e3ee33f0235d00fb90c6624045db5c9d8 — Triage list and roadmap: eighth batch (state-machine log, damage dice, attack list, move map, seats after restart)

Next block baseline: `07ac688e3ee33f0235d00fb90c6624045db5c9d8`.

## 2026-10-12T18:31:36-04:00 to 2026-10-13T00:25:32-04:00

Range: 558654d38a308ef898da618ce1dbe9731a8bcafc..dccea92ccebc34f586ea66f50ed9f9f12d1ef3a2

- c400f956cb804ee52a047ab08749cf9f08e821a7 — Record the 2026-10-12 afternoon block: the play-session work in progress
- ed8bda033eef4c3afc51de0ab6dff34a492e8a21 — WIP baseline (compiles, not verified) before the bug-fix campaign
- f0358ee3c57f02c0ffcd499d9a0a9a6d575ab9f1 — Support: make the lib test build compile again (directed-plate test)
- 8a59a71fad1c74a555c6ac7e4e0989660c496f94 — Support: implement report_presented in the view-revision peer fixture
- 301391eac3f86bfcf240930d5beb2866781f06c9 — CRE-04, END-02: neutral join page; phone shows a clear end state
- 8fa68c82743854ffa942289b7a91fffe51fef79c — PHN-05: show the attack-recovery control only when an attack is unconfirmed
- 3720b367676f576248f909941830330a03f0cf99 — END-03, TVX-03, TVX-04: scene titles and a clean end card on the TV
- edece581731289d89974217fdaca9b18fae65cae — CRE-02, CRE-07: memorable-detail field usable; form clears the confirm bar
- a252a2244a543b302415b6439b7dcda6b96d12f8 — PHN-04, PHN-08: composer labels say what they do; talk buttons stay mounted
- 4c7e69bb2cf9e38701b47fa6d80ae73eb07a9d31 — TVX-01 (part): the typed line leaves before the reply's bubble enters
- dc17a41ef4fbcdb7e4bacb829ffdc8351020c95f — AUD-04: a large centred prompt while the TV's sound is off
- 7ecd7f957372a963f7c9b0dd6a62220fdd6653f2 — PIC-03: picture refreshes let poses move on
- 97f9d1eedf2210b70feab823252fd498cf4d8fc6 — SES-11: battle scans default to level of detail 1
- e8a800f5c567d23eab90c562537ecf0ed70b5acb — CRE-01 (part): a group with one option is pre-selected and submitted as a fact
- 0a9436f55890800233a76225d5c951fedd201f13 — DEV-05: whole-game play-and-record browser check
- e73f496a8f94860a8bd02519473342f9cbf2e7ba — Mark fixed and part-fixed items; add the code-review findings to the triage list
- 65ff23cf1aa0bc0f126aafcc675d7a40e33f1638 — Support: refusal detail on REFUSAL and UNAVAILABLE lines
- d495f61be1febfb6b15242f90cef1dc15e9f0fda — Support: name the refusing step on the fight-start and enemy-turn paths
- 5cc1d7618e05311f821a480f3fa703b3b213b5c5 — SYN-timer (WIP, not seen in a browser): the fight's pacing no longer waits for ever on a silent display
- ffed4a489c9b139f09fba9ae839f4b53ca1a7b42 — SES-05 (WIP, not verified against the live model): start-up story text in small groups with retries
- 5abd72e4d98beccf4a582acfb1c81c4e52351df4 — HNT-01, SES-02: a fight starts whatever order the heroes were confirmed in
- 4abbe0f23e936eda71143cb47a86e3c51afda9f4 — HNT-06: a healed figure can act again on the TV
- 67b9586629a05e28100912eb3670557679147d9f — FLO-06: ending titles are quoted in the log, not conjugated
- dce149caf01f4e4121aa8e6645f68cce4cafcd87 — PIC-08: the opening picture is requested once
- 0ad7d6712d1d2e4f7b397e477c092288570cd7e8 — PHN-07: phone hero portrait shows the face; fight status line is readable
- 6b5c6914eb1f112dab78f457670a3334678b33d0 — CRE-05, CRE-06: the TV lobby says what is happening and never prints a loopback address
- e995a874f7d0851ad12970b1e87f50ab3c9b381a — AUD-01: music comes back when a line is only lingering on screen
- cafd68cee75d6ab6aeffc2d4e76c332c4eff256a — HNT-03: a stale attack command is refused on the simple combat path
- a1b3e2510bd42cac0c5ec625cfd4a30c2d564e40 — TVX-02: a hero's typed line is anchored to that hero
- 1d664bd794651d4ad37d7917fe16e7b23be54ec3 — CRE-01: a single-option creation group reads as a fact
- 0761a5b1185cd590a98445f0e1bfddb3c29833a6 — SYN-05, PHN-02, PHN-05: the phone shows a spent turn as spent, and death saves
- 307c2b4c02c4fe2e80a768a219aa80440bd9f5f4 — AUD-04 (follow-up): the sound prompt stays in the lobby and covers nothing
- 126bec7d26f11ce61207a239826794dc5443f99d — Mark the round-2 fixes in the triage list and the roadmap
- 30a2551bce429138d4e74d8a9015e0b8da32ae34 — Triage list: add the second pass of code-review findings
- 8d5425b2dff3ef6df5ec25b2e09985df2fa159b0 — SYN-01, SYN-02: the TV queues every fight beat once, by its server sequence
- 0d8934fc944b4126e1fd5b63ceb3048d0d9d7c7d — FPX-01: a presented roll plays its tumbling clip
- 0bf723707af46bf63d4db1748e79545c092f290a — SYN-04: a heal reaches the TV's health card with its beat, not before
- 129547c8fe8a9f4a47fecf553ec2842954fcad41 — HNT-17: a catch-up no longer erases a pending scene change on the TV
- a470d5e1e1975e3d0b0f9759a3718206d4cd076c — HNT-07: missing story-text slots are asked for again
- 33b0ba925a0bb911dfe3d3e50fea57cb242eaf02 — HNT-10: a lost session no longer spins on an expired heartbeat
- 1222ca161e6c53dfc0452e9868214751a6710120 — HNT-15: cleaned-up model text must keep its words and carry no Markdown
- 0f5b6959130e9eda56b4001b36da7ff97e3ea8c2 — HNT-11: served scan and lobby-video files must be inside their real folder
- 5e97f9790352a4a295bf55ddfcdbbb5fa01cdc96 — HNT-21: scene lighting matches whole words; a valid library scene keeps its picture
- 224b74f7b43ae09452e0080ee2ce93976dd06528 — HNT-18: a defeat scene with dialogue is not labelled a victory
- 4570a60e3feaccee81d7ec2ad932b979fb6744af — SYN-06: the finale music waits for the last fight beat to be shown
- 7526b4d8686ec60bd09922d88f6606480b2441da — DEV-01: dev health needs no seat; read commands work on browser-started sessions
- dc9c81f500bc3eb3343184ab4bd6a3fd4325cc42 — HNT-22: an oversized cached picture is replaced, not served as missing
- 6dcfb0e17218f993c13d716021092e20a0c88dc0 — HNT-23: a speech-intent loader is cleared when its line closes off the fight screen
- d4246c48a1212d022bdfdb98bf308ec5210a966f — STO-08: the phone shows a private clue once, not on every later screen
- d8e4a5f07afc30d387ffb1c1e9424c8cdb500c32 — HNT-13: push-to-talk audio is dropped when the view it was recorded under has gone
- 7d0f493d9e6d6d41339166f03cf076f0fcc79756 — SES-08: a start-up that fails after admission releases its session
- c64fe4aed3618bef41d7bcd4b30c1ac9a7db3462 — Tests: compare fight outcomes without their view sequence numbers
- cd92d25e48fcaf2e27940cfdd0d7a4c249c19c9b — HNT-05: a wolf's or mastiff's bite knocks prone only on a failed Strength save
- 327e45c8b41b06827284035aecbdaa8043c6c3dd — Mark the round-3 fixes in the triage list and the roadmap
- 7a3d50541ea0741320a76c4a937c2d06994ab296 — FPX-02: close-up camera poses are checked against the scene's occupancy
- 7e6c6e19127d9d8001ce4e3237f7481d245bbd5f — HNT-16: duplicate speaker names in a content pack are refused
- c813ce70dc88d7437421c43a6e676a61d41014c1 — HNT-14: cancelling a speech upload aborts the request itself
- e47c1a32a32454563bd1869fc03302203ba5e98c — HNT-12: a stale End turn (or any stale combat action) is refused on the simple combat path
- 0e8e4a1e05758f540eb71d9be563bee93e68e0c0 — HNT-02, HNT-09: restored moves obey the corner rule; thrown weapons land and can be picked up
- 78771c3d9f104acd5ec5637230671f7af3010c4d — Mark the round-4 fixes in the triage list
- 1817d9e791df9119c766779b5a2e5cc2aed0261c — SES-01: a refused command no longer kills the room
- 9f4f1ffaebf5fcacf1a1de9fb1227361461de6c6 — SYN-09 (part): downed combatants in the turn strip are named and marked
- 80f4bb81b0c21e8d22e113fcae26ab9db4d56168 — HNT-19: scan level-of-detail ranges are checked against the chunk's record count
- b0f0eb46b4764bd3e7198dcc0cce13997554822b — HNT-24: a dice folder setting that is not valid Unicode is refused at start-up
- ed7d78bb0234290ed469c9e2027bb8aa61095116 — HNT-20 (part): the browser's WebSocket connection set-up times out after ten seconds
- 5b9700c7abc146baab73a33d9389b02c71cf822b — PHN-03, PHN-07: phone fight panel shows resources as chips and folds the rules note away
- 233ac51aed29fbd7fad059e0e0f2d69395f0ff03 — END-03 (part): the end card waits for the last line to close
- 56b69c72d9bf1a24d3609b543e2f9ab33cc9f597 — SES-07, HNT-20: choices are disabled while a request is in flight; join retries are bounded
- c9ab22ab6ff47d0128dfaeacac1d508503682f84 — Mark the round-5 fixes and the dead-room fix in the triage list
- 3b05752a83dd248db55946751146c224655111c2 — AUD-02: a narration longer than the voice limit is spoken in parts
- a44e30b543cc6eabd053bc7f8596e741ef8f4a97 — CRE-06 (phone): the waiting page does not offer a loopback link to share
- b3f740ee73ff2d83a85df29fe4bbb06d172d6b33 — PIC-03 (follow-up): drop the test assertion the new refresh wording made obsolete
- 897c4c6ced7e315ad8f2dedc61edb6975ef57936 — Triage list: add the independent review of tonight's fixes
- b4d7f43283d6bcad9910b4c36b1a294e61d36ed3 — SYN-03: a beat held for the battlefield entrance is not presented
- da6dc50a9e5804fc3b14be171c91ed902dbf3b0d — Support: the forward session state machine, as a gate in front of staging
- ebc63886947ea69c0c865e5a91c1a1f293d26b3b — Triage list: closing state of the 2026-10-12 bug-fix session
- 6d4ab2f703693d60c1b6211a3f49f87eee21253d — Triage list: record the full test-suite result at the end of the session
- dccea92ccebc34f586ea66f50ed9f9f12d1ef3a2 — Triage list: findings from the hand-played session (room KESEZA)

Next block baseline: `dccea92ccebc34f586ea66f50ed9f9f12d1ef3a2`.

## 2026-10-12T12:08:54-04:00 to 2026-10-12T18:31:22-04:00

Range: 2994d1bff06b11de6863b77cd1e5851e91cffbcd..558654d38a308ef898da618ce1dbe9731a8bcafc

- de32f94cce016b7d3e5a7a1512cb5632056aa573 — Record the closing block: leftover tooling merges and the bug notes
- 558654d38a308ef898da618ce1dbe9731a8bcafc — WIP (compiles, not verified): Windows port, dialogue, fight sync, dice video, music, victory screen, dev control CLI

## 2026-10-12T11:28:38-04:00 to 2026-10-12T12:08:54-04:00

Range: 22ba05f61230a46765695aee52b6b800d49718e7..2994d1bff06b11de6863b77cd1e5851e91cffbcd

- aecb8f5101374fe3a0221e9a8de4b16b5bf09bd8 — Record the closing integration block and the final merges in the hand-off notes
- 4e1c771cbed5c34da13b2a8dc22452bf23f86c37 — WIP (not green): TV layout check (PLAY-V14 M1), overlap, covered, clipped, ellipsis and TV-safe checks over scripted TV screens; scenarios lobby, story, fight partly verified
- 5afc44a34465c3a0d5e721f8611b5c7e4f427026 — Merge branch 'claude/playable-20261011' into worktree-agent-a9531e4e2a6599b86
- fd7c7714ba298d27f272c910f6cdbba92a8a2dfc — Merge the TV layout check tooling (PLAY-V14 M1, work in progress): overlap, covered, clipped and ellipsis checks for the display
- 0afbaea272a7a0f2b4e4e263f297cd0652bb5d06 — WIP (not green): native real-scan figure visibility test (CPU copy of the splat blend over every cell, level and shot); written and compiling, never run to completion, thresholds unvalidated
- 24bc0fe3858dbdeed056bb11afd3dc2aab1ba6f2 — Merge branch 'claude/playable-20261011' into worktree-agent-a8ccec3abe79264ce
- e1c4bab33c5cd944c396574af40fc5131418b42d — Merge the real-scan figure visibility test (PLAY-S03, work in progress)
- 2994d1bff06b11de6863b77cd1e5851e91cffbcd — Bug notes for main from the last live playthrough; ignore the unvalidated scan visibility test

Next block baseline: `2994d1bff06b11de6863b77cd1e5851e91cffbcd`.

This block closes the day's work on `main`; it is shorter than six hours.

## 2026-10-12T10:33:51-04:00 to 2026-10-12T11:28:38-04:00

Range: b161111268f5c9a600711ce5ca0d6522cb5a220e..22ba05f61230a46765695aee52b6b800d49718e7

- 4a24a788a1015d93150c646f496653d572e65d73 — Record the integration block for the owner-review merges (fight endings, table settings, toggle to talk, home screen, establishing shots, fight staging, battle-scene slice)
- d7c6ffd8b47745aca61086e1c998e41426a0321f — Hand-off notes for the playable-game session and merged tasks moved to review in the queue
- 77caa61f4ed81eb7e8fd994ca3a37fa6e6f98aa3 — Measure the home loop's joins every frame, and give the flight wait a longer bound (PLAY-V10 pair prep)
- 5066fa7381d55b614e8a7dc58cbedf84940068ce — Merge the home-loop join measurement and a longer wait bound for the video tests (PLAY-V10 follow-up)
- b42a844064bec891fe3ea383ab6787fbfbb2b0a5 — Draw a fight's closing scenes as story scenes, and offer the way out of a settled defeat
- 236b05778b9da62d3db01795553f1899ae1804d1 — Merge the fight-ending fix: a fight's closing scenes draw as story scenes and reach the end card; a settled defeat offers its way out (PLAY-E04)
- 282942dd4e370f0ec4b372f4d5cce82522d9e7a0 — Level of detail: the chosen level is drawn complete out to as far as the splat budget allows, then steps coarser with distance (no thinner ring just past the play area); level 1 is the second best on disk
- ebc5bdae2459faac409fd0e14a6bcf06aaf32d38 — Resting camera keeps a clear line from the lens to every figure and the field: scan occupancy in the scene file (authored by the splat_occupancy example), the solve raises or turns the camera rather than looking through trunks and foliage
- 6dbbbb047559e6d97fa749161900740ebf9a60b0 — The TV draws no cell grid by default: no borders, reachable tint, blocked marks or side rings; a thin ring under the acting figure, the target ring and contact shadows stay; DF_GAMEPLAY_BATTLE_GRID=on|off and preview &grid=1 turn the hairline grid back on
- 881297e8b82c0dc2bacd8a6406f0f016787d3379 — Merge the battle-scene follow-ups: no grid on the TV by default, the chosen splat level drawn complete, a camera line clear of scan geometry (PLAY-S03)
- 6767bc9a010762d15b070dd4ba76b6167b23b8eb — Show a plate as soon as its picture lands with the predicted layout and measure the heads afterwards; raise the lower third clear of the choice chips (PLAY-V12)
- 44c29e9e113a632506e67d2036ea6fb3aff65165 — Merge branch 'claude/playable-20261011' into worktree-agent-a0d8e630308b47719
- c16d6c60b6b67f88109015746c6189b64c1080e7 — Merge the scene-plate follow-up: a plate shows as soon as its picture lands and the lower third sits higher (PLAY-V12)
- 445ff0a87f029de5a2e3a5448ba37536804f54cf — Cue stream waits for the battlefield; unheld figures stand where the newest view puts them; card waits for the walk; browser checks (PLAY-B03)
- 4d8f2edaf812c1c9206b580cbd3e0871ac70527a — Merge branch 'claude/playable-20261011' into worktree-agent-a68fb704e2220053d
- cfa28f7655ebee3ac3afab0df8da2f2d54c923d3 — Merge fight staging slice two: the director waits for the battlefield, no snap-back, the card waits for the walk (PLAY-B03)
- 6456c3bbe890b307beac47ee7382d187ce2d33f7 — Show the dying hero's saves and make the post-fight advance work; add the independent rules auditor, audit fields, Kobold sunlight and thrown dagger, creature feature table and coverage matrix (PLAY-R01)
- 22ba05f61230a46765695aee52b6b800d49718e7 — Merge strict fight rules: audited movement, cover, roll modes and timed death saves on the table log (PLAY-R02)

Next block baseline: `22ba05f61230a46765695aee52b6b800d49718e7`.

This block closes the work session; it is shorter than six hours.

## 2026-10-12T08:11:26-04:00 to 2026-10-12T10:33:51-04:00

Range: c5af1e5418d5e2ae8feb105da955d7ed381f1bd3..b161111268f5c9a600711ce5ca0d6522cb5a220e

- a6b508487b84182b5b237ace40d71ca83ae22d8e — End every fight chapter with a resolution, an epilogue and an end card
- ec4eed30d2ec6b6735fd4b4d8f021518dac8310f — Record the eight-branch integration block and queue the tasks from the owner's live review
- e8eb3c9697a28380a8edf396f56c7816b223c5ed — Queue the twelve tasks dispatched from the owner's live review
- b17a889e62ed1eefe846ef7fa9b111f4f92c58b5 — Merge branch 'claude/playable-20261011' into worktree-agent-abe2121761b0d618f
- e31279ff334e5d92d68d2b3a2511ce56e2e2212f — Merge fight endings: every fight chapter reaches a resolution, an epilogue and an end card per outcome (PLAY-E04, first milestone)
- 5358e24585fc67a045722a166922e9d00e681030 — PLAY-U02 M1: table setting for the choice chips, changed from a phone
- 81ed9dce06f20fb6e90263089e0aa02c9d5435a9 — Merge the table setting that hides or shows the choice chips on the TV, changed from any phone (PLAY-U02, first milestone)
- 10d8afc432c41ea9a4bcb27e25f68fd609fc58e4 — Toggle to talk: one tap starts, the next tap stops
- f3ee2f6d663c64b290f46feef7ad9f44f3872533 — Merge toggle to talk: tap once to start listening and again to stop, with listening ended by typing, a hidden page or a lost connection (PLAY-U03)
- 6f2283623ad15ddb97f831c48fd35a98a142612b — Compose the TV home screen as one fixed layout and drop the per-picture box placement (PLAY-V11)
- a3032774b828dcd4d0569e42221530750024bcde — Merge claude/playable-20261011 into PLAY-V11
- 28b814a42149a21c9a1211738373193cbd8c1a1d — Merge the composed TV home screen: one fixed, aligned title-screen layout for every place (PLAY-V11)
- 56b5fd1278e1588bf0a142bc2c98578d714ce2c7 — Open every story scene on an establishing shot, never draw the cut-out row while a plate is on its way, and ask for the opening plate in the lobby (PLAY-V12)
- 2f89e2d366483b5e053e9cd812f7adf753a8a65f — Merge branch 'claude/playable-20261011' into worktree-agent-a0d8e630308b47719
- df6be861b8c527f20a9f8b48acd8ec46a6214155 — Merge scenes that open on an establishing shot: no cut-out row while a plate is pending, the opening plate requested in the lobby, plates made ahead across a fight, a journey and the ending (PLAY-V12, first slice)
- e1a2d26d6d99dac6580bfa748565703cc1c998ab — Stage enemy turns in the server's order; speech, one sting, damage type, test fights, appearance list, current creation offer (PLAY-B03)
- eabb0ed8121f286291dd44b70cfd61db42d08a31 — Merge branch 'claude/playable-20261011' into worktree-agent-a68fb704e2220053d
- 0b8dafa5cf4157abc16a5da8d2d938f98e534524 — Merge fight staging in server order: walk before the hit, labels that follow the beats, the Opportunity Attack prompt, named damage with its type, speech over the speaking figure, one sting, test fights against one to four enemies, the stale creation offer fixed (PLAY-B03, first slice)
- 7dfafa9d5c830dba5e181c73db7f6c2b4d6654ec — Grid: hairline cell borders without glow, the reachable region as a faint tint with one thin outline, targets and the acting figure as thin rings; preview &reach and &beat=rest
- 1f321e8ec4afdf74cbaf777e07aab9b6ff687993 — Figures are never hidden by scan splats beside or behind them (faint ghost where geometry truly stands in front); the camera rests on a solved wide three-quarter shot with a short lean at the start of a turn; the tilt-shift blur only during focus pulls
- 2c57fbceb99ed173213b3b2a8254867ea0ef831c — Merge branch 'claude/playable-20261011' into worktree-agent-a8ccec3abe79264ce
- b161111268f5c9a600711ce5ca0d6522cb5a220e — Merge the battle-scene slice: hairline grid with the reachable region as one faint outlined tint, figures never hidden by scan splats beside or behind them, a solved wide resting camera (PLAY-S03, first slice)

Next block baseline: `b161111268f5c9a600711ce5ca0d6522cb5a220e`.

## 2026-10-12T04:33:02-04:00 to 2026-10-12T08:11:26-04:00

Range: 5310dcf601c50b60ecf17c3d297d524a3bf65029..c5af1e5418d5e2ae8feb105da955d7ed381f1bd3

- 6bd89b11fc7c902eeb2b7432355669e57910c151 — Record the changelog blocks for the playable integration branch through 5310dcf
- 8af22ffcff82f734d06a35c514e7dcea0c2b7ba8 — Queue the join QR, NPC conversation, investigation and ending, scene plates, tactical live fixes, scan layouts and battlefield health cues
- 572c48b831d92aa617c729410cf7207c84de4221 — Add just-in-time scene plates: shot director, plate prompt, party sheet and plate requests (PLAY-V09 M1)
- 2b24277418f17f284522102dac9c6486e01409f9 — Show the scene plate on the display with bubbles beside the speaker's head (PLAY-V09 M2)
- 43482ce4207e4245f1098dca3334a63c6bffc3ec — Tune the plate recipe, make plate edits reach the display and request the current plate first (PLAY-V09 M3)
- 86ff52e855f0be53748fb2e09a1fcbab4ffa2939 — Merge the integration branch into the PLAY-V09 plates
- 522d67ba51f721c93535c574b216346c8c1bbc7d — Merge composed scene plates: one photographic plate per story scene with the bubble beside the speaker's head (PLAY-V09 milestones 1 and 2)
- 12f4debacd827a4276ea1c625c6460c385ecb376 — Measure where the speaker's head really is in each plate, and tune head and hero heights (PLAY-V09 M3)
- 11ad86a49557ed8019f6b9467b2b7cd39f988cfb — Merge scene plates milestone 3: a tuned recipe, the speaker's head measured in each finished plate, the current plate requested first (PLAY-V09)
- 130ff9e53f43c90d1766d9f77559aa12d543d21b — End peaceful chapters with a resolution, an epilogue and an end card
- 82ba3e9868ef45eecca9a4cc2897c0af14607d95 — Show the end card and accept the resolution the phone lists
- df65a3ac18c3b38acbe99d43d7e27e207746ec0f — Conjugate table labels correctly and put the contact on stage in script scenes
- 3d4bd93ba182bcb09745e4b10b7b1f7af90f2b76 — Merge the peaceful adventure ending: resolution, epilogue and an end card for mystery and parley chapters (PLAY-E03, in progress)
- 58c221a7eb658526389ea3cda1d74149fe2b56fc — Turn second-person labels into the third person in the table log
- ee702920997eaae9aabbbd306956dc34fc1ef69e — Format the third-person table log change
- 77200fdcf62420a660295b1339b9b6497bcffb36 — Draw the adventure's end card on the TV above the scene
- 3c6abeabafeea2ad0acb180e3400a56a32c04b50 — Merge the TV end card and third-person table labels (PLAY-E03, fight endings still open)
- a807a06998f5c91e0d1cd8258bc4a53878f6ae70 — PLAY-H01 attempt 2: health cues on the 3D battlefield (plates, variants with cross-fade, hit reaction, tremor, laid-low look), photographic house style
- f53a77f5e98ced0dfd4d7e59dd1cba20a6c56794 — Merge integration 11ad86a: reaction composes with the stage's recoil and hit-stop, plates read the stage variant
- 97a19e7f2824103f009be237a2abddd0a701e38a — Merge integration 3d4bd93 into PLAY-H01 battlefield
- 64d80b6dbf650614f5b5962043f43b14a5b21752 — Battlefield plate face crop wider for slumped variants
- 6fdc4bdcbcc74216fd589ed77f990995124ee254 — Merge health cues on the 3D battlefield: plates, figures and hit reactions follow each hero's state (PLAY-H02)
- 90a2d1e835e92486a10f0f1b3f2e79042b3a6e58 — Show plates without an empty frame, find the heroes' heads, keep the layout beside the plate, draw plates on phones (PLAY-V09 M4)
- 28cb2e4399edd0183006358fa5bb1b4b9443d855 — Merge scene plates milestone 4: no empty stage at handover, hero lines beside the hero, plates on phones, steadier faces (PLAY-V09)
- 6924da0d783cbf779b6e00b9ca7ef86de3f79a0d — Fix archer creation and the acting phone's dropped fight stream (PLAY-T03)
- 1b58ebda67480080a4976a5dfe28168bd3da387b — Merge the archer creation and fight-stream fixes: larger receipts, 64 KiB session messages, refusals logged (PLAY-T03)
- 0535f9ebeb2e36775fdaa841424c822fef98a4e4 — PLAY-N04 M3 and M4 (server): speech-intent bubble and cleaned-up hero line
- d68f4da8c75a7e8fae273147463f762a81d3160b — Merge branch 'claude/playable-20261011' into worktree-agent-a879d6be2836900f0
- 88f8e856a5c412939060f0c246e9f06a6345f558 — PLAY-F06: fight entrance and exit held to the battlefield, voice clips waited for, sound click by event identity
- 821ce584d97e1f0dc761458bf39a9869d8e0a90c — Merge the integration branch (health cues, join_url) into PLAY-F06/N04
- 9a060645420c2e8366fd330f6648630171ccdee8 — PLAY-F06: victory card goes straight from the fight, text kept clear of figures; name/question cleanup fixes; checks
- 47411d06317a7792099680a4e15227bf8fd81d76 — Merge the integration branch (tactical combat) into PLAY-F06/N04: the battle machine stages several outcomes in order, blows are never dropped when the display is behind, restart into a fight enters it, the session view may be as large as one RPC message
- e5de89f4e9e25db7b04e55b0e2ab264a152793e5 — PLAY-F06: tactical fights through the battle machine (blow-only cues, outcomes never dropped, turn reopen), session views may be one RPC message, narration told once per change, chips clear of the narrator box and data-chips off, longer finish cap; first-view and tactical checks
- caddc17dfe5a08c98183e32531de35882777f2a5 — Merge the battle machine on tactical fights: entrance, staged server turns, exit, narration told once, chips can be hidden (PLAY-F06)
- 36c2bcd2284a2a0723138dda486baa9ee4c73713 — Tactical scan scenes: the server stages a forced scene on its own authored layouts, no cosmetic walking
- 82d7eeb4bbc19eb989e8a4d31b1842be2fa70dc0 — Keep action shots within 75 degrees of the scene front, preview shoot demo and story-place diagnostic
- 55d889ef3f1ca5d68d13e22193c1b15974ee6de2 — Delete the reduced-motion switch: motion is never reduced (camera, director, status, stage, figure shaders)
- 5033316664eb5463f950dd4ac7cbe96856658ea3 — Keep a combat view inside the transport message: the attached table log drops its oldest lines until the view fits
- 06e122b8641d4cbae6ffbbacc4c9561cdabca54a — Thinner grid lines: hairline core, narrow halo, fade toward the centre and the border, stronger reachable/target lines
- ed67871f6543d9bf80cfa35d6877f5f6cb6a5834 — Splat level of detail: DF_GAMEPLAY_SPLAT_LOD (default 1, the second tier) and the preview &lod=
- 63273b608121d84f08f5661b61342fd76e2c694f — Fight-loading splash: place, mark and real chunk progress hold until the scan, art and figures are resolved; the stage clock waits behind it, then one fade reveals the scene
- f2b518728ab115a14b46635a4eedbda4ad108268 — Who is speaking: speech bubble anchored to the speaker with a tail and camera ease-in/out; damage text names the attack, holds 2.6 s at rest (3.6 s for critical or knockout) and stacks without overlap
- 9ff5fee7f42c9bbb97970e1a7deaf15cf3cf58ae — Victory and defeat beats: the stage holds the party wide for 6 seconds from the deciding blow, with the sting and the heroes reacting, busy throughout
- a97a8f51da4b7487b36aae6f953ee9699a914fb3 — Preview harness: &heroes=n, &enemies=n and review demos for speech, named damage text, chained turns, victory and defeat; document the full preview syntax
- b7cfac687e78389365b36f69d5cb5034fcf744a3 — Speech bubble: set the SVG tail's class as an attribute (an SVG element's className is read-only and stopped the stage mounting)
- e37d098fcf3697fe15fb57c6a2e209123cf69dc0 — Battlefield marks data-battlefield-busy as the stage starts and stops playing
- ef0657033811062d92eb411d699fbb39c0b205e2 — Speech bubble beside the speaker with its tail to the body's edge; floating results stay between the side plates, attack names go in order per attacker; the party shot after a decided fight is framed tighter
- c83c44aefc06d986e3431ef13fdba866042dcb92 — Hold the party a little closer after a decided fight
- b2730b5e419eec424c40a60917d8e8975b02662f — Clippy: const assertions for the timing constants, scan tier applied to the layer before the load
- 65fb9b007c9fa661ee88cc46459a5bdde62d1c7c — Merge tactical fights on the scans and battle polish: thin grid lines, splat level 1, loading splash, speech bubbles, named damage text, six-second celebration, 1-n preview scenes (PLAY-S02)
- dbd63066426e48fc365e3a770d5068fc0756c3c3 — PLAY-N06: live NPC conversation transcript harness
- b691fada5ced3420a44786f7d84cfe5d32387803 — PLAY-N06: NPC replies answer first, know what they told this hero, and stop padding
- 3bbd8c41f779a79f5423900eb5080b6babf65c64 — PLAY-N06: keep names the scenes say aloud out of the private clue's terms
- 9c8790babab73fe540dbbb07942bf9a4e8d2c550 — Merge NPC replies that answer the question: per-question facts, private clue known to its speaker, reply guards, model-free rule checks (PLAY-N06)
- 95dda536650ac8f4e1d6be709f1efada61a18bae — Make the home screen's loop just in time from its still, served with byte ranges
- 4ba563787e98c61132ace307b54a8e864343b374 — Fade the home loop in over the still and cross-fade it at each wrap
- 5932d5eb051ca263863e60570c576d81e4ddb239 — Wake the home loop from the server's cache and play it on the lobby (PLAY-V10)
- ba8e3d5ca2b33505e938207da488824a1bc042be — Merge the home-screen video loop: a clip made from the lobby still, cross-faded on the TV, with its own budget and setting (PLAY-V10)
- c5af1e5418d5e2ae8feb105da955d7ed381f1bd3 — Re-pin the adventure record hashes after the archer copy and NPC knowledge tables

Next block baseline: `c5af1e5418d5e2ae8feb105da955d7ed381f1bd3`.

## 2026-10-12T03:33:42-04:00 to 2026-10-12T04:33:02-04:00

Range: 9c56992ca60d8049aaa4c230e642a877d2aba43a..5310dcf601c50b60ecf17c3d297d524a3bf65029

- 31cff3f34e26a6b64a9930ea259bd1b4d4f3be35 — Tactical combat in the live game: positions, movement, ranged attacks, reactions, multiple enemies and the archer build (PLAY-T02)
- e460e2e2fde4b0d22833af47d3fba35b23b6443e — Merge tactical combat: server positions, movement, ranged attacks, reactions, several enemies and the archer build (PLAY-T02)
- d43b7e0a65753a1e50ea9dcf08dc7e53dcf8a6e6 — Admit investigation choices and report refusals as typed
- 78b58c030a987242b4a9404d33042ce5d4518960 — Merge the investigation fix: scripted choices reach the journey, a refused action says so plainly, four choice chips show whole (PLAY-E02)
- c2635279996086d60cb49263418867a68f87e82d — Battle feel and attack framing: shake, hit-stop, slow motion, sway, particles, action shots
- 17433e1a17cfec0741f028d05d8944e541e8007a — Battle feel in the post pass and renderer, the page hooks, the story-place title and a quieter village grade
- 1351b78554dbe9a77d61cca1ec9695725637b782 — Attack and finishing shots off the line of action, pans that keep the fighters in view, stronger idle sway
- e6eab66db5d9180043f780fc75f2d8caecac58fc — Action shots stay on the front side of the set
- 0a7facb068d361bdf14f71f1826733396855ddc4 — Document the battle feel preview switches
- a849923fc33656ba7c574ace6d5b8e9df7f15ae1 — Merge battle feel and camera rules: shake, hit-stop, slow-motion finishing blow, sway, particles, and framing that keeps both fighters in view (PLAY-S01, PLAY-F07)
- 6286a345acf999712769b0e409f757012cdc6484 — Merge branch 'claude/playable-20261011' into worktree-agent-a507ceccb18c319e9
- ce718c98025e946ca2e9ba611fd1f2107cad8f01 — PLAY-N05 M2: NPC replies carry a conversation
- 6d2eb7241c1ad6d6fb1dddff6e5adae94fb9705b — Merge NPC conversation memory and pacing: replies lead with the answer, do not repeat themselves, and every speaker knows their side of the errand (PLAY-N05 milestone 2)
- 0c87a8ce3baa18e2b8dde9fe261a9adf7e895491 — Analyse each home painting at runtime into a validated home theme
- fb8c8a189634bdff642979ceec660ddb9665e300 — Merge branch 'claude/playable-20261011' into worktree-agent-a7a373d701ad1f2b2
- b3f975b20455f63a5a150ab0c6ab5b485ea704a1 — Place the themed home screen blocks and mood on the shared display
- e61f1bb2ce1ec2891f2f3c1da051e9fe49bf0810 — Keep home panels opaque and measure text by glyph extent
- ccea1fc83d522c121944d0f63780892dacc7c74b — Merge branch 'claude/playable-20261011' into worktree-agent-a7a373d701ad1f2b2
- b815b76da060c85d0336a281c625c4685b2b11ab — Give the join block room for the real QR and make the theme cache explicit
- 357049ede1a8d3bc4ea6944dab755ad893168950 — Carry the theme into the panels and drift the atmosphere, masked off the blocks
- 5310dcf601c50b60ecf17c3d297d524a3bf65029 — Merge the themed home screen: title, join block and party placed per painting, mood and atmosphere, with the real join QR (PLAY-V05, in progress)

Next block baseline: `5310dcf601c50b60ecf17c3d297d524a3bf65029`.

## 2026-10-11T21:23:37-04:00 to 2026-10-12T03:33:42-04:00

Range: 27e6e917073350e8f7dbb73adbadfff67ff34f56..9c56992ca60d8049aaa4c230e642a877d2aba43a

- 8280b8d517265e511f2370741b6c5f47c8689b2f — Add the battlefield core: camera, grid, director, stage, scene files, splats
- 6cc63aba8c6ee888cde846609ffcf8022773ae67 — Add the WebGPU battlefield backend, HUD and #battle-preview
- 9b6ef66638d204f691eac372937103073c69526e — Add the splat route, notices, combat feed, and tune the battlefield scenes
- 38f914a85b0a3d43208f06e2a7d10b38f1ca5358 — Merge claude/playable-20261011 into the battlefield branch
- 4803cf4a2757dcb2927c59000635289fa0c88496 — Battlefield: cue-driven live adapter, approach/strike split, roll card, figure bounds, lighting
- f0483927dd191e0a8860099d4de3d179dc5ba0ca — Battlefield: soft reduced-motion blink, reveal after art loads, clippy fixes, splat route test
- 02981ad25d45e63aeb74cd5da3cf5cf758dfcd38 — Battlefield: frame-budget ladder skips splat cap without splats, tighter ground, scene tuning
- c51ee69d17c206f074db426f8676193a4503364d — Camera: reduced-motion blink decays from its own peak
- 0546b194fdce4466856dcdca08a2bf9d4b8f7d9b — Merge the Rust WebGPU battlefield: 3D combat stage with Gaussian splat support
- 64f80b60b983e1bc1cf1fbb75ef724580530be24 — Raise the launcher database's connection limit
- 3936ab884353e41dffcd89f15b74ba5afa772ff3 — Add bounded speech input route and hold-to-talk contract (PLAY-N03)
- 3874ced86a3f31e50ffdc152e592fe3aec8f494b — Add the hold-to-talk control to the dialogue panel (PLAY-N03)
- 2830385bb7c2b10480992c02e159236be1e9615c — Document speech input and box the active speech route (PLAY-N03)
- f0464c0553698570b40023f13d66b08fe8a348c7 — Merge hold-to-talk speech input
- f9cc8bc9e5846414f1e302fb84d75363851f624e — Roll NPC dossiers with every generated adventure and persist them in its record
- 28a6e83fc571060387a1ccfe21e4ccd3270da35b — Give NPCs with backstories attitude, trust and in-depth replies
- 3bef1c4b17ae72eefa5f33953a3c8c59fe97636c — Test NPC replies, attitude bounds and persistence; document the dossier play layer
- 63484e991213266767f04a72350f19bf7cd6274f — Merge backstory-guided NPC replies with attitude and trust
- 1df12ab11cb69762aca534680967c9028f626219 — Queue battlefield layouts and sound, tactical combat rules and their integration
- 5324346027fd9fc8b98fd52343b97d9bd56f77c6 — Queue living scenes, the investigation scene and status effects
- d97605ce96a26865eb1ec9cfa6f79169aeffed56 — Queue real splat battle scenes and the content rating setting
- cba67abc87b9f49201841b2f6c2fdb0c20d0664d — Add status effect icons, battlefield obstacle props and the archer hero art
- e059c1ad19cb69cd8f0e9209b8b23ae751867ecb — Send rules wording, the place and the table's choices as separate view fields
- ab7940d3415f8e2867e23bc1298511235603be11 — Use the server's tempo cue for the score, with the view only as a fallback
- 185900788513afb88f87b3975d1071417b18a471 — Stage the TV from the server's cast and table log, with title and closing cards
- 46e712520b7ef5ba62d5fb403ba0a9cf3beeeb3d — Make the words follow the voice, restyle the scene title, hold the fallen, move the sound control
- bddda47d8359d2da3cff6f70fbf773d66cc2364c — Merge the integration branch (3D battlefield, figures) into PLAY-F03
- 54fecce9e58f5ccb1786ca729b2a8bf44f586c68 — Stand the cast in the painting: depth, floor contact, HUD, bubbles beside heads
- 812e956610786b1fe0cd4ed20d0dd54d6d62785b — Keep speech bubbles clear of a two-line place name
- 3129bddb2b09787649ff014ff677a0b79264bff9 — Merge the story stage pass: bubbles that follow the voice, depth staging, title and closing cards
- 914ad9b0098e7a0d40f78cf5f56cd3a83a369630 — Make the first press on the locked sound control enable sound
- 71f570f1264485eb16d404a03fb6252ed19a5018 — Show a typed line and the speaker's reply on the TV as they happen
- 568b9cfddbefd99b57b7ca4db7f6f2340aa8839c — Test that only a deliberate press can ask for the microphone
- 2e3ce6100bdf73f61a8f6cc6ed63aa5fafb3ece8 — Send the real release duration with a Release tempo cue
- c9dac077c50e411c19f857fd1caca83e01ea70ae — Reconnect with backoff, drop stale seats, release silent sockets and give each run its own room code
- 48b4076669174cd341b308eaae3f639bde69f8b3 — Add content rating setting with mature default, overlay tables and rating-split guidance
- cd3b94ebe802bb7d93eb68a066aafb95d7e0bddf — Test the content rating: parsing, guidance split, word lists, mature tables and limits
- e24c9048a6978c86eb79e043da5d281f73047258 — Document the content rating setting, what each mode changes and the limits in both
- c84501cff73fbcc63c0d0f7549442c07b6027452 — Add live content-rating checks and a menace sentence for hostile enemies when mature
- a6b040b3392107fa2d4dbc0bbc2065ff1fffe1d2 — Merge the content rating: mature by default, restrained as the switch
- 52245d9b9425f3e76027ee2576c8023121c58805 — Give slow commits time to finish instead of fencing the session
- b16bfcab36b98fd4e920544448f86a4545328d3a — Merge the integration branch into PLAY-F05
- 3c92f24123a992ab6ff902733c85fda5fb65682b — Let a fenced session heal itself and say so when it cannot
- 51642ddb4c32944ba89ff22b2cebbaaa486604e7 — Renew the owner lease and grants on a heartbeat so an idle table keeps its session
- 4d2ca0a3d60628299df5b028658cc9bdb817eb2f — Keep tuning bytes unchanged by the release hold and box the retained attempt
- 76551ddc21cfbf426d894491a79f271513b664b8 — Add grid tactical combat rules: movement, cover, ranged attacks, enemies and the archer build (PLAY-T01)
- b106a100b235ef97fef22d5b18a0c6af5d45e7aa — Merge grid tactical combat rules (PLAY-T01)
- 306a9507befec2d811e97f1451e8dfdeb4b82aba — Battlefield core: layouts, A* paths, status set, combat sound events, ranged staging, downed state
- 3d1ecd1041acd5929c82707e6969efa6ce833f21 — Author 27 battlefield layouts across nine scenes (schema v2) with validation tests
- 222b328488aea85f4d2cd9a298727c3280a45051 — Add 38 combat sound clips with provenance, content-rating clip sets and allowlist entries
- 5da4abd94a2a0c9593c555dbfc388919fa89abec — Keep the invisible outline in the resolved edge set
- 6578d8e44c3604db996d719e257fba4712ec109e — Merge integration branch into PLAY-F04
- 53cd456506758cf151afdcb504c946bc04bf1526 — Server: carry the recorded initiative rolls and the fight's location id in the views
- e0c72d1ff28691c0965a42d7259117fa6e31482b — Hold the impact shot after a damaging hit
- e5dcd94d0b9a0dbaab8e9369749ba4559973bc25 — Initiative roll-call: dice, whip camera stops, order badges, tracker fill, flourishes, rising stings
- af9e1a5dc352693b9c8bb81e42f05c9bfe6ae82b — Renderer: props, tile treatments, arrows, status shaders and overlays, HUD pips, target tag and initiative overlays
- 9315dc275b938739bff2935f14f17dfc3ff0ac2f — Adapter: location-keyed scenes, layout choice, archer, statuses, initiative, sounds, preview modes
- cf3af19943d5762f49b1ef0d3d609c1b0df3fb37 — Fixes after first browser frames: figure mips, softer ground sharpening, screen-side archer mirror, roll-call tidy, phone initiative line
- 705cfec31ad2cc7a104d3afc6e635c5b94b91651 — Visual tuning: ground detail, rings, aura, invisible body, review placements, rustfmt
- 3015007ac2ea0d40e1e723d6b307d7fe9ecd7ea3 — Clippy fixes, ranged impact framing, cheaper ground shader, faster quality adaptation, close stills
- 5880597872f3b525e7c52eda47e7fdfccfe7f128 — Arrow and cover pip legibility
- 4990f4bed9ee63b19c1fdc46696efcaa437cadb4 — Merge the battlefield second pass: layouts and obstacles, combat sound, ranged staging, statuses, initiative roll-call (PLAY-F04)
- 62105b7abf06f10b3632ebc5557a1b2b6df77db3 — Drive scene flow from a validated beat script per adventure (PLAY-E01)
- ceeafa3eb47302a6d27a383cb8a01699d5855a24 — Merge the data-defined scene flow: beat scripts interpreted by the server (PLAY-E01)
- a0e7977b75968490846b2ecd9714b43c27d0071f — Design backstory-driven character creation mapped onto SRD 5.2.1 (PLAY-C07)
- ff9091dae662c37fc7cb90aec57f93d4eed78a43 — Merge the backstory-driven hero creation design (PLAY-C07)
- ae919ff8f85b17dbe591b66e592523519c668b6d — Queue the stage pass, live-session fixes and backstory-driven hero creation
- 5117177abffb39ce15a9c848639a10cf50f24a35 — Queue speech-led display sequencing with explicit stage state machines
- adb5030d0a065fe6bad2695c627a9253c5a86b30 — Merge the integration branch (tactical rules, battlefield pass) into PLAY-F05
- 8cabc2aff1e015bc6618face27c06be74df16254 — Browser checks: fight loop for the tactical combat and a release-hold measurement
- 8e0315aa2db46442d92b2ecc5679c956155d0727 — PLAY-F06 (first part): a scene change waits for the line being spoken
- de90e81ba12b312a0f3443cf335cbb2ec78fcdbe — Queue hero speech on the table: intent bubble and cleaned-up line
- bec356d0db258f8c66c106c56501105a31011e95 — Record the owner's decisions on hero licensing, creation time, persistence and secrets
- 21cdfbeb3592de0d1afe5f77192632c8b7a7727f — Queue the backstory creation build: hero tables, picker with saved heroes, catalog validator
- b09971c7247f7aa00fa6cf26d47f127628d8e014 — Fix the stage of the hero tables task so the queue file matches the database
- c4926dddf94730982cbc1f35759cd00235121dc9 — Add live_backdrop and live_sprite presentation fields for server-generated scene art
- a204edb12b808cc53dcd313e5d66fa17a09358ac — Add runtime image service, scene mood and living-scenes director
- 3002719e6bdc16eff7b35e95bbcf73399ca53aeb — Accept generated scene art in the display: live backdrop, expression sprites and a fade-out hook
- bfe9a64f753181485b5b27b34bdaff1510bb0c9f — Test the image service, scene mood, living scenes and imagery settings
- 517992fab575d55e258438242b3242cfb52d049b — Rename the two-person shot, tighten expression phrases, add provider tests and the provider research note
- 746dfe97843922c22b1eaa18c2cbb66c3e440b3c — Wake only the display's stream when scene art is published
- 5dfb8762de358560b86debf3f93bf926a0b04dd4 — Let the display take generated art from a view of the revision it already shows
- 15cf5aa82425d60267576fe69cbe6764964149c2 — Keep backdrop prompts from inviting painted people; add the live operator checks
- b82efd3ff145ee8b647fe8890682179be2f89167 — Merge claude/playable-20261011 into the living-scenes branch
- 33879004d1eb5489cf3ff5a7dafdc6116a58e106 — Harness knob: DF_GAMEPLAY_DEMO_DATABASE_PORT names a private PostgreSQL port
- 5197d388f257e8355fe68129c19c441d8705b611 — Merge living scenes and the runtime image service (PLAY-L01)
- 29d90960e662dd698c6ddbc6e807df9e01403dc0 — Queue health-driven faces, bar colour and shake
- 9d14b3b4991eebf785c2701824fcfff11c5372bb — Health cues play for everyone: drop the reduced-motion exception
- a9413cb95e18d372492a3cf90b60a47d308b2899 — Never reduce the game's motion for the device's reduce-motion setting
- 7aa4f26befbcce1e2492dc3c8b6050d688c7cb3b — Merge the integration branch into PLAY-F05/F06
- 08d846ad802530ef0a3cd5c055fc2b27b4277a03 — Merge live-session fixes: lease heartbeat and self-healing, typed lines on the TV, sound control, room codes (PLAY-F05)
- 1461c77c2ff3ff799e6c049651ff56bf53143d4d — Record the battle frame-rate lock and straight glowing grid on the splat scenes task
- 335a9c330cd1bb3bd60009a03d12298f6a4f2584 — Add hero creator data: life-path stages, jobs, custom backgrounds, SRD catalog
- 926f00aeb9c5a7b01704710f9e7f90b710085c51 — Merge the hero creator data: life-path stages, jobs, original backgrounds, SRD catalog (PLAY-C08)
- d99960b6b4dff807ee34a2ba2edefd5bff062eaf — Queue composed scene exploration, the looping home-screen video probe and the theme-driven home screen
- 8ae203215068e77c65c64c3213494cf6e504fbd4 — Backlog a table-chosen graphic style for the art pipeline
- 699961607f23ba3928f67eb61335f7aadf73eb83 — Put speech bubbles above every character and require strictly rules-backed fight presentation
- 2fa3cfa9e51fb61fab2e45f7873f7bc3cafe6aa1 — Add a pure-Rust image decoder to the server for runtime image analysis
- f30da76c2f725e54100957746f50087ec3faf1d1 — Queue battle feel and the video dice roll template probe
- deca89802f5600ac1dd55ae24974eef980c2a0a9 — Add splat LOD index selection and scan ground height estimation
- 2721881a83049cb1c19cd7b9736bac7ee38e7eb9 — Stream and render real splat scans on the GPU
- e23745168d58255984b735489aa78c27df7ebaf7 — Serve nested scan layouts, add splat directory and battle scene settings, real-chunk decode tests
- 68a8aef3a73026b195696a65e0fcac7c6944cfc2 — Terrain-following grid tiles, GPU pass timing, splat-resolution ladder, ceiling cut, scan scenes and fit tool
- 5244410f1b542ff39ebac8ee0e7b7dc191f11d7e — Pass scan settings through run-gameplay.sh, document scans, tolerate missing chunks
- 2dc74c1fd7ead8936bff5d2ad16b2c07bc3a9659 — Extend third-party notices for the splat pipeline and the CC BY scan
- 2d927a7f559dee04fdf9082263249f1457093959 — Test scan scene fields, terrain-following figures and the GPU depth key
- 83dcfb9c84addcc064fc97353797e2ee4dd9c59a — Format, lint fixes, depth-off debug switch, figure positions in stats, nearest-first coarse loading
- d2a955be85e63f3b213f8e62f65942da6782230c — Tidy submit_frame, final scene cameras
- fef7e81000b8c83dd749a69b4900a4389949b229 — Scan depth fixes, decal lift along the line of sight, final scan cameras and scene biases
- f2070e3840db86d87e407832d36abe0d3af62dd2 — Merge claude/playable-20261011 into the splat scenes work
- 8a69c07d573debe8fe276b224092840026220207 — Fixed 24/30 fps battlefield cadence, straight glowing grid on a flat play plane, painted-size scan arenas
- 4b1d9233c0ec6ebaa1cf071ab5b0fe02a2fa6c0b — Eight by six scan arenas with a closer wide camera, lit scan grades, enemy card clear of the sound control
- 4ff3c0baa9f85573a2cc23ac9c8163a7de16c1be — Merge real splat scans as battle scenes, the fixed battle frame rate and the straight glowing grid (PLAY-S01, in progress)
- 835bf87b6dab9f8ad2d25f61e777854b5a3858fa — PLAY-F06 M1: display scene, line, clip and actor state machines
- 7164565c16869f24ef7a867568aa04b6fcb897b6 — PLAY-F06 M2: battle entrance machine in front of the battlefield
- 014ac0dc849d024be77f15bf4bf04f90eb96676e — Merge display stage state machines and the battle entrance machine (PLAY-F06 milestones 1 and 2)
- 14d3dcc8801363accd4332b07bcc0ddf72c1b144 — Add a QR encoder to the server for join codes on the home screen
- c7b6c7ae2f3f77944481631c39007c8d748d6194 — Figures on a scan are never hidden by the ground they stand on
- 758c9be73056f4e32446dac33e44a390e07c06a4 — Merge the splat-scene depth fix: a figure is never hidden by the ground it stands on (PLAY-S01)
- 134d297d1aa0fd8523c0bb501e8bb3d173650333 — WIP PLAY-H01: shared health tier, health faces, WebP output (does not build yet)
- e9cc29c622c5656848a5aaf3f55a9730eeaefc4f — Merge integration a9413cb into PLAY-H01
- 630d06bb8bb71947766f8e3c34aae9969b19b153 — PLAY-H01: server health faces, pre-warm book, cached-only combat, hero live faces on every audience
- 6972c8cc6a98986e5c3ba9c4669478eb02634a73 — PLAY-H01: browser health cues, bar chip, shake model, phone card cues, fight-scene warming
- 47cb54d1a88b207fe633c30bdbfe3d23ff61450b — Merge integration 014ac0d into PLAY-H01
- afd48825b12932ba0af351e3c9957f975e52d0e1 — Show art that finishes after table talk: merge it into the on-screen table-talk view (live defect), with a native test
- 6da991d04f953bc8d2111d0b05cf7feff38b88bb — PLAY-H01: retry a failed health variant once after the untried ones
- 79cac842bf283033dbf4e17a43a7ee12752a3cae — Merge health faces, health bar colours and shake cues, and art that finishes after table talk (PLAY-H01, in progress)
- f7771244f2d0ca3a90996a48d9ff470229f5aa1b — Phone: attack switches no longer block ending a turn, and start switched on
- cd51d11bcaba3cba6ab7cf807480180327e52ff5 — PLAY-Q01 M1: public join address, join link and join QR code route
- fa101a25c6cd52538d41469be9ba3cc4bce965ef — PLAY-Q01 M2: QR code and room code in the shared display's join panel
- e90b39aabfdc9cc8301b26769672e88c887f6243 — Merge the join QR code, room code panel and LAN join link (PLAY-Q01)
- 1e833d5a386f86c23393f68ee9eda495b36d9a53 — PLAY-N05 M1: NPCs know what their adventure asks of them
- e3b5dcc0e593544ffde8fe2a11a7d2737302ce49 — Merge NPC knowledge: a speaker knows the errand they give and the names the scenes speak aloud (PLAY-N05 milestone 1)
- e88694fb1951a05a8aac18a83510d84b2102a446 — PLAY-H01: move the table-talk art test to the view delivery contract, asset-engine note
- 9c56992ca60d8049aaa4c230e642a877d2aba43a — Merge the rest of the health cues work: the table-talk art test in the view delivery contract (PLAY-H01)

Next block baseline: `9c56992ca60d8049aaa4c230e642a877d2aba43a`.

## 2026-10-11T15:24:05-04:00 to 2026-10-11T21:23:37-04:00

Range: b7216f693e62c37a2c1abd3aeb31e247b9e10491..27e6e917073350e8f7dbb73adbadfff67ff34f56

- 0b32c6b001673db1dd4862dd486a7ffc219afb50 — Close development session and preserve reviewed progress
- 162251c20d40be40db79fcad9f964fd311b92559 — Repair df-presentation committed eligibility test against current contract
- a8be0a5daf4a6f77c3c2f1a80ed1c8accb69f90c — Mount owned dialogue clarification and confirmation recovery
- fe85a8b80c1da54ff670b43e2f21e6713f568876 — Preserve ordered dialogue recovery guards with let chains
- 9c8423e49c5661d222d8573d837edcb78b54d38d — Make gameplay demo session limits configurable
- 0e30ccee26ff84c8528e9bfdef4ad2620c40362f — Add a one-command launcher for the playable game
- f7f32db64aa81f5a81156556a0ecaab3ad6327fc — Add the playable-and-tunable track to the operational task manifest
- ee7720b2fc07927893ee2d6cdc01ab0792f1d35e — Define gameplay tuning surface
- f6e3b4df2ccf5665a3e5c9a56339883a7d6d93d3 — Resume players after reload and tidy the playable client
- 5adfac5802f8bb3b255069ed8fd958b10d5a18b9 — Keep the saved player seat per tab so two players can share a browser
- 1d6d86b9a1de4c4126a8d8c137f1465345c19db1 — Bring the README, agent rules and start guide up to date with the playable game
- 1ecbefd0dc5ea43e379342606a6f7f15337d1f1c — Do not exhaust the call budget in normal play
- 0a12ab546208038275f2fed4e675b0e2d3ce9815 — Parameterize the local journey rules for tuning
- e24907024e8627b7e356bb0fef6c16678dfa280a — Add the gameplay pack and tuning loader with shipped harbor journey files
- c3cd3c06dffddc8f3e4597397e743f3ff125b051 — Mount the designed lobby and exploration screens in the live client
- 7d3766b53c1ba32d124ab780e1216afc22b87a82 — Test the allowlisted extra asset route
- c44c81833d8833d585a09b1b3c74d9e60e9cb704 — Add generated interface art: wordmark, frames, d20, icons, portraits and scenes
- c8ab9c72b02d7085bcefd6840652db1d61fa597c — Refine lobby and exploration screens toward the concept art
- 7e00920c4fc74c88b5c5ccf4cc8eb5ca8c53598f — Mount designed combat screen in the live client
- e8ef9559b3ebaf8cea28a567aff573b17d7402a2 — Mount the designed combat, aftermath and sheet screens in the live client
- 0d911ad07668a779a4fe2f79e3781b93d0dee310 — Merge playable branch and mount combat inside the display stage
- 1c2ab9845c60b0ea5e064810d52d415ef95bd5c6 — Mount the designed combat, aftermath and sheet screens in the live client
- 9469df159137e57c2d9f59db9cf367bc5bdaf09d — Merge the designed combat, aftermath and sheet screens with the refined lobby and scene screens
- 1b9be2be446085ca5764f8f94e5b283e137333e8 — Drive the game from the tuning and pack files, bind their revisions into the run, and mark custom rules
- 6dd6a4adc62edccc7c57c34976eabbf77415ac3f — Merge the tuning-driven game with the redesigned screens
- ae7aab83df71221a6332947518799b4c34c07d6e — Voice scene narration and NPC lines on the display
- 392de25e68b9b0712570d56efa1ae7bdd5e36971 — Polish combat, aftermath and character creation toward the concept art
- b317ce6d68c59d54b05fb60657f687cdefd4948a — Size the display sound control for a TV
- e4ec0955d785e9771c0ecc62df919a56e0553472 — Design the random adventure generator and author its roll tables
- 54ed003ad44905c6ded92a2bf4f9b1d58fccc113 — Add the campaign layer to the adventure generator design
- 2196f2c06ab56d15a03096b05e36f3af48badb10 — Add the validated storyteller expression service over the text adapter
- 15e97d9325b51148e528f0b10fde7f2cf11abd27 — Let the storyteller model voice NPC replies to typed dialogue
- 34e414651cf6654cfbbb4789382e7e1b4b6a77c4 — Let the storyteller model voice NPC replies to typed dialogue
- 169f7ac7fb2045319d8288155a58f9db49adf1f4 — Add the generated art pool for the adventure tables: locations, patrons, antagonists, contacts and villains
- 06323d04c24b6de65a158ef4ed36639112132375 — Generate a dice-rolled adventure for each new game
- 2134653015b30c925ef6e4240a812ede5d8564e8 — Merge the adventure generator with the storyteller, voice and redesigned screens
- 2b57797454a91e5189d67dc050b12aa220f7b876 — Draw generated adventures: accept served scene art and report undrawable views
- 3e6ea4f998069236abc5a77989431419135b5f9c — Fix the display crash when enabling sound
- 2d0690e83db44f40549727a9e55db5f01bcb40aa — Add the first character cut-outs for the composited stage
- a641dcc01dba6a61243358173778debab4de4448 — Queue the living-cast work: NPC backstories, backstory-guided replies, spoken input
- e5e1a998328f3e2479fc2bc31fd91bbd6572583f — Queue data-driven scene flow, player photo likeness and pre-rendered investigation rooms
- d4ac3a1ff599f44c7850615ecfc19aeb04c46c97 — Add generated adaptive score: layers, stingers and ambient beds
- be08de4d7948441ab68b3f2f69de54d2cadf0c3f — Add adaptive background music that follows the story's tempo
- 4fd22af736423049b9ce1421362b5e74adf519ce — Merge adaptive background music: layered score, stingers and location ambience
- 372d3aa9f480ecafc5c0ee7538343038347624a0 — Add the campaign layer: rolled frame, chapter chaining and a durable campaign record
- 4fd834a5567f0974a33071a9615f5c86b572e78a — Merge the campaign layer
- 4733a7be40a7258a6bbce2413da8006b03247720 — Queue scene settings with matching backgrounds and gender-correct voice casting
- b8af8e9b7b3fc2056feeb26e8a562735d10e3d0c — Add ten meeting-place backdrops and more character cut-outs
- b1a47b5af4162afff91db6cdb2ba6c7ecd291c94 — Queue the staged battlefield (owner reference video)
- 17741a53b129be6308cb04cb41130dccb8089778 — Rescope the battlefield todo to a Rust-only 3D splat renderer
- 8e47bae789e77cb18b27682aca76f9d2a001fe5f — Add the storyteller expression step, explicit secret terms and speaker profiles
- ca3bd33374028490e44afbc52dc3b1dfdc5c31be — Fit generated text on the TV, fix the aftermath eyebrow and lobby lede, refine the DM guidance
- 3ba85ef721b0ffac7ccd58f5070a8590f0e45168 — Keep rules wording out of narration, add scene cast and the DM lint
- dada79f02b22c47ecb0cbb4b0d5bdb54b2e43ce7 — Publish a public table log for the shared screen
- 14a4a13c58edb87f980c98ed5d3bb02e5833cc77 — Record gender and age explicitly on archetypes, speakers and cast
- f7f1eb4abba14ae5fc2112d9b6163709b1a75237 — Flag narration inside spoken lines; fmt and clippy clean
- a6b9510f63836dc32b5b2445ebbce58a65287e5f — Merge the storyteller-written adventures, scene cast, table log and speaker profiles
- 6622bbd1263da35630f0abd80cbda0b0cf0f7eff — Add provider-verified voice casting roster and its source metadata
- 930a4da7e7b8cd1851e5403f13e15f9e6e87d877 — Cast each speaking character a gender-matched voice and key the audio cache by voice
- 6379fd5c2c7b699d2d366855791bbc7c6ca09d71 — Merge gender-correct voice casting and join it to the storyteller and campaign work
- 119fcc970e947b000e51bf7ab4d2a9dbc000d53f — Add generated tabletop sound-effect pack
- 6c775fcf311151c9051723f3851319d75ff5fbc1 — Add heal chime to the effects pack
- cc0a2d1b9efa22f80be1e8a62dd752fa0375a91a — Add presentation planner, stage director and sprite stem rule
- 8a4a30d788ebae608686b9896868cfcd91cf78b1 — WIP: stage, motion, director wiring and effects stylesheet
- b75a9acf9bf358c40b7133eaa233cba2dc4a4a56 — Fix combat stage layering, seat glyph, portrait fallback allowlist; darken backdrop and enlarge the speaking figure
- b20e0f87bc1d53e42b52187aa6aa50f60ac2ee10 — Add seat states, dice and scene animation, transitions and sound effects
- 1d860043264384e651803cf8761a04dcfefbbf54 — Merge the display feel pass: composited stage, director, dice, transitions and sound effects
- 07b89203b5e13bf87d43d15de57a1254cf66275b — Add the hero cut-outs and the remaining villain, harbor and antagonist cut-outs
- 3fdb343b41fdb020acc5fab099d8e9f35110170b — Wire the tempo engine into the running game as a live intensity cue
- 4af2745b954af02406397c0b34b05693dfb95842 — Merge the tempo engine cue
- 5ccc8eba3eb6719828849f417dfd35c149ab598f — Give every generated scene a defined setting and a background that depicts it
- 21cb00eee283cf615d82f1ad26ccbbed99bf66e0 — Merge scene settings with matching backgrounds
- ed5cc8519e684c18a4856bb745d08649710e5524 — Add NPC dossier roll tables: background, character, story ties, knowledge, social
- bc251b0428faa842c15c2d24cd46c84ff6020399 — Add pure NPC dossier generator with per-NPC dice streams
- 254e8e8d626e5674ffff6a2ef083a0db21f17bd4 — Document NPC dossiers (section 19) and refine dossier tables
- f3c4da535476959cb4699d84e61b17df762224ee — Split dossier rolling into helpers and tidy clippy findings
- 36d9c029ff0607c6fdc3531ed4692f5810ccbbec — Keep contact ties inside the destination's own location
- d28eaca154c231473111a8e6f2bcbf7d7c0079e5 — Merge the NPC backstory dossier generator
- 155a45c648a74e972ebaa27b435e95388d2a3756 — Enable every destination with its own painting and move the library fight to its forecourt
- bc773d48771bfb938a8617beec6c4ce667290166 — Add full-body battle figures and top-down battlefield grounds
- a5c4f119530d912a3658b3600b1c73647a25f1ce — Add table engagement model research and design (PLAY-X02)
- 4a042f6d9d45ca829a911bf5af438a7078f82922 — Merge the engagement model research and design
- 821df2f671fb4667be98149a820697e701bf8505 — Queue the engagement model work
- 27e6e917073350e8f7dbb73adbadfff67ff34f56 — Cast the nearest age when the roster has no voice of the speaker's age

Next block baseline: `27e6e917073350e8f7dbb73adbadfff67ff34f56`.

## 2026-10-11T10:38:04-04:00 to 2026-10-11T15:25:07.071270-04:00

Range: a4bb079666eb54894e868fddcc32cea7658634b8..b7216f693e62c37a2c1abd3aeb31e247b9e10491

- 6f22f41fd67a9ae25321a3b10d866b8f0e69fc29 — Define UI keyboard, target, and reduced-motion behavior
- 7e2c0bb96236db6419e0029c15bebc69f08cf1e7 — feat(ui): preserve drafts across honest operation feedback
- d6f099b00439e582ca7110d5a5219d8a14ac019a — Define bounded player action draft receipt lifecycle
- 98c1010829037138aec6c131e0075f78146d13da — Add receipt-fenced captions and exact playback drift
- b7216f693e62c37a2c1abd3aeb31e247b9e10491 — Test persistent player keyboard and focus navigation

Next block baseline: `b7216f693e62c37a2c1abd3aeb31e247b9e10491`.

## 2026-10-11T04:38:04-04:00 to 2026-10-11T10:38:04-04:00

Range: 03e9b484d3da50a5e3f702d8b34b6687cce9e363..a4bb079666eb54894e868fddcc32cea7658634b8

- c9374a3247b30665c66c042f11f68d71b1618997 — Stage source-admitted noncombat encounters through registered rules
- d03b4f9ec335f57d1602ce2282ad46ea781fe20f — Integrate source-bound noncombat encounter rules
- 912ce2a39cdfdd945c3197b9c21caf41c977ddb2 — Connect accepted logical time to atomic paused world scheduling
- 9fc2d8e590205eb8f053eca2ee76ce540cc5fc2b — Correct world schedule duplicate-operation refusal expectation
- ca3e5a59233fad9038ee7d5b35eb18d3c668ea78 — Integrate canonical world scheduling contract
- eea4a0f39825d35a09ef29c26741c8a6243cd5dd — Admit authored thread ending eligibility from exact source consequences
- 2dc85511c79daf12303d85c6656540a4f99ec04f — Integrate source-bound thread ending eligibility
- 78f33c6d50b06d6c4d796c7965f5a16bbeea508a — Connect checkpoint participation to consent and accepted source evidence
- 2b987d2ebd3273e4a88b8df516f87ae57320577e — Integrate checkpoint-derived opt-in activity observation
- 91f27a511ae3fb3510c5d720f5192078e4b7406f — Connect registered NPC relationship axes to current accepted consequences
- 13a55b85932091f988a594564edd2e00ac633427 — Integrate registered NPC relationship axis staging
- e5b191c4d7a4aead67a76488f1d812701db7f279 — Define causal world ownership with executable Rust contract
- be1db4f3515db61041e1fb434af57408366ee8c0 — Merge commit 'e5b191c4d7a4aead67a76488f1d812701db7f279'
- 456283ac84d49d5053656e39c8e14d6f774c78ef — Restrict tactical scoring to the current actor's perceived evidence
- da5068b174664adf7c952a3351e8e01bc23178ca — Merge commit '456283ac84d49d5053656e39c8e14d6f774c78ef'
- cce86edcda8c109f893bb651a78aadee9c1d13bb — Register owned native jobs before task execution
- 27309ef7609ab9399387d66d9ed3dabd219295e7 — Merge commit 'cce86edcda8c109f893bb651a78aadee9c1d13bb'
- 554b98d8d490e95c22c6cb5954d739f7863bdc9e — Specify canonical host pause checkpoint and session contract
- 0e63cab89a994651d51032fbd7b5fede23db4e80 — Fix host pause fixture durable pending status
- 86e312077e1d0188be2b6a623bd9461776bdcefe — Merge host pause checkpoint contract
- f6afc4f0981eb9b155788cd060e9d3240baf8822 — test(engine): define compound discretionary source boundary
- 903cd898d38b4a26c8fa84c7739643ef106621da — test(persistence): specify honest recovery epoch view
- 326f9eaa608813eaeec4b6c9026c9f4a9d3488c2 — Merge commit '903cd898d38b4a26c8fa84c7739643ef106621da'
- 76a0d12a417db5cd1b43a4a57fc96c4db037aafa — Qualify private capture and output lease routing
- a4bb079666eb54894e868fddcc32cea7658634b8 — Merge commit '76a0d12a417db5cd1b43a4a57fc96c4db037aafa'

Next block baseline: `a4bb079666eb54894e868fddcc32cea7658634b8`.

## 2026-10-10T22:38:04-04:00 to 2026-10-11T04:38:04-04:00

Range: 1852c00eb40c3353652b24f6c024f54924c2d492..03e9b484d3da50a5e3f702d8b34b6687cce9e363

- f22381e3bb67607375ae648685fb54378565f156 — test(world): pin deterministic due event cursor contract
- e969e95b9d525d1d5458121157072dc5cdca5c28 — Merge deterministic world due-event cursor contract
- 59779a0cb3a19a6146c8b933b5ce8f639723d766 — test(narrative): specify bounded intervention budget contract
- 2f8b18de0ab63902859e1b432a6eee0a9b0db946 — Merge bounded narrative intervention budget contract
- 2f069f88362e87f814576e3a903eaa30d6442a7f — test(engine): pin character reference identity continuity
- b05a39731d66ddfbf4b83e880d0c2c00944514ad — Merge character reference identity continuity contract
- ea06100ba6ef6f54fc8c7c8ccb3c90c826acc771 — Define recovery epoch ordering and acknowledged game loss contract
- f2446cba7f1de99318b848e855a361fd341cb324 — Merge recovery epoch loss disclosure contract
- 85933449298436b972bb732a1cad6ab37cf8ce20 — Implement native ElevenLabs transcription and speech adapters
- 48be539e195012326b859a389a61743be4453dc3 — test(providers): compare speech locale with admitted canonical tag
- 165470df05a4dc0530c9e982b261712c019aa6f0 — Implement native speech and transcription provider adapters
- 7c1ea0b4e87a15d1183c846b1cad529c23e62301 — Connect admitted gameplay encounter initiative through canonical engine
- 132e916fbd646b47042d04956a6802448069d4e4 — Implement source-pinned journey initiative and encounter admission
- 0096913086255bcd027fc712970f70eeb3332063 — Pin witnessed fact projection to the current audience basis
- c2944e404cbf58c49cc63d5e9fa07da5ef70fcdf — Merge audience-bound witness provenance
- fb037eb4a29658b2c68bd32ec112abec49d2c47b — Filter retained journals by exact source decisions and observer scope
- f19535a91298570e2d99b306babde02d94b716cb — Merge source-bound journal and belief selection
- 6d81d98a95665f49873ea157716d5e210508d861 — Validate retained causal outcomes in committed moment selection
- 81df590363bb7857d2f42ad9f058b4028875dc3a — Merge causal provenance for committed moments
- 21808ce1d3e35ece6a77c8f6df262916f3a2a464 — Implement bounded native Fal image video and sound adapters
- e70e3ce07a944743b69bf9386ac8815bb92b0dca — Fix blocking mode for accepted Fal media fixture sockets
- 5a65884da066398d6df349150cbf113c48a999d1 — Integrate checked image video and sound adapters
- d0633bf4f6799f805e65da1848985030c0cc1064 — Recover exact room joins after uncertain durable commits
- 6bbf2b7cb18a46edd2173b15eef6341ca1133163 — Integrate durable room join recovery
- 35662ef3f5bd9860b1f4d427d366b7a66b09ea15 — Wire authored beat choices into schedule staging
- 7dc753ca0e8c1e640994f480072700dbb34ef5c6 — Integrate authored narrative alternatives
- 8662f90d3139e4777bfedef23ad077373bb788f6 — Admit source-owned encounter objective end states
- 303e6468f8cfb8a234e624701b5d9b7a47b89613 — Integrate source-admitted encounter endings
- 0c6b5328b041f599d282fe9fbc59d5749364b7d9 — Connect bounded Tempo intensity staging to Engine candidates
- b30be8a0b571cd63f0d9b6d477f50b37160d513b — Integrate bounded Tempo intensity staging
- 83ccc6d8d6bbb36554dab9f525ab80620a3fdfd5 — Admit source-bound registered action candidates
- 5daeeb822621160801d3b9756cfa1643634de9fc — Fix registered action rejection test fixtures
- 1729804f70d9b04b19c5ed9e52320ea1c70f606d — Integrate registered enemy-action candidate staging
- c22698c70a947dbe9f29280f86e391eef46cbb85 — Gate dialogue mechanics behind explicit final input confirmation
- 03e9b484d3da50a5e3f702d8b34b6687cce9e363 — Integrate source-bound nonaction dialogue admission

Next block baseline: `03e9b484d3da50a5e3f702d8b34b6687cce9e363`.

## 2026-10-10T16:38:04-04:00 to 2026-10-10T22:38:04-04:00

Range: dbbc39502ab0efabc9a7b468e01272f3b536a70b..1852c00eb40c3353652b24f6c024f54924c2d492

- 827c7eae3f50f7ab286e3fceb491a84747dd790e — F01 D02: add campaign readiness aggregate
- f90f1cbe9a7ddda8da9982e4bb762a8a7916bf78 — Merge commit '827c7eae3f50f7ab286e3fceb491a84747dd790e'
- 25dab356fa0f7039204eb6cb9533e0eaec22c25f — Implement invitation redemption contract
- bb8100ab9a1648f6768c24867fd5298324381ae5 — Merge invitation redemption contract
- 1c8db987123cb4ef7a1235db2c8e9b4c3d5c6231 — Define checked provider modality and recording contracts
- e402cf556820689baccea1393ff5c78d65ae9687 — Merge typed provider modality and recording contracts
- 2a793cd652120cddf841a1d3260d8ad4a21e1631 — test(interaction): freeze canonical boundary and consumer contracts
- ff707a601347f18bcd2d4eb7a719859cb50a3304 — Merge canonical interaction consumer contract
- 9aaee8831e4ed968539c9db615e0773b870dce54 — Add public shared-display projection boundary
- 8ccd9bc8addaf8bf51af64abb6063b0d29dcd170 — Merge public display gameplay projection
- a3d0a6be8ac42c1f4c799f7a5cecedb4acbe640c — df-commerce: add bounded settlement policy and native port
- c7896fa4327afc3a7811e3584cf6cbb3e182fd0d — Merge commit 'a3d0a6be8ac42c1f4c799f7a5cecedb4acbe640c'
- 2b32341e33662994b30ea6c6250e264ad4ec74ba — fix(df-model): prevent resubmission after character acceptance
- 731da9010905ef63ff50011b53724827bfe4c88b — Merge commit '2b32341e33662994b30ea6c6250e264ad4ec74ba'
- 4fea3b3cb8907e605fd393ae6eaf46bbaae6219f — test(intent): pin semantic boundary contract
- c31dcde0727d89a31f6c525f3832ddf5e24ec0e1 — Merge commit '4fea3b3cb8907e605fd393ae6eaf46bbaae6219f'
- 1218ae85db321949ce87f53da0f3f1f0467d4267 — Implement pure session readiness decision policy
- 4211953991fb2bcd7acadc468e23d3050fcb6609 — Merge commit '1218ae85db321949ce87f53da0f3f1f0467d4267'
- b8a293612505501d832064ab0f9f51a89bc29df4 — test(df-client): specify resume checkpoint decisions
- cf976b0a137367ffb4dcdffb2d96a1265ba28e7e — Merge commit 'b8a293612505501d832064ab0f9f51a89bc29df4'
- 71797e30d62c3bf7c167fc217b8199bd4468235c — Validate whole affordance batches before cloning and bind rule provenance
- 6a219f85b7ec44ed795b50bf0c38f0f8d56b1975 — Merge commit '71797e30d62c3bf7c167fc217b8199bd4468235c'
- 3cc40ec536d1bc23fc196ad5226b3771ef723ba7 — feat(locale): admit canonical catalog source revisions atomically
- 8c5043bdaf1e5734aa69d5e5122d33d9d65ad5a0 — Merge commit '3cc40ec536d1bc23fc196ad5226b3771ef723ba7'
- e907138fb0338839a186e6647dcc34da029b837c — test(narrative): cover scene entry contract
- ab056d6fcbcdf8fc273d46cb83ba0c01075d8d37 — Merge commit 'e907138fb0338839a186e6647dcc34da029b837c'
- 0dbd5c958ec7df6c37b64a133f164a07cb52a2a6 — df-client: fence asset cache fetch scope
- dd07f35021324dfcd73723e6de53c5788a5054be — Merge commit '0dbd5c958ec7df6c37b64a133f164a07cb52a2a6'
- 0b2997fb72d19edc014bc4e3b3946fe6b897cf3f — test(render): qualify supplied scene layer inputs
- f7866b31beb729a037786a03243c95f9fa179a4f — Merge renderer input-boundary qualification
- 0c1ffd0a97dd530e3138e0c5bf3948bbf9b83089 — Classify provider failures without releasing unknown liability
- cc1b6ba63b0239df837d569990659e46215e6add — Clarify provider documentation list continuation
- 359836188208ba8691167553209a029aa9d996d9 — Merge provider recovery failure classification
- baa94fa3b844cd41a42b4edd004d67174187c79e — Bind native display pairing to current publication authority
- fae2e4c95fbdae9c55db193200584337c946130b — Merge native display pairing boundary
- b515365f479f788bb2fb754f2770675059282d7c — test(tempo): register recovery policy contract
- d238b002398caf6ef0fa4a79900f542db7a7d6c2 — Merge fatigue recovery qualification
- 15bda8a9bcb4bc50c824da3d1b2d87170058a67d — feat(engine): stage attributed private beliefs
- be373670e64cd4aef88b5de815dac12206a9fec0 — Fix belief staging duplicate rejection expectation
- 4cfae5c55e7fc0ab7f207be7bdc6e3953a9a82ab — Merge commit 'be373670e64cd4aef88b5de815dac12206a9fec0'
- 3bc5f87825c919647ad86c7a99d3d4ac8c7fa0ad — Publish complete web build sets atomically
- 8acca639aa94317482aa3a97f74ea1b5e9f51f6a — Merge commit '3bc5f87825c919647ad86c7a99d3d4ac8c7fa0ad'
- 1d06bf30fbe56197bc5a5cc4911094698cfcc9a4 — Bind conversation permission to expression requests
- 14d6ffd63fdc6451aa88ef67b37e34a8059fb815 — Register changed topic in expression contract fixture
- 52aaf9106c8361946b9c1ea5f96594e8c6143a16 — Merge commit '14d6ffd63fdc6451aa88ef67b37e34a8059fb815'
- 00cf2bc46f50fd03f4145f3297b2bcbfc5c5b2ee — Implement bounded native text response adapter
- b7655eca853eec2f65035462130178e4be855265 — Implement native text response provider
- df38581c6eb0973f633703e7e4a935dde857ed11 — test(ui): exercise closed component state and variant policy
- 1e3c0daa2ac95263b33b85acce1610a795018996 — Merge UI variant policy acceptance contract
- 812a48fb6de1f627cf0b40e223f31fa2b7641e6c — test(gameplay): prove committed encounter trigger deduplication
- 106d72097939c40e5e23710558074401564712fb — Verify encounter trigger deduplication across session retries
- 08a99d41ecb232229b10939e66a4d24a23889917 — test(engine): qualify compound-step source revalidation
- 2970c71b16a7d17e5a8b7f8d7eedc714d6158588 — Verify per-step source validation in compound actions
- 09dcb32ec07ab6544a46e9f4734395e68eceec5e — test(workflow): qualify worker append-only devlog authority
- 91b00b806b6cdafeddd8ce8b42e6e45d738fae95 — Verify worker append-only devlog authority
- d342b76e6ad7039a4819032c2183fade6aa7c810 — fix(workflow): keep devlog fixture scratch within project artifacts
- 1852c00eb40c3353652b24f6c024f54924c2d492 — Keep devlog fixture scratch within repository artifacts

Next block baseline: `1852c00eb40c3353652b24f6c024f54924c2d492`.

## 2026-10-10T10:38:04-04:00 to 2026-10-10T16:38:04-04:00

Range: 5af9cd8084c58cdada720726b284227fca61a779..dbbc39502ab0efabc9a7b468e01272f3b536a70b

- 9f251a1d6f0f86a258d5a64f2934674f8fdfd8c1 — Add qualified provider route registry
- 32ecfcf45f38837fbc302fcca69fc0e78860ebe6 — Map documented provider HTTP request and response fields
- 4dbea134a100bd472c5b6a52805e7b7c7af75c7a — feat(df-providers): add supplier reconciliation boundary
- 06f05df2b7795d42faf82505bf54fd8c709f3cb5 — fix(df-providers): bind reconciliation to attempts
- 1b588c5557dc37bd539d1cbc07243a752c5f8e3e — feat(audio): own capture sessions by lease
- 7b5bb88d0691fed5fbcaa9aa45f6c5b55bd0c00c — fix(audio): bound capture buffer allocations
- e5baf2a3764d57853b5d68d0d8a91af3bb07eb38 — Merge commit '7b5bb88d0691fed5fbcaa9aa45f6c5b55bd0c00c'
- b19e85fb5b20f5ecb49b9e6bdce71ab9200f0256 — Define native composition ownership registry
- 8dc4ce8b3ceb0ab2c58f3c181de4443d3713913b — Merge commit 'b19e85fb5b20f5ecb49b9e6bdce71ab9200f0256'
- 087e2f235dae3261f4ce2a0221f0d1f0424f41e8 — Define bounded provider output fetch inspection
- 7df229bfc408623316d15ecd2f5de77f0db861c0 — Merge commit '087e2f235dae3261f4ce2a0221f0d1f0424f41e8'
- a0af961c68f4c25379971d5b7ec8fc248014e4d3 — Define df-server deployment ownership policy
- cd7119357606b5f3b585f2b44b7470b070bb87ac — Merge commit 'a0af961c68f4c25379971d5b7ec8fc248014e4d3'
- 1c032a763a378d976c6554995d41291e223bd52d — Implement df-audio capture capability policy
- 714f7261309360092297e4662b472f565aba4708 — Merge commit '1c032a763a378d976c6554995d41291e223bd52d'
- efd5a54d641233e1b0490e88f355a2f3e70bb6e4 — Define server drain and incident admission policy
- 577a0a0ef61430523e295c0ab886b6494dba780f — Merge commit 'efd5a54d641233e1b0490e88f355a2f3e70bb6e4'
- 561ca9a0c71e5073ab1937f1a3c6abf22eab33ba — feat(auth): define current-version capability renewal
- 46b1aa6f6a4489e6cb740834c46f5725383731e3 — Merge capability renewal at current access version
- c5336b172d5daccdfedaef97d2a0bc25825d39b1 — Add committed presentation moment projection
- 8034c3265a5f3c7abe512e3d60bc709b9e7759f9 — Merge presentation selection from approved canonical facts
- 2b5f0c1cade404613022d349f304abfbb94a769b — feat(player): adapt generated gameplay views
- dbbc39502ab0efabc9a7b468e01272f3b536a70b — Merge server-provided player gameplay adapter

Next block baseline: `dbbc39502ab0efabc9a7b468e01272f3b536a70b`.

## 2026-10-09T04:38:04-04:00 to 2026-10-09T10:38:04-04:00

Range: ff6f2cc4f700d869095beb048ca24e98aa2b73b6..5af9cd8084c58cdada720726b284227fca61a779

- aa659de759c8a4add95477219993759f3595cacd — Isolate browser audio presentation from native service types
- d84069594f89b1ec9336916f183c10cc573060d2 — Expose existing PCM ownership assertions through Rust fixture controls
- f9ee8ba4d870302302f7fe756b679a8609aa97f8 — Merge commit 'd84069594f89b1ec9336916f183c10cc573060d2'
- c3cfa675438ef97c1e589e4ce528c92020730e2d — Verify browser callback progress and bounded socket overflow
- d0463f52345f6bb34652d9e3da1fd9ca557d7ee1 — Implement bounded Rust browser socket callback qualification
- ea68b75982761ebc06305aafcd78a6e54f2f9ad5 — test(provider-api): refuse bounded work before recording reads
- 3972ec7e5ab8e7840c41946024dc7fb592d31e08 — Verify provider admission before prepared recording reads
- 39393744a5516f93a62d069df48bd6cd763a3627 — test(provider-api): distinguish buffered liability from invoice forecast
- 643c1d154294be6d6a7b7ed50e993fcd0710ac08 — Merge provider maximum-liability budget qualification
- 001ba79f6be558897e94fa9dece64cda1a27ec6a — Bind provider recording identities to locale
- 981db6f34e65a0b4a9b3a22b206fa065b79b9b11 — Merge locale-bound provider recording identity
- 1296ff32d21574e2e567a3e605d1014bd7350546 — Qualify bounded provider stream finalization consumer
- 5af9cd8084c58cdada720726b284227fca61a779 — Merge bounded provider stream admission qualification

Next block baseline: `5af9cd8084c58cdada720726b284227fca61a779`.

## 2026-10-08T22:38:04-04:00 to 2026-10-09T04:38:04-04:00

Range: 9079d004d6bda65b058fbf52d9b09c89798440de..ff6f2cc4f700d869095beb048ca24e98aa2b73b6

- 448e6c63f9588d285e6de4215dbbae57c5980934 — Implement versioned allowance renewal and downgrade policy
- 9824a458a9e65085705456115446bd68040e219b — Represent accepted pending and rejected transitions explicitly
- 637f93d7416dcb069ef9172d1ac1261dbdcc1a45 — Merge commit '9824a458a9e65085705456115446bd68040e219b'
- d54da4aa9d911cca184df70c0fffea6b86141a70 — Implement deferred credit and refund principal policy
- fb92789ac8f6167dc121776e3532669bc628cc9d — Merge commit 'd54da4aa9d911cca184df70c0fffea6b86141a70'
- 5afe1f70cfc4b771202e2cf1eb9a5b1b5e88834c — Qualify the complete observability boundary with current Rust fixtures
- 48c9544e48376298fbf7c0260701ae250d1f0a96 — Merge commit '5afe1f70cfc4b771202e2cf1eb9a5b1b5e88834c'
- 2bd0d316589c7d11b06b7eea0c416e17ad798464 — Define classified provider retry and unknown billing outcomes
- 90dd65602a0cbafca05ea4a779643bd50d12575f — Merge commit '2bd0d316589c7d11b06b7eea0c416e17ad798464'
- 7752b827a08db820d817c37dd772390e9a1d73ac — Define bounded heuristic forecast contract
- 6c9c08cdf652411b6a07ff5d38762f55df1751ab — Merge commit '7752b827a08db820d817c37dd772390e9a1d73ac'
- 0614d98643b1b63679de50809a67d6a6b35b3b6e — Qualify actual server startup configuration and owned cleanup
- 81c4e630008c29861f37c7f3e75ce33aa645fa0a — Merge commit '0614d98643b1b63679de50809a67d6a6b35b3b6e'
- d8c6b90860c27335d474922165e478d844a5f61e — test(assets): prove unavailable and stale consumer refusal
- 0dd51ec76f5f6975cdb9a2a213bee54483857452 — Merge commit 'd8c6b90860c27335d474922165e478d844a5f61e'
- cd41f8737bbc3c44c4587e7b3eab01526f05002b — Implement bounded guest account linking and recovery
- 4b8122ebed5ae5e9168648d83f2cc1b8b0cc8c0a — Integrate verified guest account recovery
- 12ddd4a44b7bd878cec6d15d0997196f37001998 — Cancel connection-owned uploads on browser close
- d12ee8a2f5a290a3bcc6a53d9104303719a5e42e — Exercise retained uploads on owner drop and peer termination
- ff6f2cc4f700d869095beb048ca24e98aa2b73b6 — Integrate owned RPC cancellation and close signaling

Next block baseline: `ff6f2cc4f700d869095beb048ca24e98aa2b73b6`.

## 2026-10-08T16:38:04-04:00 to 2026-10-08T22:38:04-04:00

Range: 93691ba198734ab834dc4758d85fb9e4123b6aef..9079d004d6bda65b058fbf52d9b09c89798440de

- 7d8b0adbd04e0d302b56dc32852e7f350ba7740e — Define audience-safe tempo boundary contract example
- e4b771486891f40b09e95b3721cfcd1607e79172 — Correct inclusive deadband expectation in tempo contract example
- a62b4f7f19c37de23aa877cf2c4e086b31bf27c6 — Verify audience-safe tempo profiles
- 06d62a50c872be044a3b0846965ad394e5b0686d — test(rpc-bridge): verify aggregate receive credit lifecycle
- 591235064ac3696c717fd7a082f6a8b322b95422 — Verify HTTP2 connection credit follows released bytes
- 692bbae299ce26f18a1b57086527bd91d02ab8ef — Exercise RPC byte shapes through generated browser fixture
- 74eb2aea94c0edbaa9b6641b7d8b9c7cb514749a — test(commerce): prove cancellation and private access boundaries
- 4c75163bbbb934892856bea3c836f97d1da2a61d — Merge commit '74eb2aea94c0edbaa9b6641b7d8b9c7cb514749a'
- fae3c0beb8760de4c51b50db2334cc0d1c370de7 — test: enforce prepared and replay execution modes
- 227d8167d3c819ff688ad25ee6619b0d728b286f — test: derive provider execution mode witness from consumers
- d6830aaec7ec629890de9070654daaa7896ff289 — Merge commit '227d8167d3c819ff688ad25ee6619b0d728b286f'
- 995c6d8a0fcebc08736524509c4e01f69b50e1bc — Exercise RPC close and reconnect outcome boundaries
- 42368c524324c133ac5e12287a308641097a1dbe — Prove pending tunnel IO closure with consumed native golden
- 8a83d1e9a87da79e16176e8614f187c3becd768b — Merge commit '42368c524324c133ac5e12287a308641097a1dbe'
- e7647bb57e51e57ab04dbd47c64b1c1ab6f93c23 — Define session effect dispatch claim port and fault contract
- 91476b32a52a9f5716b07d5da16b6a67cb6ec9c6 — Define commerce-backed BudgetStore consumer port
- 85f284d04ac7399aa4f42eec27b4caf6bb2b4ea7 — Merge commit '91476b32a52a9f5716b07d5da16b6a67cb6ec9c6'
- f3662d3f03645b030990bdfe2e9850715a770123 — Define private customer export contract boundary
- 26b7d50ecaac56c5950730737af3be792aa17f22 — Merge commit 'f3662d3f03645b030990bdfe2e9850715a770123'
- 359397d5b391c32873eb6874eb8eac1d242283af — feat(provider-api): add checked modality request envelope
- fa83804e640a13584f698a54393e7f43ea7a5831 — Add bounded predictive media planning over existing scheduler
- 6056201356bb1eec02401190482b9eb1e550c5e5 — Preflight all predictive dependency bounds before traversal
- 6f2a7d9b19b7e154fbc415913b96936b1d78cae7 — Merge reviewed media predictive planner and dependency preflight repair
- ec165aff9c3470f2caebe0bc8dc7db1fcafefcb7 — Define G02 qualification verdict and resource stop
- 49fc8a5516c2d2749f835a253f56395b882dfe91 — Preserve typed G02 terminal verdicts
- 95eb6e55852dd092e187350739d87875a64d0978 — Merge commit '26b7d50ecaac56c5950730737af3be792aa17f22' into g02-verdict-resource-stop-d04-a1
- 4fb61b80d1531ef26d3f331cae487f3044543079 — Preserve first measured G02 failure through terminal cleanup
- a4e06b39238bbe8d4139117acfcf84613338df65 — Merge reviewed monotonic transport qualification verdict and terminal evidence
- 9079d004d6bda65b058fbf52d9b09c89798440de — Qualify bidi response during mixed browser pressure

Next block baseline: `9079d004d6bda65b058fbf52d9b09c89798440de`.

## 2026-10-08T10:38:04-04:00 to 2026-10-08T16:38:04-04:00

Range: 23e50c18f9a98e1432dff6c7d0baf03019c1b723..93691ba198734ab834dc4758d85fb9e4123b6aef

- 3725e297f875ee8b46ec7e4d63a9a3f88ed00988 — Qualify retained artifact ownership and evidence boundaries
- ccbc82d604d88ff4f0d4d8429a2324f226485566 — Merge retained-artifact ownership qualification
- f98cda22601b11d35df28153f30fac89e19672f5 — Test persistent source-pinned narrative history and recovery
- a574710a8399a7d84c0fabbb5982ce6893d89b0a — Fix current codec headers in owned PostgreSQL fixtures
- 17af0847be5fd7579bdb355ab9ca2bdf3bd689b5 — Correct poisoned persistence fixture refusal
- a676a198d184306e0ba60d3cdb8345f1883ff923 — Merge qualified narrative history persistence
- caa7ff1d36a4a2d60623ced8fb4a7d212677966a — Qualify Testkit source-linked corpus identity with current owner gates
- 946fef30c17947016460a1859d10cc4a8b66c841 — Merge qualified Testkit corpus identity contract
- 4881e416d9cdd933559a154eb9541902ca4b06df — Qualify encounter consequence basis without optional media
- 2ecf80a9c514b930ec52c2ea9b38108a0fc7a38f — Merge qualified encounter reward basis contract
- 38662433f6d4d9a83425cc1c8a3a16d7a8876099 — test(interaction): freeze novice ruling design contract
- cac0cb1b0c458b7b01e16876e772626514c0143e — Merge qualified novice ruling contract
- dd1127598ed57929a7445c7601b7838930b079b5 — test(knowledge): freeze summary and index generation lifetimes
- 1c6ee9ae2f42ce146d3b94b06f0836abdcae7dbf — Merge qualified summary index lifetime contract
- 943d7847564f92012df77e68d241c373dae47457 — test(rpc): qualify retained receive allocation and credit
- ae16fb3a667d96f2e2d9dc56e7a9600de3f16769 — Merge receive allocation and passive credit qualification
- 39f7c9a90318b64206adc2b1620793dafb7b45f3 — testkit: add faithful scripted provider fixture
- f78dba8cef6fd42468702ee877d1102759a6e7b3 — Merge faithful bounded provider fake contracts
- edde31bbf5cecdc08fd1c9a45089aaa950370906 — Define bookend committed and speculative evidence boundary
- 6ccd6ce556c8c20ceb51b7f23755ea55673dd349 — Merge observer-safe recap and trailer evidence selection
- 10d5b2cd8cf7a2ee371b2b476223e0d31cdc90d8 — Reject nonregular durable asset backing on resolution and publication
- 6c796ed8751f6cca4f4ec5cf611d86986c76d5e6 — Merge durable asset resolution hardening
- 0caefd7a855b181d4703cec0c263952dda7f0bb3 — Define protected recovery overlay design contract
- 7c278c0c191009c4cbd7577a78f75d5e034e9890 — Merge bounded irreversible recovery design contract
- 95b6f9f0e52ba2dd4fe73d092f4589680eca2ce4 — fix(model): bind accepted draw facts to their operation
- e86cc0569df2b7ed2e04044d0f37fc8c9299c3c1 — Merge accepted draw operation provenance validation
- e0d61441f58ef9f11dc919ccde2b8562f6d7a22c — Qualify browser RPC owner lifetime in fixture
- 93691ba198734ab834dc4758d85fb9e4123b6aef — Verify browser RPC ownership lifetimes

Next block baseline: `93691ba198734ab834dc4758d85fb9e4123b6aef`.

## 2026-10-08T04:38:04-04:00 to 2026-10-08T10:38:04-04:00

Range: c3d7643ac1c75d0d44d70d656ab66413197ae292..23e50c18f9a98e1432dff6c7d0baf03019c1b723

- e4a0818b30e228f43441e50116e0a2ee9eb4a7ba — Add independent output evidence fixture format
- 997dc02051a77a8218f37cfa6e13f4d3399fba48 — Merge commit 'e4a0818b30e228f43441e50116e0a2ee9eb4a7ba'
- 784cc927ef5a4839957def3b6887f7df4c459a9c — Define bounded tempo fatigue recovery and rotation policy
- ece48170e4b0008ca3b9a8487e1b2ee864c22779 — Merge commit '784cc927ef5a4839957def3b6887f7df4c459a9c'
- 6af2bc84c772ce73808398fce0a80e81c3264c15 — Add bounded knowledge retrieval input fixtures
- f42c18e70503a37635102f2b470b151984cd6b82 — Merge commit '6af2bc84c772ce73808398fce0a80e81c3264c15'
- ac32d405082e9849f2bb767854c679c2fbc6e571 — Add source-bound grounded conversation claim contract
- 08e41fa0bb1ca9098ada92e4fac62605260a9f83 — test(intent): qualify text questions and jokes without resource spend
- 3daf8a6daf48c4b34cbbfe1d3842ee0b50e96c06 — Merge F08 D01 text question contract
- 0813b272a679e73e3767bf40c65672ef4f295609 — Move operator scope decision into private Rust contract
- 4f4fa8cd40e26ea86a947ece1dbbd6976c95ac94 — Merge Tools D01 operator scope contract
- 9c877fd7ab7471b541c5b474c284fe0c720583e1 — Add partial progress admission contract tests
- 852175db01c2778ef51e4334a0e7c50cdbb70c7c — Merge Intent D04 partial progress contract
- bc481779ec41490baa37f88288272435e014718d — Define committed continuity and critical eligibility contract example
- d0769d1680f67cfe60517759650056c8a1f437aa — Merge G12 committed eligibility contract
- d34c169204ca59d61835999c8ff164a257073b76 — Specify current offer expiry and revision binding
- 3d0604735889b83a700c1cdc3845e58511ff2806 — Match canonical unknown-member offer enumeration refusal
- 0ec13534a9d60a8309c9794ff555e8f57c6e2dd0 — Merge F07 offer expiry contract
- 157e9623beb7b7c0d4fd7bccd8c9cea87cd7eacc — Specify controlled roll boundary through canonical draw guards
- e66c1dc2228c6152fbc88ad6d1cda6229285172f — Count source binding in controlled roll fixture dependency budget
- 23e50c18f9a98e1432dff6c7d0baf03019c1b723 — Merge F10 controlled draw qualification

Next block baseline: `23e50c18f9a98e1432dff6c7d0baf03019c1b723`.

## 2026-10-07T22:38:04-04:00 to 2026-10-08T04:38:04-04:00

Range: 363c1745eb4dfe4e2bb6a60688dc398d19666e3f..c3d7643ac1c75d0d44d70d656ab66413197ae292

- 0d3e90157a083ca60f3738f183a252f8f372eb7b — Define exact cache replay identity and current retrieval authority
- 542d2901a57a9c486154e2b0051470f57116eafe — Verify cache withdrawal authority with intact public wire receipts
- 964adbf6d3a95234d736c400d7ac71b9d2ce9a6d — Merge commit '542d2901a57a9c486154e2b0051470f57116eafe'
- 3c1102e95f7c4bb90f35c06307a0e3305a39eda6 — Implement separate operator and consented export permissions
- 48f68156daacb0fec89a425e576411fb1f0c65fa — Merge commit '3c1102e95f7c4bb90f35c06307a0e3305a39eda6'
- 81af75740cc863a5c99e0ca1600361972a0d784b — Define listener-safe speech projection and expression requests
- 3bef91a610805fd46275be9e4581b227704a7a00 — Merge commit '81af75740cc863a5c99e0ca1600361972a0d784b'
- c6e9a2bcab16bba609dddc09babb6298d7a38bad — Define client reconnect identity and freshness contract
- 8eafe326e86c845498856be44696ce9117a31082 — test(tempo): qualify logical presentation and wall clock separation
- d2d28ec8fe046aed5cfea3840eb897bc586f33d7 — Integrate tempo clock separation contract
- 170dd5771b475f90a212eefcdf3aa42114cbee5f — Admit explicit current conversation topic and disclosure scope
- 0d281d8a0dbb7a72a50f93f4c8b5254712a420f7 — Integrate explicit conversation permissions
- 79f78928851c4881bf782559ac397cb7858f037b — Add source-bound media continuity and prepared tier selection
- 5f35224b1d0c3c0cb41b874b88a3fa52677a5961 — Integrate versioned scene item and NPC continuity
- aa86d548c492903e048507c759af6b6cf6568678 — feat(tempo): stage bounded impulse curves and decaying inertia
- eeedf3f9226d00a9326c26df8653cee9387e24ee — Integrate bounded tempo impulse and inertia limits
- 2488581456a9d5d86b55e50d1730f1999fcb2494 — Add bounded uploaded content candidate validation
- 6f0c8c526355123677d0e4b6f1bc44c49894affb — Implement bounded content import validation
- 831e7d240371b67ecb696e750e32f5d482e829ad — Add source-grounded encounter escalation and reuse selection
- 0af49b226c7bfbb804570a474c77508083b89a27 — Merge encounter escalation subsystem
- b645d1c20ee527f55efeca58755b21c3125c574f — Gate critical celebrations on admitted committed outcomes
- 27f7b4fddb5e3e4b6f2c10f686e114e80491b9ad — Merge committed critical celebration admission
- cd948d0a36786289e5fe7bcfedcc6d1f23ea7614 — Define safe dialogue dispositions and explicit native confirmation
- 67c185e7732094aa92d8c5eede1e67f7122a8c83 — Prevent dialogue requests from dispatching pending jobs
- cf94ffd9ada6609bf808feaca2d4eabd6ce19dbc — Fix mounted dialogue fixture database scope
- 6914cbdfc9ad138164dfb147a724a71873900577 — Fix dialogue mounted controls for current journey offers
- c3d7643ac1c75d0d44d70d656ab66413197ae292 — Merge mounted dialogue confirmation qualification

Next block baseline: `c3d7643ac1c75d0d44d70d656ab66413197ae292`.

## 2026-10-07T16:38:04-04:00 to 2026-10-07T22:38:04-04:00

Range: dd62a0330ba21796c2b33e461acb61bee5b246ba..363c1745eb4dfe4e2bb6a60688dc398d19666e3f

- ffdd8b63f4c819a9311f2054386c6c133f089fc4 — Define source-bound battlefield objective and escalation policy
- 95836ca46743348f86035f0a9566e5fc778d94f0 — Define source-bound encounter admission and failure exits
- 570600858551de5defbc421f0e27a083ea4850e2 — Define bounded Intent candidate and step execution contract
- f228d16192ee8e9fdf003dee9ca873199eddebbd — Merge bounded intent step schema contract
- f7321cd4b65f342c9b7ec5715bb0df178d9cc9ec — Implement canonical affordance lookup and target admission
- 1e2c0f248c42da8f711fb07d2d2b4b106ceb086f — Merge commit 'f7321cd4b65f342c9b7ec5715bb0df178d9cc9ec'
- 8eb8fb12df3e8a63b4494fb079457e8f9d2680cb — Define Combat cancellation and basis revalidation contract
- 9505972339cc4bf90bc9e040d56f6599566df9c7 — Merge commit '8eb8fb12df3e8a63b4494fb079457e8f9d2680cb'
- 16bb6d47670920ad6186c064324baeaa6c076adf — C-df-types-BOUNDARY: freeze candidate contracts and consumer fixtures
- 363c1745eb4dfe4e2bb6a60688dc398d19666e3f — Merge commit '16bb6d47670920ad6186c064324baeaa6c076adf'

Next block baseline: `363c1745eb4dfe4e2bb6a60688dc398d19666e3f`.

## 2026-10-07T10:38:04-04:00 to 2026-10-07T16:38:04-04:00

Range: c0c0425a6fd28c4bc411569d636bdcdaa5804c93..dd62a0330ba21796c2b33e461acb61bee5b246ba

- 9b08bc073b65feb85a4c696653d3c8e13161d6a5 — test(knowledge): preserve canonical truth across provenance recovery
- a1a721cc9a5305f03b7acdeebbac639b176a90f2 — Expose rules explanations from selected handler provenance
- d1848c0c9c75b1e1d27b12467a5dcb22cfab29b2 — Define explicit claim ownership and witness disclosure contract
- 2a097c3cbf3fb29a56110b568bde773d319626c5 — Validate narrative convergence and persist intervention budgets
- dd62a0330ba21796c2b33e461acb61bee5b246ba — Merge commit '2a097c3cbf3fb29a56110b568bde773d319626c5'

Next block baseline: `dd62a0330ba21796c2b33e461acb61bee5b246ba`.

## 2026-10-07T04:38:04-04:00 to 2026-10-07T10:38:04-04:00

Range: d6648ba329750c0826b369b36879962cc7d9d128..c0c0425a6fd28c4bc411569d636bdcdaa5804c93

- f65d963b7f217be6d3f1c77d0487dd93a1f4fd1a — Define source-pinned replay inputs and canonical checkpoint hashes
- 12d96e97625e2d9517f7da0fe3dc0d42d3f14d7f — Define bounded source-addressed encounter challenge contracts
- 5ded937597c95f3efbeab56c8039acfe6c085f33 — Merge commit '12d96e97625e2d9517f7da0fe3dc0d42d3f14d7f'
- e4d5a66c19ec3612596a7deb5348e9fe82996875 — Persist NPC identity, relationship axes and obligation lifecycle
- c0c0425a6fd28c4bc411569d636bdcdaa5804c93 — test(narrative): verify alternative route and refusal contracts

Next block baseline: `c0c0425a6fd28c4bc411569d636bdcdaa5804c93`.

## 2026-10-06T22:38:04-04:00 to 2026-10-07T04:38:04-04:00

Range: b1ebc9e71e1897fd7fda14fdbfbecb527e3345c9..d6648ba329750c0826b369b36879962cc7d9d128

- 894563102e8e616acd47e43fbc6bba21b7619dc9 — Verify session logical-time and wake contract
- 9dda173b50432b2bf2448ca1fd91e24a2f77e751 — Merge verified session timer clock generation contract
- d6648ba329750c0826b369b36879962cc7d9d128 — test(engine): enforce dev-only test control authority boundaries

Next block baseline: `d6648ba329750c0826b369b36879962cc7d9d128`.

## 2026-10-06T16:38:04-04:00 to 2026-10-06T22:38:04-04:00

Range: 2d2cbae3b11383e726e46187e504638196403a57..b1ebc9e71e1897fd7fda14fdbfbecb527e3345c9

- 8ab9d6aa66af8537edbce20ce31d22e42f31fa88 — Define perception limits for tactical ranking
- c3396e81d031d0633c514d27b36fb730cdd0f87a — Define rules-constrained tactical intent contract
- cad5f8af5becf6a0a44b99e1665f7e0e89cc8b64 — Test planned RPC inventory and generated descriptor ownership
- 6b44997a7dc70843bca299bc10e005889b7ad048 — Test generated catalog claims against compiled dispatch policy
- 8d18fb25575cd305c3ba4f32e0e20ec858013e75 — Verify paused-world clock admission and schedule replay
- b1ebc9e71e1897fd7fda14fdbfbecb527e3345c9 — Verify typed rules resolution envelope and staged invocation

Next block baseline: `b1ebc9e71e1897fd7fda14fdbfbecb527e3345c9`.

## 2026-10-06T10:38:04-04:00 to 2026-10-06T16:38:04-04:00

Range: 6566ef1e2e295a695dcf61a797a988659099d141..2d2cbae3b11383e726e46187e504638196403a57

- 63ee4132a1abccfc944d5a3ea6579dac04dd3959 — Bind registered movement handlers to their fixed source
- b0418e86ae0b2104f1ddcee3bb9de71464ccee00 — Refresh recovery owner lease after grant revalidation
- 05484eff8f754934c13ee0895878273bb2c51cfb — Require canonical accepted reaction fact ordinal
- aef09f9fb3bd7b4854c20c65c8d686bf235d46fc — Integrate movement and recovery reliability with retained checkpoints
- 884f361b20aac49661c1ca560ef330d812d5feba — fix(session): retain authorized operation lookups during uncertainty
- 2d2cbae3b11383e726e46187e504638196403a57 — test(model): preserve canonical facts across observer updates

Next block baseline: `2d2cbae3b11383e726e46187e504638196403a57`.

## 2026-10-06T04:38:04-04:00 to 2026-10-06T10:38:04-04:00

Range: c038b2cb1328deb77ce7cdd1611cf9d1d0e0e4de..6566ef1e2e295a695dcf61a797a988659099d141

- b66d25ea5eb980de996fd753389b2d7559d64d80 — Connect encounter objectives and fence restored gameplay state
- 89b39b790891a6e20d4a543c803de5550f4648cf — Connect campaign scene image resource ownership
- 49ba8fab6ba9c041830f0b29e41241ed81891397 — Preserve operation facts and pending intent identity
- be5c73f6bb21a64eab643f06243bf2614b0630a0 — Connect native story and combat selection
- aa19994ae9765def66aed1c14c3c15d394b4247a — Connect public scene rendering and continuous gameplay
- 0a595132b59a82dec1325bd2c3f49f29147c8442 — Reject changing asset bytes during publication retry
- b74a68a7ef2cf09e70d968fbe0dbdcf35413444d — Prevent queued inputs from starving due session work
- 3e4484af3adcd5a88516396f5b51098015612656 — Preserve admitted character-reference mode across default changes
- 7593e90c39b3011bf1530ddf93523740a9be684f — Merge verified asset, session, and reference-job reliability fixes
- 6566ef1e2e295a695dcf61a797a988659099d141 — Preserve retained bookend mode across configured defaults

Next block baseline: `6566ef1e2e295a695dcf61a797a988659099d141`.

## 2026-10-05T22:38:04-04:00 to 2026-10-06T04:38:04-04:00

Range: c165da58ff8d656e820436c123151e03e7872e26..c038b2cb1328deb77ce7cdd1611cf9d1d0e0e4de

- f29eec9720f48943579e262b7ad2cddc95b1509b — Add audio and scene rendering with narrative and client recovery
- ec67c03385fbd3059423bf3a9cb1e151a2f82bad — Connect engine staging and browser media lifetimes with commerce validation
- 77fbefe1d07ec01a995e25a8e26908eade794c73 — Repair causal staging, media lifetimes and public asset delivery
- c038b2cb1328deb77ce7cdd1611cf9d1d0e0e4de — Guard durable projections, causal intent bindings and media replacement

Next block baseline: `c038b2cb1328deb77ce7cdd1611cf9d1d0e0e4de`.

## 2026-10-05T16:38:04-04:00 to 2026-10-05T22:38:04-04:00

Range: 1301baefbae2f75751eab875064c5894d00ec79f..c165da58ff8d656e820436c123151e03e7872e26

- 2505763463e74b15405786e1c21492d5b309aa0f — Wire native gameplay and harden subsystem lifetimes
- 3717cc044896694997ff64672735582a1128a38e — Connect courier reactions and harden transport and rules
- c084eb47b4a4d474a80026ec405802804ef05093 — Add tempo elapsed staging and harden gameplay and asset boundaries
- 0922abae3f25e2c90fb4948a1a7302ab9fe36ed4 — Add spotlight and pacing selection with tactical and locale consumers
- c165da58ff8d656e820436c123151e03e7872e26 — Add fatigue staging and committed presentation with grant recovery

Next block baseline: `c165da58ff8d656e820436c123151e03e7872e26`.

## 2026-10-05T10:38:04-04:00 to 2026-10-05T16:38:04-04:00

Range: 5f9b9fbdb46f56c5139c9df53cea6148bc9c3424..1301baefbae2f75751eab875064c5894d00ec79f

- 078bafc905acf0454b6d01ca1dfcf8bf97f5d827 — Recover narrative completion while players are idle
- 5d0eb744caf4ba9a4ae0d154d9c8d0c797c67929 — Validate encounter participants before initiative
- 302fc910151670be5969a6136b30f1c15347853e — Inspect registered courier effects before persistence
- 7a068a90edbf60c30dec3231a0127c3c0ddd0bce — Stage obligation fulfillment from committed canonical causes
- 43ad22429f36a976081eb6e189fdefa824d66b88 — Filter canonical facts through current observer scope
- 051c64419f2cac81164e3a918e08ae09e533d1cc — Route offered semantic responses through engine admission
- 1301baefbae2f75751eab875064c5894d00ec79f — Add eight validated engine subsystem boundaries

Next block baseline: `1301baefbae2f75751eab875064c5894d00ec79f`.

## 2026-10-05T04:38:04-04:00 to 2026-10-05T10:38:04-04:00

Range: 7d6e79c7a99005b6a4806e5b0e4a8062de813c60..5f9b9fbdb46f56c5139c9df53cea6148bc9c3424

- 5f9b9fbdb46f56c5139c9df53cea6148bc9c3424 — Keep combat rounds independent of rest and travel time

Next block baseline: `5f9b9fbdb46f56c5139c9df53cea6148bc9c3424`.

## 2026-10-04T22:38:04-04:00 to 2026-10-05T04:38:04-04:00

Range: 546c4af886faca68765953343220eec9dc72a813..7d6e79c7a99005b6a4806e5b0e4a8062de813c60

- fbc4cdd8a9fdac1a5c571177925ad7a1ab383f5f — Restore saved gameplay across native server restarts
- bc4d315eba5a20a87469b2a7b0316eb3e3734821 — Connect source-qualified short rests to durable gameplay
- dd8be6153ea8480e2a22b6ab8361345780bfa8d2 — Execute durable prepared courier narrative jobs
- 7d6e79c7a99005b6a4806e5b0e4a8062de813c60 — Continue victorious parties into the durable Harbor Inn scene

Next block baseline: `7d6e79c7a99005b6a4806e5b0e4a8062de813c60`.

## 2026-10-04T16:38:04-04:00 to 2026-10-04T22:38:04-04:00

Range: dfa5451fb80d07ae77e30dc047d6213549f68e9d..546c4af886faca68765953343220eec9dc72a813

- 304ea7c02af56e031ac86502742dfa52a468e3be — Handle missing and stale asset delivery outcomes
- 5de82abe8007058e8530e0a4bda325f5e9d61db9 — Add complete two-player gameplay journey and demo
- c914302feef64861aaf8a7eae79f06e7e2797255 — Wire narrative progression into accepted gameplay decisions
- 546c4af886faca68765953343220eec9dc72a813 — Recover durable gameplay after lost database acknowledgements

Next block baseline: `546c4af886faca68765953343220eec9dc72a813`.

## 2026-10-04T10:38:04-04:00 to 2026-10-04T16:38:04-04:00

Range: 723b29a60de1e8e0426ba41e6e42264202c46d54..dfa5451fb80d07ae77e30dc047d6213549f68e9d

- 57f92eae83a9ee60f85e3efa62eb6bd5927ec396 — Integrate API admission, client connections and exact asset resolution
- 13a5152b42ecc2dc6fa6714eaa0077c141068e06 — Test actor fencing after an unknown PostgreSQL commit
- 15b2595a310d741e2c07ef10e1a5b41f807fc645 — Merge verified PostgreSQL actor uncertainty tests
- d9591a232e0462f2f225833312e0d464d8ab82f3 — Integrate character appearance and verified scene images
- 1622d598ccdce15529337c25685860fa145f40fb — Capture cosmetic character appearance and public summaries
- d7a64f1270270dc8102eeda7e53ad636a6604f7a — Synchronize synthetic character confirmation across both client projections
- ee6432a9cc4508726caa921409846f30f5fb4f28 — Mount verified scene images in both Rust browser clients
- 4c2ac625341f084436a09a195a2375d08892c93a — Reconcile verified character and scene-image branch histories
- d5f97e7b8cc069712d886f47cc46b3fe338bb459 — Add an interactive harbor-to-combat gameplay preview
- c1393d9103dd9370bbc936e58c0020ad49947537 — Improve exploration framing and handle missing character artwork
- 478abc2820275ee104a198328c8fda1bf56cd991 — Keep narration before phone scene choices
- d84d1ff700b4bab6e836e65e95eca09747de78eb — Extend scene preview through aftermath, campfire and journey
- dfa5451fb80d07ae77e30dc047d6213549f68e9d — Add real harbor investigation and e2e gameplay recording

Next block baseline: `dfa5451fb80d07ae77e30dc047d6213549f68e9d`.

## 2026-10-04T04:38:04-04:00 to 2026-10-04T10:38:04-04:00

Range: af19148dee48df78da1c2acddd77b100ba93458b..723b29a60de1e8e0426ba41e6e42264202c46d54

- 6a6b18ecde8ed76bd3ab2158e0d1846189b8cbcc — Add bounded verified client asset cache and revocable leases
- 00c4611e25d31eefb871d14243f5dab46dcb2b29 — Connect durable native session submission to registered engine boundary
- 058f2000fe96f736d6be80a49f852b46d82498cc — Integrate qualified native session submission with verified client assets
- a32b35e8d7e719dad91cbb0d7474ca48b29ced1c — Add reviewed Mara four-view character reference sheet
- 4b28994b1c9d07080c34771e33e9c439b1041112 — Add reviewed Mara harbor scene using saved character reference
- 78d2cd6d585ca2d95cc9cb1da89c66e9c229d97d — Add reviewed Mara portrait derived from saved reference sheet
- 374ff1e3a312764f785bfb2addbc972df95d072d — Integrate native PostgreSQL session persistence adapter
- 99b961d2f60464e2e4e47b095c759f8e6d36c02e — Fix Join fixture input lookup against the mounted controls
- c21f6cf065d9475afd9c2518df40a391ed8fceb6 — Redesign combat clients around cinematic scenes and compact actions
- 9468a69b496d39142a37828878504634d3f7e224 — Polish both character creation clients with cinematic campfire themes
- 9cc9f1ea1baef4aa7617e19040b1b70728c6a484 — Restore scoped reconnect focus and wrap narrow Join narration
- 18bd83fe5cd3ca488a53e64ff061692c4f9a340a — Add versioned generated lantern-keeper portrait to existing character cards
- fc2b623ef096dc0b0e5b6ae8583517c8c82cb7b6 — Polish character sheet campfire presentation
- 3c4f6ea7be82762ed9c35606c284add6173ac7dd — Document pinned Rust toolchain targets
- 723b29a60de1e8e0426ba41e6e42264202c46d54 — Reconcile superseded UI and toolchain branch histories

Next block baseline: `723b29a60de1e8e0426ba41e6e42264202c46d54`.

## 2026-10-03T22:38:04-04:00 to 2026-10-04T04:38:04-04:00

Range: b65587e6c446eb8f5f9a1b2a2501cd0de939581c..af19148dee48df78da1c2acddd77b100ba93458b

- da1811981435cc7ac173b1417b52dbffe8be529c — Redesign combat clients around cinematic scenes and compact actions
- ff4df77ccc4a0c0ea30909f849e70b06591430a1 — Exercise persistent role shell inputs, pending states and ownership replacement
- 124a60180e1083c078e0777ba66415f6d81f5331 — Polish both character creation clients with cinematic campfire themes
- 28e889ae91f59ccc50bfecc53d4153b3bb03119c — Polish Exploration clients with warmer scene-led presentation
- 76c2015cdee1667c1ce6a1396269111bd4147f4b — Refine Exploration scene hierarchy and phone action layout
- e8633c6ce034cc6421a757b6328541323bb9da2d — Improve Exploration accessibility and narrative composition
- 8e940e66a340822da53c8db0b84d345886936d0f — Combine polished client phases, portraits and reconnect focus repairs
- e309c9c0dded2d9b613f370ff39b13a006509a33 — Checkpoint staged gameplay rules, combat and engine pipeline
- a1e420d3b8e53b2e151a98005753574f82026bbd — Stage reusable character references after accepted creation
- d7900d137a988bc692d8418223abf6e5ff984bc8 — Integrate gameplay engine and reusable character references with client UI
- 693248336f397264d25bede3b432936b5e7c5baf — Fix client status contrast, narrow Join wrapping and narrator fallback
- 323637055e3184f943d2537aa0bda3580ec61985 — Merge verified client polish with gameplay and character references
- ca31e72bf956d42bc5b9b8f125e395a19fe47de5 — Preserve character reference reuse after mechanical choices change
- af19148dee48df78da1c2acddd77b100ba93458b — Merge tested character reference continuity repair

Next block baseline: `af19148dee48df78da1c2acddd77b100ba93458b`.

## 2026-10-03T16:38:04-04:00 to 2026-10-03T22:38:04-04:00

Range: 1ff6e69e582a494980575bd161ae3be5dbee101b..b65587e6c446eb8f5f9a1b2a2501cd0de939581c

- 6571ff79854043c1413a2a7c99c9e01374c6332a — Add interactive campaign UI demo video
- 3a92bb234866008043936221fff0bc8041b2a65f — Add DungeonFlux phase UI asset kit
- 3dda8846a51ba4d32478d2a5767104bda9d352b9 — Checkpoint interactive UI phases and dual-client character creation
- 927a53ac505fe0e6f4fd643bbebce74f51d02cab — Add persistent character creation mounts for both browser clients
- c1f5bb632ad5efd5fd5c8a73185bda933964a9a3 — Mount player sheet navigation and exploration for both clients
- 8e0715b8b7098b7b2a809945caaa0e3ff4642e47 — Fix browser-target UI fixture and draft cleanup checks
- f03e965a9757eea62dbc1bf82f5e1b33a960dd98 — Mount combat and session overlays in both browser clients
- 875b6a5a99b521614a88553c7363b645df6f2223 — Mount persistent join and lobby UI in both browser clients
- aabb6c2cdc2dca493de57e9ddea94b108e263631 — Fit combat and overlay panels and handle missing scene art
- b65587e6c446eb8f5f9a1b2a2501cd0de939581c — Connect player and display UI phases in a persistent Rust shell

Next block baseline: `b65587e6c446eb8f5f9a1b2a2501cd0de939581c`.

## 2026-10-03T10:38:04-04:00 to 2026-10-03T16:38:04-04:00

Range: 6ba2d9cc5bf4bb4eababe4028e95a9cf76d731fc..1ff6e69e582a494980575bd161ae3be5dbee101b

- 1ff6e69e582a494980575bd161ae3be5dbee101b — Import ShellHacks concept art and build cinematic campaign UI

Next block baseline: `1ff6e69e582a494980575bd161ae3be5dbee101b`.

## 2026-10-02T22:38:04-04:00 to 2026-10-03T04:38:04-04:00

Range: eaf35af4273cc714c3c01d3a939af18237458113..6ba2d9cc5bf4bb4eababe4028e95a9cf76d731fc

- 101521e643884e8be935bd4759622deafdeaa870 — Implement shared browser token and layout primitives
- c9f046c39d59dd62844994da25bb9b89f52355dd — Keep native UI action buttons in keyboard tab order
- 420ede825ccc04d4cb30c694999c523a54181eb4 — Integrate bounded Rust source B-C-df-ui-I01
- 9778b8e552b0104379d7af7e23cb796b5e20ba1f — Implement source-pinned rules handler dispatch
- b9d82c32487898766c6a4bed13646a99779bffdc — Integrate bounded Rust source B-C-df-rules-I01
- ad20ca9fa8e01b8a428c933c2fdeb2b0dd6d3e35 — Add accessible controlled input and action widgets
- 6ba2d9cc5bf4bb4eababe4028e95a9cf76d731fc — Integrate reviewed Protocol WASM bindings and upload status propagation

Next block baseline: `6ba2d9cc5bf4bb4eababe4028e95a9cf76d731fc`.

## 2026-10-02T16:38:04-04:00 to 2026-10-02T22:38:04-04:00

Range: 45aac097ea2317d93b2d8f3eeeb2a9eff2babd9c..eaf35af4273cc714c3c01d3a939af18237458113

- abf20ca6bcc51994c32ed5a250956bd816832447 — Implement bounded complete recording admission
- be96dcc4ca0d6da456fe8a75bb7f2257e5e184d2 — Integrate bounded Rust source B-C-df-ai-I03
- da73000c4a68b7d9727efef129f4b77fe4158fe9 — Implement prepared and replay artifact lookup
- 279fac6603a404e0b1db38ce3a2a899f42532899 — Integrate bounded Rust source B-C-df-ai-I04
- fa1b6b0672487970fef8456452e45b4abac3c931 — Implement bounded encounter participant admissibility
- 3cf793bb5e3a702ce187dd0c04dce52d6c61d036 — Integrate bounded Rust source B-C-df-encounter-I03
- 82f02aa8fb350fba6bcfe31ea79dcba7c7e09a2a — Implement bounded guest bootstrap invocation policy
- e30f0a7602d486f72ca1b23e3efa3bb8e54cacb7 — Integrate bounded Rust source B-C-df-auth-I01
- d9e21837dfb06be52ffb0b5dcb34355c18d53a6d — Implement current membership scope and role validation
- 0bc409141459df2bee20e8245181c3e981cca6be — Integrate bounded Rust source B-C-df-auth-I02
- e02ffd24cd1738cf0b0b29c005253f9b0447f427 — Fence credential rotation and publication against current authority
- 9c5c7dfea68ebfcdc3bee0da87402b5fd0a58aaa — Integrate bounded Rust source B-C-df-auth-I04
- a998a1127f6c173e5471afcb355e7262af5e1158 — Implement bounded content graph validation
- 4b5e385e78bf230a549c0024d4a446723c02ac5c — Integrate bounded Rust source B-C-df-content-I02
- 7e960c8d9cd0423d94ca05803d979d8833d1764f — Implement bounded immutable content catalog snapshots
- 443121d420ebc3efbef93a8d1b9dd3245bebab53 — Integrate bounded Rust source B-C-df-content-I04
- af651d285e6e029d284b158d9a0b4985d72536e7 — Implement atomic locale catalog version loading
- 963c59bb746e9fbbbd59bb62223342a65ca8e808 — Integrate bounded Rust source B-C-df-locale-I04
- 44e76ed87c5a75ee65f7b993dbf2b20ab30747b2 — Implement explicit voluntary refusal cooldown
- 0379d60e61cbe29a1e404dbd63fc8e84a5ecb497 — Preserve bounded refusal storage when staging cloned candidates
- 8c8a4b241bef29816f4d8de9934f94a7c99e7ca9 — Integrate bounded Rust source B-C-df-experience-I03
- dfb7dca14b57d5bd468adc554cf23a736c1c21c2 — Implement independent virtual logical and presentation clocks
- 8826822c133ef99bcb712b8e30e440091d168309 — Integrate bounded Rust source B-C-df-testkit-I01
- b3a698e3a49cb8fb57e6ddd518c2d0f1ff111e61 — Implement native tonic incoming admission and generated loopback proof
- 6bbac4fa5e54b8a788613864a16f9b8d83ba1410 — Integrate bounded Rust source B-C-df-rpc-bridge-I03
- 280fcf267abfe9f09a956714bcb2e974f39ff4a3 — Implement canonical immutable model checkpoints
- fbc921539e998bb210b807fd5a14e4eab96d0aab — Validate canonical checkpoint record ownership and request bounds
- 6891ca5c61c9c98204f08452397f9c8381e324c1 — Reject duplicate canonical graph and record identities
- 018a70a6728b99b266037b02777a80d1cc1430bf — Integrate bounded Rust source B-C-df-model-I01
- 86aceddfdcf429807fc9c92a870fcde6c81437ff — Capture dispatch context and retain asynchronous child span links
- a8dcdd34c619868f6539eb84c4cd58c615a02847 — Integrate bounded Rust source B-C-df-observe-I02
- 22330be553973fc55d97ae5aed769f240d2e1ad8 — Test frozen generated native RPC bindings
- d5650e403c72eeaef65cfada509959cf27eb7748 — Integrate bounded Rust source B-C-df-protocol-I01
- 8f067383eafffbcebfa94ef7c9d59aee6063780c — Implement bounded safe browser diagnostic capture and upload lifetime
- 53c0daef70cd321a966f2ef620e51745cebfc604 — Integrate bounded Rust source B-C-df-observe-I03
- c9cb6544481e668f92e328a32bf8df667a46e702 — Implement verified immutable asset byte publication
- b29e00e6a499c2a4b6ee8465df2ba9aec2ff3402 — Preserve owned asset promotion temporary on collision
- 0f3e151e14e9f44d958c60992893a812ca2066fb — Integrate bounded Rust source B-C-df-assets-I01
- 30f7ad957d82edc2bea46a41b49671973f25cf17 — Implement bounded session actor inbox and reducer loop
- c88758991b8d6db4e098dfd1385055b5db220f21 — Integrate bounded Rust source B-C-df-session-I01
- ba42c8aa24fbd9fb00bd94a655cb3f623ec7b799 — Implement bounded canonical world due-event selection
- 99f482ac4126c4f1c2acd06e1af9cb9992727b2e — Integrate bounded Rust source B-C-df-world-I01
- db7e8bec9b17a0ad63cf6c54ea9f57a767785f40 — Implement closed model command payload validation
- 0d6352dad9ad352876160ca4e977b530d76b8298 — Integrate bounded Rust source B-C-df-model-I02
- d0eff45274fa9e28d731508ab675804fe9db4c1f — feat(testkit): preserve supplied dice and semantic replay records
- 2dd4b36fd56fc58fd97fb4606d0ab0fb318295f7 — Integrate bounded Rust source B-C-df-testkit-I02
- 91fe53c1ba6880a4ea0be1aefece67831c2d72fd — Stage schedule destinations through accepted logical time
- ce7766028ff984297c511fe2594767cbd27a81a7 — Integrate bounded Rust source B-C-df-world-I02
- f8f4f414e9e119dc227c53ddaca38905ae78dc0c — Implement bounded current-authorized asset range reads
- eaf35af4273cc714c3c01d3a939af18237458113 — Integrate bounded Rust source B-C-df-assets-I02

Next block baseline: `eaf35af4273cc714c3c01d3a939af18237458113`.

## 2026-10-02T10:38:04-04:00 to 2026-10-02T16:38:04-04:00

Range: e01d7ba0ae36d34d03b4ddaf2a0647e552bc4c82..45aac097ea2317d93b2d8f3eeeb2a9eff2babd9c

- 41176ab40995c13e2d990b140870764f2d1b8490 — Implement typed safe catalog placeholder formatting
- 1cd914d1bd68165d6e05fccb48b1fa8ba460cb60 — Keep typed Locale format data separate from markup and commands
- fb09789ed1bfc16540e8426f8539a17e4d336904 — Add shared crate composition for parallel Rust implementation
- b2ed690a6ab9a38e561087d072c9acd6e4306751 — test(rpc-bridge): verify native tunnel partial byte ordering
- 354614e32f4861d38e1618f8f503932b13562eb5 — Exercise bounded RPC native partial byte-order and lifecycle regressions
- 1baacd03a6b769f1563db66c800c4723f7749030 — Implement monotonic client complete-view admission
- edc9cb668f3dac7a8fdebcc12cb6cc3cb0824eed — Integrate bounded Rust source B-C-df-client-I02
- bee0d2eb7f1c6197134516948a8e58ce8bab728b — Implement uncertainty-safe operation receipt lookup
- 83805a77fb647993f99d84e918d381f860750546 — Integrate bounded Rust source B-C-df-client-I03
- 130eda00148e56327b6589be3163260a57924a90 — Protect speech capacity with bounded ranked media scheduling
- 6bf319870e3e1ca0d15c3f667c6e319d875c27db — Integrate bounded Rust source B-C-df-media-I01
- 02a6c37048b0c5551763a831db55986407bf7d6d — Implement bounded media cancellation and stale completion fences
- c46cfef536c7a27f89a7dd18979bfb5173799e65 — Integrate bounded Rust source B-C-df-media-I02
- 2c01757cfea5ad49676dca6159dc176074aa3d20 — Implement attributed belief update validation
- 7919b3c5526a6196acd9565a3613868b67260b75 — Integrate bounded Rust source B-C-df-knowledge-I01
- c92611ba5419497d8c02c78a1eaad047825aeccf — Implement bounded owner-authorized knowledge candidate ranking
- 299eb8ae9006cfe99fed46532a0486a889a9ce31 — Integrate bounded Rust source B-C-df-knowledge-I02
- a47a5d0e07a71b61e1d062e00094cce26e6b2788 — Implement independent relationship axis proposals
- ee487b8c10b749b707a524949f0fd711a4e2097f — Integrate bounded Rust source B-C-df-interaction-I02
- 370b2043735994953dde9a6b70f1b35ad2dea70f — Implement provenance-preserving obligation lifecycle proposals
- 19693bf6d2bb627d5d0d887edaa61a0f755e99e5 — Integrate bounded Rust source B-C-df-interaction-I03
- 9362e2444115859f0ba7f5036a92f65b8f73b7cc — Implement bounded accepted activity window aggregation
- d00c7f1ea6be6eef4ecb143ab0b36c5424a7e298 — Integrate bounded Rust source B-C-df-experience-I01
- 7d568f476bced6d84cf31a89a3eb6a9cfba30bd9 — test(telemetry): distinguish exporter failures from caller results
- 9cc8473156e87626c6114647933b7e7d610d55ac — Integrate bounded Rust source B-C-df-observe-I04
- caac22da13cfa98ea1a2f0961b1ec74df058c040 — test(telemetry): verify disk receipts and crash recovery
- 2017dcb8793e7c097895e69f3a9d1622676041be — Integrate bounded Rust source B-C-df-telemetry-I02
- 65b9ca7e5b35d4b097b21bf0dc30ab36a0411a61 — test(telemetry): qualify quota refusal and accepted-work recovery
- 45aac097ea2317d93b2d8f3eeeb2a9eff2babd9c — Integrate bounded Rust source B-C-df-telemetry-F02

Next block baseline: `45aac097ea2317d93b2d8f3eeeb2a9eff2babd9c`.

## 2026-10-02T04:38:04-04:00 to 2026-10-02T10:38:04-04:00

Range: 38f6983c8f9df39610c6a67acc00bc29084e5f30..e01d7ba0ae36d34d03b4ddaf2a0647e552bc4c82

- d31d2828402ee930865f3cb4c44a234afc96954c — Record six-hour parallel integration work block
- cbc4d8eb28d74539ac670b390030caeae0280c18 — Reserve public and operator protobuf namespace boundaries
- f4da18692d0a5c49d867a429c35ce120ebfd5e6b — Integrate B-C-df-protocol-D01 bounded decision
- 34a3745e89814f82c49ca71cfbab205c9b0993a6 — Specify enum unknown values and explicit field presence
- 9c9110c283cf6f596c4a3b15ae53ad0620cb87a9 — Integrate B-C-df-protocol-D02 bounded decision
- 37c50713b1625cd9cdcfb05b78fbe0cc7f933ab6 — Document recovery revision and strict write expiry decision
- 49efeaf5b4f3aefdbf970606a608f2a6270e60f2 — Integrate B-C-df-protocol-D03 bounded decision
- ad49697b8f3668199ab372ddfd18f4ecbdf4dc67 — docs(df-web): define persistent route disposal contract
- 0bb297f340f081d31bad74b298a839d7e20dc018 — Integrate B-C-df-web-D03 bounded decision
- 992bfd01195f2dda28cac0c5e1edf40ea0f2d768 — Define bounded effect and trigger composition decision
- 1319e091270dafeedc3cb0712ad74ec4ce0f2ff2 — Integrate B-C-df-rules-D02 bounded decision
- 0848b954dda04462c25524f94d67064dc6d572a3 — Define server geometry and legal-choice query authority
- 60df2ca35c93d97195e3583f82054d8a81156745 — Integrate B-C-df-rules-D03 bounded decision
- 8f0f3a83099ef2ec44684e2ff6a080f45c675a2e — Define deterministic bounded world catch-up decision
- 73264ca84a78ae6d8cb7b7bb59f204236a5202de — Integrate B-C-df-world-D02 bounded decision
- d3c9e03ebfc79055893502b976a87b6a11e83434 — Define session operation and job identity retention decision
- 7cac2ce112c88f960566567b103b290b92f5497e — Integrate B-C-df-session-D02 bounded decision
- bebf221c240a76a9d7c42a55e0f7064047f397fe — Implement explicit locale negotiation over admitted tags
- 3d37d4eddb2fe7e40905ee1da9b3b2cdd78a84a2 — Implement exact locale selection and disclosed fallback
- 73547435b5404c59bf5a755f7c8029c7807cea8f — Validate scoped span correlation and byte measurements
- e143b0bd5ec81bc7f31cf1a443265bcfda746070 — Attach admitted operation and build context to Observe native spans
- d83f83a5136cc29fc4c96a38359fbe059136d600 — test(protocol): exercise generated compatibility decoding boundaries
- 4dd3ba42a5a7f6eab7db26c145b1066584451226 — Test safe forward reading at generated Protocol compatibility boundary
- 70b34ef28d1bbc6d6e27f902e46f60cce349ca1c — Prepare bounded telemetry ingress accounting and boundary fixtures
- 93a17518974f8b2bc45509bf6a60b05b57fb6cd7 — Format verified telemetry ingress accounting and boundary fixtures
- 7e5e80cee10769f905fb218f13fa3cd78492c7d4 — Enforce Telemetry ingress admission and owned queue capacity
- 3790bb1871c3c3e167b10292493a11a43fa3e824 — Add checked locale catalog lookup
- 7ad3449df8a0ad9f323c38752e56b2c31a16a67f — Format locale catalog pointer assertion
- e01d7ba0ae36d34d03b4ddaf2a0647e552bc4c82 — Retain visible TextKey diagnostic identity in checked Locale catalogs

Next block baseline: `e01d7ba0ae36d34d03b4ddaf2a0647e552bc4c82`.

## 2026-10-01–2026-10-02 continued work — 22:38–04:38 EDT

Six-hour boundaries: 2026-10-01T22:38:04-04:00 through 2026-10-02T04:38:04-04:00.

Range: e8bbe087706d8f382ab92a96d11d4ee7be5cafa2..38f6983c8f9df39610c6a67acc00bc29084e5f30

- 8cb823eff46f81d0c3da37feedbbc9ce34ac3dc6 — Close continued six-hour integration block
- 4b38ab2fa35a8bad68ef4e9c09e5ec2696bfc5ca — Freeze exact money arithmetic and I03 consumer contract
- 6a3050df9c83a8582954ade5c56a19213ef1fbb9 — Integrate reviewed MONEY-I03-CONTRACT-001 contract
- 750e24ef5d6a7cc386f9650a628c626c48c73b4d — docs: specify remote mixed-room authority topology
- 0941a6bc507143a55c587b99f6b7dcc08b235ec6 — docs: repair remote topology retry and audio contract
- 1a535202640f382c29d800a8a0aca79f3f36af81 — Integrate reviewed B-F45-D01 contract
- 70f08ec656776b36c002fc43823d1b84f2f6dc75 — Document commerce transition policy boundary
- bd9a80c288198ca489132d44d1f9ba5edf846cf2 — Integrate reviewed B-C-df-commerce-D01 contract
- 7bb741f31e6dbe1019e311c35ada22b8ede028f1 — docs: define canonical commerce authority decision
- 0605dbbe214f114a7f99f104d9cd5c2aa31521ad — Integrate reviewed B-C-df-commerce-D02 contract
- 47715a3ac13d2bbed8b4a54bb7b64ece315546e0 — docs: define df-ai semantic and flavor contract
- 3c3ecd68cd1af8d390b12de8f4e0e098f564047c — Integrate reviewed B-C-df-ai-D01 contract
- ec9c05f83074e62a1f2bea2c85f88b092aced2ea — docs: define listener-safe expression context
- 479845c599ac12e62d089d85acd88dbd7f3324b3 — docs: format expression context example
- 924af3ec6cbfd08f62259720299e6d335af986ef — Integrate reviewed B-C-df-ai-D02 contract
- 93cfc93d9201999390fda59b55c2ed1d63ffb877 — docs: define immutable asset publication contract
- 7acdc275cadd818680b19a5b67b14cf7cc148770 — Clarify immutable asset version refusal ordering
- 989232793db3c0be35092837e998b442a6c75275 — Honor hosted object media selection for assets
- 0bbcc1fc73e59d35e320795ccef7422c3879a106 — Integrate reviewed B-C-df-assets-D01 contract
- 62f95adc39afeba2d903e71354bdd7eb67fa3d90 — docs: specify AFK and resume admission policy
- 778436d1522c7404e7dfb8f812d2c44c3acc9c99 — docs: refuse exhausted resume generation
- 8b6b3cdfe13f39dff2ce738e6179697aaefefe66 — Integrate reviewed B-F45-D02 contract
- d8380082fd8129b67e470e4c877ee8f199e7c41e — docs: specify F46 recap fact selection
- 9fa8243bea585c32ab93e94ec26497b9712c6c15 — Integrate reviewed B-F46-D01 contract
- 545801e7ff152d8637cc7c668cf3b74c263e0a20 — docs: specify speculative trailer label contract
- e24157ca71ca8bbca1ed4011114c8faa526e0a7c — Integrate reviewed B-F46-D02 contract
- 5630eeb3c79ceaed3ce2ac9d0832462b2426455d — docs: define AI claim outcome slot qualification
- 2718f594595319dff7798b0522775c71895d8cf7 — Integrate reviewed B-C-df-ai-D03 contract
- 2c05f2571902a1d23605587afee64e089d4a53d3 — docs: define authorized df-api projection policy
- 748508e4893fc4bead8567f5c6686c6233d0407e — Integrate reviewed B-C-df-api-D01 contract
- 2badff8198f16322670084f58ee7b46484b28945 — docs: define public and operator API service sets
- 2b447fcb1df0b57d8d56032bde2ca40010830ade — Integrate reviewed B-C-df-api-D03 contract
- 0280118c5735b191d449bf607401b0176cd3ea01 — Implement exact money and conservative liability arithmetic
- f5f10c56543ea2ffbabbcbdce6d4dc00733113da — Implement exact tagged money and usage arithmetic
- bdade349f7ac97c7684e501a3cdddec05c586512 — docs(commerce): define hierarchical liability contract
- d100afb0badfa2da22bc8a19db53c263cd4c9585 — docs(commerce): bind spend hierarchy to currency
- 0e3bf37d363945be1fa5d843fa93ab18b5186fb6 — docs(commerce): cover currency-safe settlement probes
- d440691d6b947ecb5402bf0c8e1ff8b3c6a1406e — Integrate currency-safe hierarchical liability design
- 2ec637ef9a32f6e84e93d9d9d2218ad97809a6e3 — docs: define df-assets open authorization policy
- efea6bc97e578fa77d990a0c68f1161da4680383 — Integrate reviewed B-C-df-assets-D02 design
- 1491d5015cb2ee94cac489c8c35eecc7f9d1a54b — Define durable asset backing and cache boundary
- 9bebaa91fcdbef501ba3c62ab9bafb5af8f66a19 — Integrate reviewed B-C-df-assets-D03 design
- 8222e4030c6a336c76ab79ca8a4d68449cb788b5 — Define immutable ContentPack publication identity
- 68b07b7d3e83d9c319463805f5f3f7fceaf370c4 — Integrate reviewed B-C-df-content-D01 design
- d4a5b987fc00106fcc60f046e68df7a9fba38025 — docs: define df-session owner fencing decision
- 96c2e1b6994db88d40b139f4aec16a7ea9887eab — Integrate reviewed B-C-df-session-D01 design
- 3d07c2cc825c5f5a4acd8195aa58716bef810cf5 — docs: define staged director composition contract
- d6bf7dc1e0230d3f2cf65c88059ad08ced2d02ef — docs: preserve required engine outcomes on optional decline
- 575df9c3a619e8ee68eecd6bbf3d4c5ebdd00c35 — Integrate engine staged composition optional-capacity decision
- 44744aafeb13301578a10b52106c933b46de9252 — Add native origin CSRF recovery policy
- 9d7ebd7de32c36c3e140723d08a67ad0a09f3cf4 — Integrate B-X01-D02 reviewed security decision
- d0f78ab158e792d403f556b22d57c452978dd995 — docs: define X01 media decoder trust bounds
- 1a107c0ea2c688a975435d26939e05b1cc6257cc — Integrate B-X01-D03 reviewed security decision
- d92d1ca5d64e066a4380ecbad199b89f6ad3cc0b — Implement bounded RFC 5646 locale preference parsing
- a3c31a00e7406898b0a82617fa7626dc0a4e4c94 — Implement validated RFC5646 locale tags and actual consumer tests
- 105aec9813b26c92dfa3a0ca5302816444e54e56 — docs(observe): define operation context contract
- 88a5326aedff436a6baa4a4e58d0bab501e3787e — Integrate observable operation context decision
- 2be2e6ec9f45eece840b81cf0f4f04951ce97906 — docs: define owned df-tools preview lifecycle
- ba8bb287e1e3cfcdabc0bc5682b54d5d789084dd — docs: define owned df-tools preview lifecycle
- 2022c90fa8b4f53b99eaec43d5e32f3e3b7205cc — docs: define owned df-tools preview lifecycle
- 4745fdd11b8e8a2a7b787b1fc5f2746911701125 — Repair df-tools preview owner release contract literal
- f38d70a01b7cb8903ae58c211a6090ad90463def — Integrate held preview ownership decision repair
- b1beda21538c4e83bdf72ac93eed383010974fb6 — docs: define telemetry segment retention policy
- c8b4217e2790e11123e0231a9cd604f97a9755b5 — Integrate native telemetry segment ownership decision
- ca13cbf8cb36a6436f43da8904cbc650a9d87f16 — Define pure diagnostic instrumentation handoff
- 87cb4d114b12cfda9d3b27dd21d54e8c872fc22f — Integrate pure diagnostic handoff ownership decision
- e72b18a55ae18bde118e0120bec194fac912d51e — Define telemetry spool receipt semantics
- c8e0c62a7636a24c8b354131176e5376a2cd381e — Integrate B-C-df-telemetry-D02 diagnostic decision
- 92c94f4348e8d047a2cf446d10ec0119e87f877c — docs(observe): define diagnostic field catalog
- 0ffe02cf8bddfd83306b849e113c4eb0225da95b — Integrate B-C-df-observe-D02 diagnostic decision
- f8bf04fd8ee68ce319bd50409362f01a7d27f959 — Freeze telemetry SQLite mapping and query scope
- 4c0e050c2d30e632bd3b32c51a92cfda52479e6e — Integrate B-C-df-telemetry-D01 diagnostic decision
- c17a8fa27cf1108568dc0f9072a44daf381a196d — docs: define locale preference precedence
- bd92c3bd8484bf19abfa677046c9adfa3c9d6e31 — docs: fix locale example ownership
- 4eda2a7c00926bd15c730362f8dc36671b899726 — docs: exercise LocaleTag spelling accessor
- 2029cdff17f54ad8c870fc0737614125f2612b3c — Integrate B-C-df-locale-D02 bounded decision
- 42a929b3a2eef5e39bff984c100db08721d46c35 — docs(locale): define typed placeholder contract
- d17fb14284d902eb405a26b8f444cb4cdad54f30 — Integrate B-C-df-locale-D03 bounded decision
- 9d32ecbb8150d214d8dd97b2007d57da70b98fa3 — docs: define df-web Rust WASM boot contract
- 1effd3872ccac7c7da8184370266bfd5dd6bc764 — style: format df-web boot contract example
- c4dc4b7f08e5f274936456e022bf9fbd06ba37b1 — Integrate B-C-df-web-D01 bounded decision
- 4e64ad555a35068ebe9475071592944b885e10e0 — docs(engine): prepare pending continuation ownership decision
- f6a7d05517a19a4c2ee0c136742ed7c58ef9a213 — docs(engine): verify pending continuation boundary illustration
- a761d1dadd53c73b1fc32309244075ffb9c352dc — docs(engine): retain diagnosed formatter binding evidence
- 61829e8b43cb6338f9188efbb406b68b52662b7c — Integrate B-C-df-engine-D02 bounded decision
- 5b84413ae6023636eceadf7c3401180f5194b756 — Implement held preview registration in native fixture
- c59b5e9a3fcc0416e8b0baf1abde82fd74e08646 — Format owned preview lifecycle with pinned repository style
- d870db00dc349425e8f977bdfb20c6ffb24bfd3e — Integrate B-C-df-tools-I02 bounded decision
- e9d50fe8a388d8b127c81853c79ef6446e3253a1 — Define principal and campaign authority boundary
- 822a11af4105c5072e7d23ece5d21a5c65a9ada4 — Integrate B-C-df-auth-D01 bounded decision
- 9aaca00485233bb4114c51c3ba2d271a08102a3a — Define bootstrap credential and binding lifecycle
- f3e486a0b701e696f5fbd406a661727b4d1b44bd — Correct credential trace proof example
- 0750952025ca041eea2af0ba0c12c24bf338409a — Integrate B-C-df-auth-D02 bounded decision
- ede965b74d16fc9fd958c0db3f67108d268ffc3c — Define df-auth current entitlement reader boundary
- 491c9333493415533323abd8f2b79dd34caefbe0 — Integrate B-C-df-auth-D03 bounded decision
- 7a7cfd64e953d3dd89ee270c8ae8ef7d884e46a9 — Define immutable checkpoint envelope and exact pin refusals
- 076e5d13b12fc460a41ca97a998254bb91c83a26 — Integrate B-C-df-model-D01 bounded decision
- 47daeb632f25c65db8af63087d7b29d02488632d — Define closed model input and effect ownership decision
- 7d04a55c4fe62324adbaa6f1b02ca1d23a2dde54 — Integrate B-C-df-model-D02 bounded decision
- 4d33fd8f6e74a22c06fdf6413791cd231083737a — Define distinct pending resolution continuations and timing windows
- 1a172510fa7d7e27e2a3cd782e46c2b704a76dd0 — Integrate B-C-df-model-D03 bounded decision
- fb23e4a88dab6bff71edaed54853d1f8e0478e05 — Define consumer-owned PostgreSQL repository mappings
- d4785c08adce53bc81880a3b0a989cf7b8b3dbe4 — Integrate B-C-df-persistence-D01 bounded decision
- 8ded06467ba2fcce38082ca34b9b63895f735001 — Define durable decision transaction fence and unique intents
- 75a1a28ec0313184645e6538c2e6e47693be9b04 — Integrate B-C-df-persistence-D02 bounded decision
- 7cf0751f1d899cb73eb85c9f777d51df58c4dc5a — Define verified tenant RLS transaction scope and pool reset policy
- 41359242170a1f065ae67417e60df1ed4cdd0cc5 — Integrate B-C-df-persistence-D03 bounded decision
- 516ead38776d28f860cbde67c67085c04c437607 — Define exhaustive effect registration and terminal routing
- a901ea360786542496139d47bcd8081f57dd2caf — Integrate B-C-df-engine-D03 bounded decision
- e50e2e74e2583f6ed81517ce0eb0046671d2b371 — docs(content): define campaign graph validation
- 21363efa35cc8f39cad0fb08c8f6a439a082699e — docs(content): fix campaign fixture slice lifetimes
- 47c4e1f5fc15d12797006baea2e336e4fb2e4094 — Integrate B-C-df-content-D02 bounded decision
- a48788fe9729823d5a607fb91838f4950a713011 — Document asset revocation and replay suppression
- 118c87b006d0991057cc49141f6ad2ee3e3005aa — Integrate B-C-df-assets-D04 bounded decision
- 571f8aaa605825837597aa2b5c5d3bb91a409f10 — docs(locale): define stable catalog text keys
- 577099b8cf3c56f978f10c44954bb6aebe812cfb — docs(locale): prove stable catalog key behavior
- 5985c118233bd1008da01a44ca2d8faa2181ffaa — Integrate B-C-df-locale-D01 bounded decision
- 9d85e311b75c2dfdd6b72da9f617123011a76c2d — Define telemetry private-data lifecycle
- ebec071bea0f8f39a253ec6a35f079afb3edf3fe — Format telemetry lifecycle contract literal
- 08898e03b6cd66d81bfc94435d8c13eed9001ffd — Integrate B-C-df-telemetry-D04 bounded decision
- 67df32eff1a0650bf5a64e5ec4f86a1425158bcd — docs(observe): decide bounded browser export lifetime
- 85363e83e205eea86e3b86cceec584334ff4f139 — Repair browser export lease identity and bounded retained storage
- a055862bbe64fe8d310bfc92b2c31aa9570dac5a — Bind browser upload leases to their concrete buffer owner
- fe772c5cdfb98cc60eb914631b46c2edfa6a0a28 — Integrate B-C-df-observe-D04 bounded decision
- dd2ad30026f809b986b7fa16ced9b6daa547c766 — docs: define df-tools artifact provenance
- 7091c788cde1dace252fbf4e7f57a96d2add9cd9 — docs: format df-tools provenance contract
- c8237df681ed138fb83f29dde6750edbec44b613 — docs: repair artifact digest and rename boundaries
- 38f6983c8f9df39610c6a67acc00bc29084e5f30 — Integrate B-C-df-tools-D03 bounded decision

Includes integrated shared money/locale primitives, commerce policy, native observation ownership and preview lifecycle source, and independently reviewed bounded subsystem decisions. Preview lifecycle passed native/WASM gates, 30 native tests and 30 real owned process cases at d870db00. The final sixteen decision merges are awaiting independent acceptance at the fixed whole resulting revision; they are not yet marked DONE. Full game, standard-2024 coverage, production publication, database and browser feature qualification remain incomplete.

Next block baseline: `38f6983c8f9df39610c6a67acc00bc29084e5f30`. All branch commits and root bookkeeping in this range are retained in topological integration order; this closure commit is captured in the next block.

## 2026-10-01 continued work — 16:38–22:38 EDT

Six-hour boundaries: 2026-10-01T16:38:04-04:00 through 2026-10-01T22:38:04-04:00.

Range: 9def9b845531e5cc589a28343b822b4664bd03fd..e8bbe087706d8f382ab92a96d11d4ee7be5cafa2

- 827d947a8f1596eb9c7cb753d6a622b244184fb1 — docs: define private authoring upload boundary
- 89e56102552f1f0388479d3db219b4246a835aa0 — Integrate independently reviewed private authoring boundary
- fd55969483c6cad4b013c7b1d466f11fa1375e2e — docs: define G10 pack provenance validation contract
- e76009dc8a16e9ebe0e67e7c9757601c1b9f58e4 — docs: correct G10 pack identity and ownership policy
- aa52c1a83491da1f5d067607598e3098b2b2e314 — Integrate reviewed define graph and provenance validator
- ff5999e7658f71e2d680163f5be79716bb9158d8 — Define replay compatibility and logical-time policy
- 1458808da382db09d9614dd284fb7eb6adbb30da — Integrate reviewed define replay compatibility and pause policy
- 2b4aa9f7e5b1ee74c77a915fadee09207b76a14e — docs: define listener-safe claim envelope
- 23f1da942e113989fc948ab17f86b9fbf8a3d74f — Integrate reviewed define listener-safe claim envelope
- f85580a600a4292cbea879b68a4ed880ce5f73b2 — docs: define bounded native memory retrieval contract
- 72bbad19cfaa5f5690eef27b86cafef2ede63c4a — Integrate reviewed define bounded memory candidates
- 487535c54ee696bd96513a94d5e4d4212346d215 — docs: define consented observation and spotlight policy
- 0cb72148993754f5c28f60da705e99c5b8a19483 — docs: complete g12 d01 policy alternatives and evidence
- 9c2f04176538c8d5169b9047260dffdbc3c3ea49 — Integrate reviewed define opt-in observation and spotlight scope
- 376c5f7990164d80ce72557a673bf07851316e37 — Document heuristic predictive demand policy
- 23806e6165af305e87c9eedeaa30eb0f4868a56d — Require compatible recordings for replay demand
- 7178f630ee75b0b641a8032158e75634c6572348 — Integrate reviewed define heuristic predictive demand
- 301a37f850d79d80efbd4fd16fad6fda867cea9b — docs: define vendor qualification policy
- cd6f2cba6fdb1eda43f17628119e7f58088a8d22 — Integrate reviewed define future vendor qualification protocol
- 2a1adc3c8e65f393046c911cf572ca5f7d6d573b — docs: define G09 runner model routing policy
- cf0a15905359dbab3934bd18ab73f88f5a83e9d9 — docs: enforce frontier evaluator routing gates
- be829d9c96c5cd0eee24115292721098bf18ad4d — docs: record G09 A2 policy provenance
- a89b762108a4a2cfd208ef7ef077fa270384b740 — Integrate reviewed define runner model route policy
- 1c073661249c96c4091fff1d2cb0603b1563c26d — Define independent output review contract
- 308920e328ba6df85bea1e3d2abcbea5f1b796e6 — Integrate reviewed define independent output review contract
- a0575c15cdf5171c1a90d4aa36a385317747660b — docs: define G11 director ordering policy
- 8cdfce816581d043afad6083eed4514b1e15075d — docs: correct G11 composition ownership
- 11a7872cf6534aca0f1ca0ccd41bf6d91871e4f2 — Integrate reviewed B-G11-D01 decision
- 43a5f87c4235873f53a9cae60ab9d1b31df7c0ca — docs: define tempo accessibility policy
- 7d1ce0c133cc6367063e65f926611eb16f36691f — docs: format tempo contract example
- 5cc348c3ca44bf68f8e8ddd6520d13d679295a66 — docs: resolve tempo policy review defects
- df1f907c8ef01f5bffce901dd693f3a29dd7b438 — docs: clarify illustrative timing basis
- a3ce54a7d3eeba31e86be9fda5de540d650d1551 — Integrate reviewed B-G12-D02 decision
- f076b430e4f603cf1213747cec4e0c983a11e7cb — docs: decide prepared initial provider mode
- a215cc323244a681d6a98630a87ed9631ec0d261 — Integrate reviewed B-G08-D01 decision
- 050036f3267706c2c320209f0a4e55584da1df63 — docs: define G08 modality quote and fallback contract
- 4d565263046eed58830f2f231057393ea11ec1ac — Integrate reviewed B-G08-D02 decision
- f8612a1819ab016e5821597ecd795c8cf0c5c2ac — docs: define PostgreSQL durable receipt boundary
- 537efdd541e77d5445ae52eefe21530fd69074ba — Integrate reviewed B-F24-D01 decision
- 97366425af66098b6aba52096ac68a936f798357 — Record continued integration blocks and open design wave
- 6b029bb4ba587d13be5682f4913b96c086d729b2 — docs: decide initial payer identity recovery boundary
- e2007daba2d4eaa5a14da5cdd8ba8646217d7b85 — docs: harden payer recovery contract boundaries
- fa1316b2784608a1d8997969b36ca11a65971b3f — Integrate reviewed B-G04-D01 decision
- 92be5c33f0e94b27c8237ebbbb9085eef79ddbba — docs: decide initial device browser role matrix
- 4f80eb43ee75feffc198cc76b620e47cb2eab8ca — docs: correct G04 source availability status
- fd54807128380386738f67f83e53038ba6a7ac1a — Integrate reviewed B-G04-D02 decision
- b1981988681a3cc64f87c8c25303568878932abc — docs: decide initial G05 storage topology
- 5328816ae69a083cc4c119ef6fa643b35e508ac1 — docs: align G05 media root with storage decision
- 5d208d7ca953a8dd9a9360b6fb1a11a9ed20cc3d — docs: follow hosted G05 media deployment decision
- 4b19b971c2ec022107bc6ded14b7f0fc3d930d88 — Integrate reviewed B-G05-D01 decision
- 524fd9912b6e79fdb73a3faf0ede698dc56ca175 — docs: define bounded telemetry redaction contract
- 80200e01ee1e248a273b2b2861d53b7e93144527 — docs: tighten telemetry redaction fixture
- cf0c57891a5c068fd1376116e618637a6e10d053 — docs: format bounded telemetry example
- d9c9ee09511fc5f6cfdaf066dfc8d52a354b4389 — Integrate reviewed B-G06-D02 decision
- a774a5aac8b496a78d559280faa619ded89d953a — docs: define telemetry spool readiness policy
- 98ba784a44c5c454254743c7ad035d0ad79f98ce — docs: record verified spool contract example
- 5f3974212feff62a73589868b5bda15fd16ee306 — Integrate reviewed B-G06-D03 decision
- 8dacb9c7c1df3f96b2760fa711c59d6119769190 — Specify recovery journal watermark source
- 22b44d075762628970b1692d18012c0a3f0910b8 — Integrate reviewed B-F24-D02 decision
- 2b4933fb23341bc1ff8923e0e6385eec7ba926df — docs: define tenant repository scope
- af6d1bebbd702d1252cd091927e3fa1fad6a5aee — Integrate reviewed B-X01-D01 decision
- 5c7f9ad322c704105ffdf9253a9dd6ad6c2d4acc — docs: define command receipt outcome boundary
- 84f8294721bf3032ddfc4ba712423b618f1e4304 — docs: clarify receipt lookup refusal path
- e8bbe087706d8f382ab92a96d11d4ee7be5cafa2 — Integrate reviewed B-C-df-api-D02 decision

Reviewed design decisions cover authoring, provenance, replay, listener-safe claims, bounded memory candidates, consented observation, predictive demand, vendor qualification, evaluator routing, engine composition, legal tempo, provider modes/quotes, identity/device allocation, hosted PostgreSQL/object media, telemetry schema/admission, recovery watermarks, caller isolation, and RPC outcome classification. Exact policy fixtures and resulting-source checks support DESIGN completion; production gameplay, real services and durable enforcement, audio and device qualification remain pending.

Earlier rejected drafts reachable through accepted branch ancestry are listed as historical commits, not separately approved deliverables. Every newly reachable child, merge and bookkeeping commit is included once by revision range and integration order.

Next block baseline: `e8bbe087706d8f382ab92a96d11d4ee7be5cafa2`. The bookkeeping commit writing this closed block is carried into the open 22:38–04:38 block.

## 2026-10-01 continued work — 10:38–16:38 EDT

Six-hour boundaries: 2026-10-01T10:38:04-04:00 through 2026-10-01T16:38:04-04:00.

Range: 9def9b845531e5cc589a28343b822b4664bd03fd..9def9b845531e5cc589a28343b822b4664bd03fd (no new integrated commits).

No integration is recorded in this interval. A clock gap does not establish uninterrupted development or testing; no work or screenshot evidence is backfilled.

## 2026-10-01 continued work — 04:38–10:38 EDT

Six-hour boundaries: 2026-10-01T04:38:04-04:00 through 2026-10-01T10:38:04-04:00.

Range: deb0462a59b6346803e545ff3627c8b6b030423e..9def9b845531e5cc589a28343b822b4664bd03fd

- f7c8a7577385ecb04c2e3f3305e7fafa0c851119 — Record continued six-hour integration block
- a6b66e818331306fd59a846d65c8c3e5a91c7a2f — Define public RPC error taxonomy
- 2811f9d91667668f66717b1c5443552fbc06a74b — Integrate independently reviewed public RPC error taxonomy
- c435c2d12c1faa3da51142e6d8e1ca0b1ec82397 — Add bounded browser connection credit stall observation
- 51bf1d438294311c204380077ddb01fd043c5735 — Fence late connection credit report writes
- f1c2fc1965db37d47a539ffec68835f68422e469 — State hostile over-credit bursts as pending in credit reports
- 9def9b845531e5cc589a28343b822b4664bd03fd — Integrate independently reviewed browser connection credit observation

Public RPC error classification and actual browser connection-credit stall/resumption were independently reviewed and integrated. Full transport memory/control-queue/device qualification and production gameplay remain pending.

Next block baseline: `9def9b845531e5cc589a28343b822b4664bd03fd`. All newly reachable commits are recorded in topological integration order, including child corrections, merges, and prior bookkeeping.

## 2026-09-30–2026-10-01 continued work — 22:38–04:38 EDT

Six-hour boundaries: 2026-09-30T22:38:04-04:00 through 2026-10-01T04:38:04-04:00.

Range: 2e263fdc475f886555f301c47e3628fe43abc775..deb0462a59b6346803e545ff3627c8b6b030423e

- d2ae8f2 — Record completed ignore changes and reviewed development progress
- c4814eb — docs: freeze experimental protobuf policy
- ed55434 — Integrate reviewed B-G02-D02 policy decision
- 92bea4f — docs: define protobuf field allocation policy
- ebcebcf — Integrate reviewed B-G03-D02 policy decision
- c9ac120 — Document recovery revision policy
- 84b907e — Add executable recovery revision example
- 65d0913 — Integrate reviewed B-G03-D03 policy decision
- ec1bc08 — docs: define bootstrap cookie origin policy
- d1eb4c3 — Integrate reviewed B-G04-D03 policy decision
- 2c7c044 — Document protected journal durability boundary
- 083ccb2 — Integrate reviewed B-G05-D02 policy decision
- e4576ae — docs: define erasure retention overlay
- 3559d7c — Integrate reviewed B-G05-D03 policy decision
- be95c24 — Document per-instance telemetry topology
- aac3d48 — Integrate reviewed B-G06-D01 policy decision
- acbb2cf — audit: map native shared contract readiness gates
- 2db3035 — Keep native readiness evidence local and ignored
- fa22eea — Document task memory and lease admission policy
- 7e2aa44 — Correct combined lease admission reserve provenance
- c391041 — Integrate reviewed bounded task memory lease policy
- 14681cb — docs: freeze typed recovery revision policy
- 4bdc6ba — Integrate reviewed typed revision policy
- 9b6881e — docs: decide typed identity policy
- 26f1ea0 — Integrate reviewed typed identity policy
- 0b79048 — docs: specify money usage and duration units
- eef8bf5 — Integrate reviewed exact typed units policy
- b30fef0 — docs: define typed build provenance policy
- 5ebd415 — Integrate reviewed typed provenance policy
- a2ccefe — Propose exact I01 applicability correction and execution boundary
- 50fc0a3 — Repair I01 seed with mandatory accepted contract receipt
- 502f294 — Integrate independently reviewed I01 prerequisite applicability repair
- 8549d20 — docs: select dependency license admission policy
- e36ab46 — Integrate independently reviewed dependency license route policy
- cd06fcb — Add canonical hex constructors for identity types
- e6d6921 — Integrate independently verified canonical identity text constructors
- 1f80e77 — Propose exact I02 applicability and accepted source receipts
- a6ed525 — Integrate I02 prerequisite applicability and canonical arithmetic scope
- bab2bd1 — docs: select native HTTP2 transport fixture policy
- 62a10c8 — Merge independently reviewed B-G02-D01
- 998523d — test checked revision arithmetic boundaries
- aa4ff51 — format revision boundary fixture
- 1222e82 — Merge independently reviewed B-C-df-types-I02
- fa6d2b3 — Bound screenshot journey devlog entries
- da2f836 — Validate screenshot journey ingestion inputs
- d7d3de2 — Reject incomplete screenshot journal records
- 8321f08 — Fix bounded screenshot devlog ingestion with validated provenance
- ccb452c — Enforce incoming HTTP2 control frame rate at tunnel boundary
- 69dbde9 — Coalesce consumed browser h2 credit within fixed windows
- 3c9f795 — Keep browser credit coordinator Send and recover poisoned cleanup
- 921ae66 — Exercise poisoned credit cleanup against h2
- 003578c — Preserve browser pressure traffic under rolling control-frame cap
- c9a700b — Document reproducible fixture command registry
- 18bb52e — Repair fixture registry command contract
- 3531253 — Integrate reproducible command registry decision
- c566e0b — Measure retained browser callback Vec capacity
- deb0462 — Merge independently reviewed browser callback capacity observation

Canonical identity text and revision arithmetic, dependency licensing policy, typed unit/provenance decisions, native transport fixture policy, rolling control-frame admission with consumed-credit coalescing, screenshot ingestion and reproducible command registry received independent integrated checks. Full G01/G02/G03 qualification remains pending. The callback-capacity candidate is merged at deb0462 and undergoing fresh resulting-build browser evaluation at this boundary; it does not establish total heap or pre-callback browser engine allocation. Phone and audio qualification are deferred to later testing. The rejected control-rate and ingestion drafts appear in history through their repaired descendants; their failed evidence remains retained. Cleanup performed read-only inventories and zero deletions; the cleanup024 initial ownership-registration gap remains recorded separately from its approved fresh retry.

## 2026-09-30 resumed work — 16:38–22:38 EDT

First durable attempt: 2026-09-30T16:38:04-04:00; coordinator prerequisite reads preceded it.
Closed six-hour boundary: 2026-09-30T22:38:04-04:00. Bookkeeping finalized after the boundary; its commit carries into the next block.

Range: dd63d194a8e87ce575e861199abc28861ac2c28d..2e263fdc475f886555f301c47e3628fe43abc775

- 822ffc4 — Preserve reviewed development setup, source pins and pending transport evidence
- 2743c4a — Add experimental dependency closure audit evidence
- f79bebf — Harden dependency audit input paths
- 9898c70 — Freeze first shared identity recovery and protobuf contracts
- efc5617 — Record reviewed shared contracts and native foundation evidence
- 916298e — Qualify native PostgreSQL tenant policies and context reset
- a1b377e — Add bounded native SDK telemetry spool and diagnostic store
- 59201be — Bound producer structure and validate checkpoint commit coverage
- 421f783 — Integrate reviewed native durable telemetry foundation
- 01c2ccf — Correct toolchain target evidence and commands
- 0c395a3 — Keep fixture telemetry spans instance-owned
- 4ba3794 — Integrate per-instance fixture telemetry ownership
- 8e274ab — docs: select browser build pipeline
- 55f38cb — Integrate reviewed Rust browser build pipeline decision
- 5c43f2d — docs: define shared contract wave policy
- ba71f24 — docs: define shared contract wave policy
- d678211 — docs: require namespace for breaking wire changes
- fe5588c — Integrate reviewed initial shared-contract compatibility policy
- 9e5d2e0 — Ignore all development runtime output
- 9d38535 — Ignore reviewed generated artifacts and runtime output
- 7ccd9e5 — Ignore local development evidence
- 2e263fd — Ignore generated development evidence while preserving local files

G02 atomic pressure/reload acceptance completed on the retained integrated ba0 fixture.
The fresh current reload passed; retained-tab blank recovery remains a full G02 gap.
The recovery diagnosis remains inconclusive after earlier locked-screen observations;
the current UI state has not been revalidated for that diagnosis.

The current four-crate descriptive dependency/notice audit is approved. Its first
verifier submission failed ancestor-symlink confinement; the approved repair uses
anchored no-follow input reads. This audit is historical evidence and correctly
refuses the fifth-crate Cargo inputs; full G01/runtime/legal qualification stays open.

First shared contracts are independently approved on actual merged 9898 source.
Pure IDs, provenance and composite recovery revisions, generated common protobufs,
compatibility cases and actual descriptor ledger pass native and WASM compile gates.
Fresh isolated MAIN native/WASM builds and ten consuming/schema checks pass. WASM
execution and full G03 models, effects, audiences, authorization and services remain
pending. A reviewer Cargo rerun replaced three native candidate artifacts; original
and resulting identities are disclosed. Fresh merged builds used a separate root;
all live previews stayed fixed.

Cleanup inventories 007–011 are independently approved, with zero cleanup deletions.
Cleanup 011 retained 39 measured roots and explicitly excluded two live G06 roots. Inventory 010 explicitly left two live telemetry build/tmp
roots unmeasured; its measured totals do not represent all generated output.
One bounded passive screenshot recorder continues; its fixed preview is ba0 even
though workspace source is now 421f783 with the telemetry source merge. The live
preview remains fixed and does not expose the standalone telemetry executable.

The native durable telemetry foundation submitted clean a1b377e in its isolated
worktree. Frozen native/WASM gates pass; actual SDK capture, three process-crash
barriers and the final synthetic 1,000-record/s burst with a two-second sink lock
accepted and committed all 10,000 records, draining in 3.011 seconds. Earlier
failed paced runs and lifetime uncertainty remain disclosed. Independent frontier
execution found excessive nested SDK-value encoding allocation and silent skip of
a durably spooled record after checkpoint corruption. A separate Sol a2 repair resolved both defects under all six original criteria.
Independent candidate review approved 59201be; root merged it at 421f783. Fresh
resulting-MAIN build and runtime verification passed all six original criteria.
The native foundation task is closed: actual SDK/spool/SQLite/read-only/crash,
corruption, bounded allocation and concurrent query paths pass. All 10,000 records
committed in the measured two-second outage run with zero rejections.
Original worker and rejection evidence remain retained. Full G06 remains open.

A bounded three-file quality review found a low-severity experimental global tracer
provider ownership defect. A native probe reproduced it, and root intake created
a distinct pending repair after the current telemetry owner. After G06 closure,
root reproduced the original defect against the fresh verified MAIN421 artifact
using the explicitly cached compiler with installation disabled. One whole Luna
owner now repairs per-instance telemetry plus actual native transport consumers
in an isolated worktree; independent review remains pending. The probe bypassed
project cache settings and triggered a user-home pinned-toolchain install; retained
evidence discloses this deviation and the actual compiler hash match to the cached
compiler. Application source and protected native artifacts stayed unchanged.

Native PostgreSQL row-policy qualification submitted clean 916298 from its
separate isolated worktree. Forty worker observations cover direct non-privileged
roles, paired-tenant queries, transaction reset, concurrency and denials. Independent
frontier native execution approved the candidate, which was fast-forwarded to
MAIN916298. A fresh merged native run and all five original criteria passed; the finite
qualification task is closed with source/result/configuration hashes and independent
evidence. Full G05 remains open.
The recorder lease expired at 23:04 UTC; root verified its old process absent and
restarted the single recorder at 23:06 UTC. The missing 23:05 capture remains explicit.
Cleanup 012 coalesced the missed interval after temporary agent capacity refusal.
Its read-only inventory retained 40 measured roots with zero eligible/deleted bytes;
eight active/owned roots, including the new a2 targets, were excluded before lstat.
Independent review rejected the helper for directory-replacement symlink traversal
and hidden aggregate enumeration errors. A separate whole Sol repair retains the
original evidence and empty deletion allowlist; prior matching totals do not approve
the unsafe helper.

Cleanup 012 a2 independently passed descriptor-relative race, error, exclusion and
current-inventory checks and is closed. All output was retained; zero bytes were
deleted. Its two earlier broad filename-search deviations remain disclosed, so
the whole procedure is not claimed fully scope-conformant. The next periodic
cleanup interval was coalesced after an actual agent-capacity refusal; tracked
cleanup013 independently passed its current report/21 exclusion and preservation
checks and is closed with zero eligible/deleted/reclaimed bytes.

Original B-G01-D01 submitted one planning document at 3c4f6ea, with actual cached
compiler identity and bounded native/WASM probe evidence. Independent review
rejected inaccurate wrapper job-count and stderr claims; a second whole economical
repair owns both corrections plus current six-crate/native-only-WASM applicability.
The repaired candidate 01c2ccf passed independent review and was fast-forwarded
to MAIN. A fresh resulting-source/compiler probe passed both original criteria and both
verification requirements; B-G01-D01 is closed. WASM compilation/module inspection
is verified; browser execution, framework and full G01 qualification remain open.

Writable execution resumed after the earlier permission interruption. The fixture
telemetry ownership repair is independently accepted and closed at 4ba3794: fresh
A/B/global routing, native WebSocket/HTTP2 modes, status/cancellation and all six
gates pass. The retained ba0 browser preview stayed fixed; no browser/device/audio
or full G06 completion is inferred.

Original browser pipeline decision B-G01-D02 is closed at 55f38cb after actual
fresh native/WASM checks, bindgen generation and refusal probes. Original contract
wave decision B-G03-D01 is closed at fe5588 after the namespace/window repair and
fresh native contracts/descriptor tests plus native/WASM gates. Its older draft
and rejected intermediate commit remain ancestry and are listed explicitly;
approval applies to the repaired final result. No production gameplay is implied.

Eight independent decision workers submitted bounded policy examples. Six current
candidates have independent approval but still await integration; recovery a2 has
independent approval after the missing literal example defect was repaired, and
the lease policy has a retained factual reserve-provenance rejection awaiting
repair. Queue completion requires resulting-source acceptance for each original
task. Current memory admission uses 3.2GiB system headroom and a combined 2GiB
build/review reserve; peak estimates do not prove additional separate reserves.

Cleanup014 and cleanup015 are independently accepted with no eligible, deleted
or reclaimed bytes. Current owned build/review roots are excluded before metadata.
The single official screenshot recorder was renewed on actual work only; expired
sessions and brief integration fencing remain explicit, without fabricated captures.

The artifact/runtime ignore task is closed at 9d38535 after independent real Git
boundary checks. Subsequent user-directed evidence ignoring was applied at 2e263fd:
2,219 evidence index entries were removed while all 2,219 current MAIN files and
351,395,266 bytes were preserved exactly. MAIN's newer local evidence was retained.
The directory remains durable local evidence protected from cleanup, despite its
Git exclusion. Independent resulting-MAIN acceptance passed all original criteria and the task is closed. New evidence is now ignored; none of the retained local files were deleted.
Source, schemas, plans and reusable environment templates remain trackable.

The next block starts at 2e263fdc475f886555f301c47e3628fe43abc775 and captures baseline..HEAD, including the separate bookkeeping commit writing this closed record.

## 2026-09-30T12:45:15-04:00 to 2026-09-30T16:17:22-04:00

Range: 4cac7647d4b2aa8e62f2c5c264d8561878383124..dd63d194a8e87ce575e861199abc28861ac2c28d

- f9343cb5ec17b33c76a03b20f6afec9168f9fb7a — Record verified S00 startup evidence and close implementation block
- 92460d4c58124bc713970da0d895fc59ffbfcb11 — Add owned local PostgreSQL 18.6 setup
- 25af2ecd54bfb2b918405d354972f7a652c05342 — Enforce PostgreSQL runtime ownership modes
- db403a4ca58ee5f221fb53e7fc61929345618cfe — Harden local PostgreSQL lifecycle ownership
- c68e168eeb2ab040ec1d6064765c647c4454a041 — Bind PostgreSQL lifecycle checks to exact server identity
- 51d59602c16a7a705c7c224fc03abd21b24828ac — Measure transport resources and exercise bounded desktop pressure
- ba0d3860fb27124be352b48766e99a955f746672 — Merge branch 'codex/qualify-g02'
- 0df797256ae35350521fa9dc0d4ece8d5b85b4a0 — Pin public SRD 5.2.1 source subset
- 6856a7457ad335028ccbe787ef01867f6e07c156 — Bound SRD source verification and attribution
- dd63d194a8e87ce575e861199abc28861ac2c28d — Merge branch 'codex/pin-srd-g07'

Owned PostgreSQL 18.6 development setup independently approved at `c68e168`; real
process identity, safe shutdown/refusal, transactions and restart persistence passed.
Public English SRD 5.2.1 source pin and bounded verifier independently approved against
merged `dd63d194`; full-book source, catalog and commercial rights gates remain open.

Transport candidate `51d5960` passed its five bounded desktop criteria and was merged
at `ba0d386`. Current native/WASM gates, nine native tests, browser semantics, pressure
and desktop/narrow visual checks pass. Final integrated reload is unperformed because
the Mac locked; the task remains in review. Full G02 device, complete memory, audio,
network and recovery qualification remains inconclusive. No gameplay completion claim.

Cleanup inventories 004–006 retain all output and durable evidence; no deletions.
The work session ends pending manual Mac unlock. All three previews and the owned
PostgreSQL runtime remain available; the bounded screenshot recorder is stopped.

Next block baseline: `dd63d194a8e87ce575e861199abc28861ac2c28d`. The bookkeeping commit writing this
block is captured in the next block, including workflow history and retained evidence.

## 2026-09-30T11:50:05-04:00 to 2026-09-30T12:45:15-04:00

Range: 0a2c281a02402493636fde9d93873055bf8a3e28..4cac7647d4b2aa8e62f2c5c264d8561878383124

- 8032257 — Record reviewed backlog expansion commit block (carried prior bookkeeping commit)
- 4cac764 — Start Rust S00 native gRPC-over-WebSocket browser fixture

Experimental S00 native/Rust-WASM transport fixture independently approved and integrated.
All ten browser checks, three native behavior tests, native/WASM style and compile gates passed.
Physical/adversarial resource qualification (G02), durable telemetry (G06) and gameplay remain pending.

Next block baseline: `4cac7647d4b2aa8e62f2c5c264d8561878383124`. The bookkeeping/evidence commit writing this block
is captured in that next block. This closing active work-session block is shorter than six hours.

## 2026-09-30T08:22:00-04:00 to 2026-09-30T10:05:41-04:00

Range: b64e8990b62178751380d511ffbb76435b6122dc..0a2c281a02402493636fde9d93873055bf8a3e28

- 47fd0fa — Record next-proof audit commit block (carried prior bookkeeping commit)
- 0a2c281 — Expand reviewed backlog to 3145 scoped planning records

Next block baseline: `0a2c281a02402493636fde9d93873055bf8a3e28`. The bookkeeping commit writing this block
is captured in that next block. This closing active work-session block is shorter than six hours;
the prior bookkeeping commit is included by revision range rather than time filtering.

## 2026-09-30T03:18:40-04:00 to 2026-09-30T03:31:24-04:00

Range: fcbd3898cd8858945b3e6dbd3c8fda3f8b3f2b63..b64e8990b62178751380d511ffbb76435b6122dc

- 8ab1523 — Record reviewed commercial refinement commit block
- b64e899 — Record next executable proof decision and audit history

Next block baseline: `b64e8990b62178751380d511ffbb76435b6122dc`. The bookkeeping commit writing this block
is captured in that next block; this closing work-session block is shorter than six hours.

## 2026-09-30T02:58:24-04:00 to 2026-09-30T03:18:40-04:00

Range: 12dba460ba1a3d3a5566e1074938520041da2b34..fcbd3898cd8858945b3e6dbd3c8fda3f8b3f2b63

- aaf44f5 — Record initial six-hour development commit block
- fcbd389 — Qualify campaign offers against joint generation and support costs

Next block baseline: `fcbd3898cd8858945b3e6dbd3c8fda3f8b3f2b63`. The bookkeeping commit writing this block
is captured in that next block; this closing work-session block is shorter than six hours.

## 2026-09-30T01:13:16-04:00 to 2026-09-30T02:58:24-04:00

Range: empty baseline..12dba460ba1a3d3a5566e1074938520041da2b34

- cd0c8af — Init commit
- 12dba46 — Refine reviewed service contracts and preserve development evidence

Next block baseline: `12dba460ba1a3d3a5566e1074938520041da2b34`. The commit writing this block remains pending
for capture in that next block. This final work-session block is shorter than six hours.
