# Mid-Session Drop-In / Drop-Out — Architecture & UX Design Proposal

Status: Research & proposal completed (2026-12-11); ready for owner design calls and phased implementation.

## 1. Current Blockers When `in_play == true`

1. **Hard join rejection (`GameStarted`)**: `seat/table.rs::take_free_seat` rejects any new seat once `!is_gathering(&view)`; `df-playground/src/seat.rs` lands the phone on terminal `Refused(GameStarted)`.
2. **No per-seat lifecycle status**: `SeatRecord` (`seat/book.rs`) has no `Active | Onboarding | ReadyToEnter | Benched | Revoked` status; `turn_loop.rs::active_seat_ids` includes every record in `seat-book.json` and eagerly binds `seat-N` personas.
3. **Mid-session hero picking / Look Studio hijacked**: `df-playground/src/seat.rs` forces `ChooseHero` straight into `Seated` / Play when `TableStage::Playing`; `creation/desk.rs` refuses builds once `record.persona.is_some()` or `!gathering`.
4. **Host drop-out orphans table authority**: `presence::leave_play` never transfers `host_seat` to an Acting Host (`pre-combat-play.md` #1924).
5. **Turn-loop & Ask deadlocks**: `turn_loop.rs::handle_seat_left` still includes the departed seat in `active_seat_ids`; `presence::sweep` only runs during active seat polls.
6. **`LiveSessionCheckpoint` misses roster lifecycle**: `restore_live_session` re-posts asks to all records in `seat-book.json`.
7. **Scene-plate refs & continuity ghosting**: `collect_seated_hero_visuals` includes departed/revoked heroes, and same-location edit continuity keeps a departed hero painted in the room unless bypassed once on roster change.
8. **Active 3D battle deadlock**: Leaving or kicking a seat mid-battle never calls `POST /hand/{level}/release` on `df-battle-host`, stalling combat if that hero held `waiting` / `draw_waiting`.
9. **Per-payer unconsumed authorization release**: `spend.rs` tracks cumulative contributions without proportional per-payer unconsumed release back to the departing payer's own `account_balances[payer_id]`.

---

## 2. Drop-In Flow (Joining Mid-Session)

- **Room Code / QR Discovery Without TV Clutter:** Host phone **More → Invite Player** sheet displays the live 6-char room code, one-tap copy invite link, and a toggle **"Show Join QR on TV"** (`SceneChange::ShowJoinOverlay` / `Part::TvJoinOverlay`, mirroring `TvShownClue`, auto-dismissing after 60s and respecting `room_private`).
- **Host Admission Gate (`pre-combat-play.md` #1921):** Mid-session newcomers enter `PendingApproval` (reusing `PendingApproval` in `seat/book.rs`, enabled outside `dev-surfaces`), surfacing a non-blocking `[Allow] [Decline]` banner on the Host phone.
- **Async Onboarding (`SeatStatus::Onboarding`):** Newcomer picks a cross-session saved hero (`ALPHA-051`) or creates a hero in Look Studio + `creation::submit_mid_session` while the table keeps playing uninterrupted. `active_seat_ids` filters strictly to `SeatStatus::Active`.
- **Structured Entrance Beat:** Tapping **"Enter Scene"** (`SeatAction::EnterScene`) promotes `Onboarding -> Active` (or `ReadyToEnter` if a 3D battle is running), adds the hero to the TV party strip (`PartyAdd`), enqueues `InboxEntry::Arrived`, passes `roster_events.arrivals` in `build_turn_facts` (zero keyword matching), forces a fresh scene plate with the newcomer's `ref-*.png` + SAM3 candidate, and includes them in the next `Ask`.
- **Mid-Combat Drop-In:** Phase 1 queues `ReadyToEnter` with a read-only battle status banner and drops them in immediately post-battle; Phase 2 adds `POST /battle/reinforce/{level}` in `df-battle-host` for next-round perimeter spawn.

---

## 3. Drop-Out Flow (Leaving or Disconnecting Mid-Session)

- **Transient Disconnect vs. Intentional Leave vs. Host Bench/Kick:**
  - `< 2m` disconnect: keep `Active`, silent resync on reconnect.
  - `2m – 10m` away: keep `Active` (`present = false`), show subtle `"Away"` pill, Host can **Skip** or **Bench**.
  - Intentional **Leave Table** / Host **Bench** / `>= 10m` idle: set `SeatStatus::Benched` (key preserved for 1-tap **"Rejoin Scene"**), clear pending `Ask` and pending roll immediately, remove from TV party strip.
  - Host **Kick**: set `SeatStatus::Revoked`, rotate seat key, sever WS streams, allow slot reclamation.
- **Zero Turn-Loop Deadlocks:** Run periodic `presence::sweep` inside the DM loop poll tick; filter `active_seat_ids` strictly to `Active`; auto-pause cleanly when `remaining.is_empty()`; send structured `roster_events.departures` to the Storyteller for a reversible, non-fatal exit beat; bypass `continuity_base` once on departures to prevent visual ghosting.
- **Host Handoff (`ALPHA-049` + #1924):** Persist `acting_host_seat: Option<u64>` in `seat-book.json`. When `host_seat` leaves or is away `>= 3m`, promote the longest-seated `Active` & present player to Acting Host (`Pause & Save`, `Invite`, `Skip`, `Bench`, `Approve Join`), keeping owner-destructive actions (`Delete Save`, `End Session`) with `host_seat`.
- **Mid-Combat Unblock:** Call `POST /hand/{level}/release` on `df-battle-host` when a seat leaves/is kicked (Phase 1); add Lua safe-withdraw / Dodge-only / Host-takeover option in Phase 2.

---

## 4. Shared Session Compute Authorization & Legal Guardrails

- Frame UI copy strictly as **Shared Session Compute Authorization** (`Authorize $5 Compute Credit`), never *"pot"*, *"wallet"*, or *"transfer"*.
- Optional authorization on drop-in; enforce hard `<= $500` pilot cap (`< $2,000` FinCEN ceiling).
- Never transfer credits between players or cash out on drop-out; Phase 2 adds proportional per-payer metering in `spend.rs` so unconsumed authorization releases strictly back to the departing payer's own closed-loop `account_balances[payer_id]`.
- Newcomers start with `stt_on = false` (explicit consent, `mip_opt_out=true`, Groq ZDR, zero voiceprints).

---

## 5. Phased Implementation Roadmap

- **Phase 1 (Alpha MVP):** `SeatStatus` + `acting_host_seat` in `seat/book.rs`, `seat.rs`, `seat/table.rs`, `seat/live_state.rs`; mid-session admission, `creation::submit_mid_session`, `EnterScene`/`RejoinScene`, Host `Invite QR on TV` (`Part::TvJoinOverlay`) & `Bench` in `seat/routes.rs` + `df-playground`; structured `roster_events` + empty-table pause + anti-ghosting plate refresh in `turn_loop.rs` / `scene_plate.rs`; mandatory `POST /hand/{level}/release` combat unblock in `battle_session.rs`.
- **Phase 2 (Polish & Mid-Battle):** Proportional per-payer unconsumed compute release in `spend.rs`; mid-battle reinforcement (`POST /battle/reinforce/{level}`) + Lua safe-withdraw/host-takeover; `df-table` engine-level `SeatJoined`/`SeatLeft` effects.

---

## 6. Open Design Decisions & Recommended Defaults

1. **Admission gate:** *Recommended default:* Always require 1-tap Host / Acting Host phone approval (`Allow / Decline`) for mid-session newcomers (reuses `PendingApproval` + `AwaitingApproval` and prevents drive-by joins when a streamer shows QR).
2. **Departing payer's unconsumed compute credit:** *Recommended default:* Hold in the Shared Session Compute Authorization until session end in Phase 1 (disclosed upfront; zero P2P/cash-out); implement proportional per-payer unconsumed release back to `account_balances[payer_id]` in Phase 2 (`spend.rs`).
3. **Mid-combat drop-out in Phase 1:** *Recommended default:* Immediately call `POST /hand/{level}/release` via `BattleSession::release_seat_in_battle` in Phase 1 to eliminate combat deadlocks; defer Lua Dodge-only / Host-takeover to Phase 2.
4. **Acting Host permissions:** *Recommended default:* Grant Acting Host live-table operational controls (`Pause & Save`, `Invite / ShowJoinQr`, `Skip`, `Bench`, `Approve/Decline Join`, `RoomPrivacy`), reserving destructive/account-scoped actions (`DeleteSave`, `EndSession`, `Kick`) strictly for the original `host_seat`.

---

## 7. Phase 1 Engineering Contract & Zero-Conflict Work Split

### Wave 0 — Shared Wire & Domain Freeze (1 Agent, Compile-Clean Before Fan-Out)
- `crates/df-table/src/creation.rs`: add `mid_session_seats: BTreeSet<SeatId>`, `admit_mid_session(seat)`, `finish_mid_session(seat)`, and allow `open_seat` when `!started || mid_session_seats.contains(&seat)`.
- `crates/df-playground/src/overlay.rs`, `fixture.rs`, `scene.rs`, `scene_apply.rs`, `frame.rs`, `overlay/changes.rs`, `draw_plan.rs`: add `JoinOverlay { room_code, join_url, expires_at_ms }`, `SceneChange::{ShowJoinOverlay, ClearJoinOverlay}`, and `Part::TvJoinOverlay` (mirroring `TvShownClue`).
- `crates/df-playground/src/seat/wire.rs` & `path.rs`: add `SeatStatusWire` (`Active | Onboarding | ReadyToEnter | Benched | Revoked`), `PendingJoinRequest`, `SeatAction::{EnterScene, RejoinScene}`, `SeatOutcome::Entered`, `HostChoice::{ShowJoinQr, HideJoinQr}`, `PLAY_SEAT_HOST_{BENCH,APPROVE,DECLINE}`, and new `#[serde(default)]` fields on `SeatCard`, `TablePlayer`, and `SeatView`.

### Wave 1 — 3 Parallel File-Disjoint Subagents
- **Pack A (Backend Seat, Creation & Battle):** `seat.rs` (`ACTING_HOST_PROMOTE_AFTER_MS = 180_000`, `effective_host_seat`, `promote_acting_host`, `reclaim_host`), `seat/book.rs` (`SeatStatus`, `acting_host_seat`, non-dev `PendingApproval`, reclaimable `Revoked` slots), `seat/table.rs` (`allocate_mid_session_seat`), `seat/presence.rs`, `seat/routes.rs`, `seat/talk.rs` (`InboxEntry::Arrived`), `seat/live_state.rs`, `creation/{desk,routes}.rs` (`submit_mid_session`), `battle_session.rs` (`release_seat_in_battle` + post-battle `ReadyToEnter` promotion).
- **Pack B (Narrative & Plate Roster Events):** `narrative/turn_loop.rs` (`RosterEvents`, `Active`-only `active_seat_ids`, periodic `presence::sweep_now` + `promote_acting_host`, empty-table pause) and `narrative/scene_plate.rs` (`Active`-only hero refs, anti-ghosting `continuity_base = None` on roster change). *(Run after Living Atlas Phase 1B finishes editing these 2 files.)*
- **Pack C (`df-playground` Phone & TV UI):** `seat.rs` (preserve `ChooseHero`/`Creation` while `Onboarding`, guest `AwaitingApproval`, `Benched` Rejoin, `ReadyToEnter` combat banner), `view/tv.rs` (`Part::TvJoinOverlay` corner QR card), `view/seat.rs`, `pages/screens.rs`, `app/{seat,pages}.rs` (Host **More → Invite Player / Show Join QR on TV**, `[Allow]/[Decline]` join banner, **Bench** action).

