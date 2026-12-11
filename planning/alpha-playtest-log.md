# DungeonFlux Alpha Playtest Log

Live issue tracker for internal alpha playtesting on `https://dungeonfluxdnd.com`.

## Test Environment

- **Build:** `v0.5.0` (`94f96f82`) → fixes staged for `v0.5.1`
- **Host:** `https://dungeonfluxdnd.com` (`157.230.52.8`, DigitalOcean `dungeonflux-demo`)
- **Started:** `2026-12-10`
- **Active Session ID:** `b8f4f3655ffa451fc402d1ce39eb1fdd`
- **Account:** `alpha@dungeonflux.local` (Alpha Dev — `$100.00` study balance live)

---

## Summary Index

| ID | Severity | Area | Status | Summary |
| :--- | :--- | :--- | :--- | :--- |
| `ALPHA-001` | High | TV / Media | Fixed in `v0.5.1` | Signed `/s/<sid>/playground/media/*` (`tv-lobby-hall.png`, `sting-reveal.mp3`) returns **HTTP 500** |
| `ALPHA-002` | Low | Phone UI / Copy | Fixed in `v0.5.1` | Hero picker input placeholder says "Enter your premise and plot points..." |
| `ALPHA-003` | Medium | Portal / Launch | Fixed in `v0.5.1` | Clicking an adventure card loops on "Set up funding first" instead of launching live |
| `ALPHA-004` | Medium | TV & Phone / Browser API | Fixed in `v0.5.1` | Prevent laptops/phones from sleeping during play using the Screen Wake Lock API |
| `ALPHA-005` | High | Deployment / ImageGen | Fixed in `v0.5.1` | Pictures switched off at live table (`DF_IMAGERY_MODE=live` + `DF_IMAGERY_BACKEND=openai` missing from `compose.alpha.yml` / `demo.env`) |
| `ALPHA-006` | High | TV UI / Legal Footer | Fixed in `v0.5.1` | Remove SRD 5.2.1 attribution text from the live TV screen (move to Credits/Settings + website/account footers) |
| `ALPHA-007` | High | TV UI / Fullscreen Layout | Fixed in `v0.5.1` | TV lobby does not fill the entire screen (aspect-ratio letterboxing / black bars on non-16:9 screens) |
| `ALPHA-008` | High | Billing / Session Pool | Fixed in `v0.5.1` | Clicking "Add $5 to session pool" in lobby returns HTTP 409 (`the table did not take that yet; try again`) |
| `ALPHA-009` | Low | Phone UI / Legal Footer | Fixed in `v0.5.1` | Remove SRD 5.2.1 attribution footer from the live in-game phone screen too (keep in Credits/Settings & website/account footers) |
| `ALPHA-010` | High | Audio / TTS / Music | Fixed in `v0.5.1` | No TTS narration or lobby background music (`release_defaults` boots with `tts=false`, `stt=false`, `music=false` + media route returns HTTP 500) |
| `ALPHA-011` | High | ImageGen / Runtime Gate | Fixed in `v0.5.1` | Game should block starting/continuing in live play when image generation is disabled or unavailable |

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
