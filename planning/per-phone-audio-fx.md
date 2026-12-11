# Per-Phone Private Audio, Whispers & Sensory FX (`ALPHA-079`)

Research report & phased implementation blueprint for routing private, personal, and tactile audio/haptic/visual effects to an individual player's handset instead of the shared living-room TV.

**Design Principle (Living-Room Anti-Echo + Audience Isolation):**
The **TV** owns shared room audio (background music, Storyteller narration, public NPC speech, room-wide explosions, public dice tumbles). Each **Phone** owns **private, personal, and tactile** cues—never duplicating TV narration or music, and never leaking secret audio to the TV or other seats.

---

## 1. Catalog of Per-Phone Audio & Tactile FX

### A. Private Voice & Whispers *(Strict Seat-Only Privacy — NEVER on TV or other phones)*
| Effect / Cue | Why Phone, Not TV | Game Trigger | Audio + Companion FX |
| :--- | :--- | :--- | :--- |
| **NPC Ear-Whisper** | Only the targeted hero hears the secret; tablemates see nothing on TV. | `StorytellerTurn.private_whisper` (closed schema targeting `seat: u64`, routed through epistemic NPC pass + TTS). | ElevenLabs TTS (`SpeechDelivery::Whisper`) + soft shimmer lead-in + violet edge glow + private whisper caption (tap-to-replay). |
| **Telepathy / *Message* Cantrip** | Magical direct-to-mind communication; breaks immersion on TV speakers. | `SeatAction::Cast` (`message` / telepathy) or Storyteller telepathic beat. | `psychic-whine.mp3` @ 35% + whisper TTS with Web Audio intimacy filter + violet edge shimmer. |
| **Patron / Deity / Inner-Voice Murmur** | Warlock patron, Cleric omen, or backstory scar haunting one hero privately. | Storyteller beat referencing a hero's `fears_and_scars` or patron hook. | Breathy TTS whisper + faint `ward-hum.mp3` undertone + indigo vignette pulse. |
| **Private Perception / Insight / Arcana Eavesdrop** | Hero succeeds on a secret check and overhears a hushed remark or senses a lie. | Single-seat successful `Perception` / `Insight` / `Arcana` check or private `SeatThought`. | `radiant-chime.mp3` @ 40% + private whisper clip or private caption card. |
| **Player-to-Player Side-Whisper** *(Future)* | Two players conspiring secretly without leaving the couch. | `SeatAction::Whisper { to_seat, text }`. | Soft breath/paper rustle + private toast on recipient phone only (`$0` TTS). |

### B. Personal Combat & Vitals Impact
| Effect / Cue | Why Phone, Not TV | Game Trigger | Audio + Companion FX |
| :--- | :--- | :--- | :--- |
| **Taking Damage (Light / Heavy / Critical)** | TV plays the room clash; your phone delivers the personal visceral hit in your hand. | `creation::apply_vitals` HP drop / `df-battle-hand` HP delta. | `<20%` HP: `hit.mp3` + `[35]` ms vibrate; `20–49%`: `blunt-hit-2.mp3` + Web Audio sub-thud + `[60,40,80]` + crimson flash; `>=50%`/crit: `critical.mp3` + `[90,40,120]` + deeper crimson flash. |
| **Healing / Restoration** | Warm personal relief synced to HP refilling. | HP gain / potion / healing spell. | `heal-chime.mp3` + warm emerald edge glow + `[25,30,25]` pulse. |
| **Condition Onset** | Reminds *you* specifically that you're afflicted. | Condition added (`Poisoned`, `Frightened`, `Charmed`, `Stunned`, `Burning`, `Frozen`). | Direct 1:1 reuse of existing `assets/battle/audio/sfx/cond-*.mp3` + muted edge tint. |
| **Low-HP Heartbeat (`<= 25%` HP)** | Mirrors `.ph-hp[data-tier="red"]` with private dread. | HP crosses below 25% (`> 0`). | 2–3 beats of `$0` Web Audio synthesized lub-dub (`62→38 Hz`, non-looping) + `[40,120,40]` haptic. |
| **Dropped to 0 HP / Death Save** | Unmistakable personal crisis alert. | HP reaches `0` or Death Save prompt. | `death-save.mp3` + `[120,80,180]` double-thump + dark crimson pulse. |

### C. Personal Dice & Agency Feedback
| Effect / Cue | Why Phone, Not TV | Game Trigger | Audio + Companion FX |
| :--- | :--- | :--- | :--- |
| **Your Turn / Spotlight Nudge** | Eliminates "wait, is it my turn?" while looking at the TV. | Single-seat `SeatTalk::ask`, `pending_roll`, or battle turn start. | `turn-chime.mp3` @ 50% + `[30,40,30]` buzz + soft gold edge gleam. |
| **Nat 20 / Nat 1 Stings** | Personal thrill or comic dread in the roller's palm. | `CheckRoutes::resolve_narrative_roll` (`d20 == 20` or `1`) for `roll.seat`. | `stinger-critical.mp3` + gold flare / `stinger-fumble.mp3` + amber flicker. |
| **Heroic / Bardic Inspiration** | Signals a personal resource gained without interrupting TV narration. | Inspiration granted on hero vitals. | `buff-shimmer.mp3` + warm gold shimmer. |
| **Spell Cast / Concentration Check** | Tactile confirmation on cast or urgent jolt when taking damage while concentrating. | `SeatOutcome::Cast` / damage while concentrating. | `arcane-cast.mp3` on cast; `ward-hum.mp3` + `[70,30,70]` buzz on Concentration check. |

### D. Discovery, Secrets & Inventory
| Effect / Cue | Why Phone, Not TV | Game Trigger | Audio + Companion FX |
| :--- | :--- | :--- | :--- |
| **Trap-Sense / Secret Clue Tingle** | Private "something feels off" ping only for the perceiving hero. | Secret clue / private `SeatThought`. | `$0` Web Audio high-harmonic shimmer + silver/cyan edge pulse. |
| **Loot / Gold Purchase / Pickup** | Tactile Bag/Shop confirmation without cluttering TV speakers. | `SeatOutcome::Bought` / `inventory::receive`. | `$0` Web Audio metallic coin clink or `bubble-pop.mp3`. |
| **Cursed Item Whisper / Secret Handout** | Alerts one player privately to a cursed whisper or new secret note. | Cursed item trigger / `SeatTalk::note`. | Private whisper TTS or `bubble-pop.mp3` + `[20]` tap. |

---

## 2. Key Codebase Findings & Security Invariants

1. **Zero-cost SFX assets already exist in-repo:** ~100+ tiny pre-generated `.mp3` files (`6–29 KB` each) already live under `assets/battle/audio/sfx/` and `assets/ui/generated/sfx/`. Serving a curated ~18-file allow-list at `GET /playground/sfx/{name}` (`Cache-Control: public, max-age=86400`) decoded into Web Audio `AudioBuffer`s gives `<5ms` polyphonic playback at **`$0` per play**.
2. **Mobile Autoplay Unlock Gap Caught:** `df-playground/src/audio.rs` already runs on phones, but `.ph-join-layer` mounts outside `#root` so lobby/join/ready taps never call `audio::unlock()`. Attaching a single capture-phase `pointerdown`/`keydown` listener on `document` in `app.rs::start()` silently unlocks both `AudioContext` and a persistent reusable `<audio>` element on the very first tap (zero nag modal).
3. **Deduplication & Stale-Cue Guard:** Mirror `SceneOverlay::cue_count` on `SeatView` (`phone_cue_count: u64` + `phone_cues: Vec<PhoneCue>`, bounded ring buffer of 12 per seat in `SeatTalk`) with `sessionStorage`-persisted `seen_phone_cue` cursor + `elapsed_ms <= 15_000` freshness guard, plus `app.announce_content()` so `WatchSeat` delivers cues in `<50ms` and 2s HTTP polls / F5 reloads never replay old cues.
4. **Airtight Privacy for Whisper Audio (NEVER `/playground/media/voice-*.mp3`):**
   - Public media links are not seat-bound. Private whispers MUST use a dedicated `GET /play/seat/audio/{clip_id}` route backed by a bounded per-seat in-memory `PrivateAudioStore` (128-bit random hex IDs, max 6 clips / 2 MiB per seat, `Cache-Control: private, no-store`, zero disk retention, dropped on `forget_seat`).
   - Authenticated via the existing same-origin `HttpOnly` `df_seat_key` cookie + `withheld_gate` + strict `clip.owner_seat == caller.seat` check (mismatched seats get `404`).
   - Private whispers NEVER touch `talk.hear(...)`, `FrameAudience::Shared`, or shared logs.
5. **Per-Phone Audio Mode Toggle (`More` menu, `localStorage`):**
   - `All` (`"Phone FX: All"`, default) / `WhispersOnly` (`"Phone FX: Whispers only"`, anti-echo near TV) / `Silent` (`"Phone FX: Off (visual only)"` — whisper captions + subtle edge flash always delivered).
6. **CSS Constraint:** Radial `.ph-fx-edge` flashes in `assets/playground/phone.css` MUST NOT use `prefers-reduced-motion` (`motion_style_tests/theme.rs:91`).

---

## 3. Phased Delivery Plan

- **Wave 1 (Quick Win — `$0` SFX + Haptics + Edge Flash + Mobile Unlock):**
  - Wire `PhoneCue` / `PhoneEffectKind` / `PhoneEdgeFx` onto `SeatTalk` & `SeatView`, serve `/playground/sfx/{name}`, build `df-playground/src/phone_fx.rs` (Web Audio cache + procedural heartbeat/thud/clink + `navigator.vibrate` + `.ph-fx-edge`), fix `document` capture-phase autoplay unlock, add 3-state `PhoneAudioMode` in `More`, and hook immediate triggers (`YourTurn`, `Nat20`, `Nat1`, `SpellCast`, `LootGain`, `PrivateNote`).
- **Wave 2 (Private Spoken Whispers & Telepathy):**
  - Add `PrivateAudioStore` + `GET /play/seat/audio/{clip_id}`, add `SpeechDelivery::Whisper` ElevenLabs voice settings (`stability=0.34`, `0.90x` cadence), add closed-schema `StorytellerTurn.private_whisper` in `turn_loop.rs`, render dismissible tap-to-replay private whisper banner on the targeted phone only, and add cross-seat `404` + zero-TV-leakage security tests.
- **Wave 3 (Combat, Vitals & 3D Battle Handset FX):**
  - Hook HP/condition/concentration deltas in `creation/vitals.rs` (`DamageLight/Heavy/Critical`, `Healed`, `LowHpHeartbeat`, `Downed`, `ConditionOnset`) and mirror lightweight SFX + haptics + edge flash in `df-battle-hand` without double-firing on battle exit.
