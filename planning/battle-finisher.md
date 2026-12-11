# Battle finishing moves

Owner, 2026-12-08: "wire in fal.ai seedance 2 finishing move video generation and playback but
don't actually send the api call due to budget concerns, just make sure it's ready for testing
another time".

A killing blow on a foe can get a short generated clip. The TV plays it over the battlefield after
the kill has had its moment on screen. The clip is cosmetic only: the battle never waits for it, and
the rules, dice and recording never see it. It ships **off**. The development fake answers a fixture
clip, and the live adapter (Seedance 2 on fal) has never been called.

## How it works

- **Host** (`crates/df-battle-host/src/finisher.rs`, `finisher/*.rs`):
  - Each battle state read passes the snapshot to `FinisherDirector::observe`. It finds new killing
    blows by a hero on a foe and rates them as `killing_blow`, `critical`, `boss` (the foe worth
    strictly the most XP) or `last_foe`.
  - For each blow at or above the least drama, it spawns one owned task and returns at once.
  - The task builds the prompt (`finisher::prompt::FINISHER_PROMPT` plus quoted facts from the
    server: attacker, move, foe, place, look of the scene grade, moment). The attacker's and foe's
    sprite art from the VFX manifest are the `@Image` references.
  - It admits the request against the caps, writes the ledger, calls the provider once under the
    deadline, checks the MP4 and caches it by id, noting whether it carries a sound track.
  - **Cap priority** (`finisher::takes_battle_slot`): the battle's last slot is held for the last
    foe or a boss. An ordinary or critical killing blow takes a slot only while more than one is
    left; a boss, the last foe and the dev route's request may take the last one. With the default
    of one slot per battle, only a boss or the last foe gets a clip.
- **Page** (`crates/df-battlefield/src/finisher.rs`, `finisher_play.rs`):
  - Reads `GET /battle/finisher/{level}` once a second.
  - A ready clip plays once its kill moment has had `KILL_MOMENT_MS` (1.8 s) on screen, one clip at
    a time. The frame is letterboxed, with the attacker's name and the move, and fades in and out
    over 600 ms.
  - Escape or Skip ends it. A clip not ready within `PLAY_WINDOW_MS` (15 s) is not played live
    (`skipped reason=late_recap`). It waits for the recap.
  - **Recap**: once the list says the battle ended (`battle_ended`), and the ending moment (the
    victory or defeat banner) has had `RECAP_DELAY_MS` (4 s), the late clips that are ready play
    one by one, oldest first, under a "Finishing moves" kicker (`play reason=late_recap`). A late
    clip the host gave up on leaves the recap, and a restarted battle (`battle` changes) drops it.
    Every ready clip stays listed with its clip id, and its file stays cached, for a later replay.
  - Sound: requests send `generate_audio: true`, and the MP4 check accepts one AAC track beside
    the video for Seedance only. The battle's own music and sounds keep playing, so the video is
    always muted. It is labelled "Muted" when the clip has a sound track (`audio` in the list) and
    "No sound" when it has none.
- **Routes:**
  - `GET /battle/finisher-clip/{clip}` serves the clip as `video/mp4`.
  - `POST /battle/finisher-log/{level}` takes the page's play, end and skip reports.
  - `GET /battle/spend/{level}` (host-authorized) returns completed `VideoSpendRecord` items for
    `df-table-host` (`battle_session::sync_battle_video_spend`) to deduct actual video generation
    costs (`supplier + DF_PROFIT_MARGIN_BPS`, billed at the model that actually ran) from the
    customer's Shared Session Compute Authorization pool (`SessionSpendLedger`, `ModelKind::Video`).
  - `GET /dev/battle/finisher` is the dev view: tier, ladder, settings, ledger totals and prompts.
  - `POST /dev/battle/finisher?level=<id>[&attacker=<id>][&target=<id>]` asks for one finisher now,
    under the same caps.
- **Log lines (`BATTLE finisher ...`):**
  - `enabled` and `disabled reason=` at start.
  - `request id= level= clip= provider= model= seconds= cost_micro_dollars=`, then
    `ready ... cache=hit|miss audio=true|false ms= since_kill_ms=`, or `skipped reason=`.
  - `fallback id= level= clip= primary_model= backup_model= reason=` when a primary provider failure
    or deadline automatically falls back to the `backup` ladder slot (rebuilding the prompt in the
    backup model's reference tag syntax).
  - `billed id= level= clip= provider= model= fallback_from= supplier_micro_usd= margin_bps= billed_micro_usd=`
    plus `SPEND kind=video ...`.
  - `provider_failed cause= request= status=`, `passed` (below the least drama) and
    `ledger_unwritable`.
  - From the page: `play|end|skipped id= level= reason= waited_ms= duration_ms=`. A late clip
    logs `skipped reason=late_recap` when it misses its window, then `play reason=late_recap` in
    the recap.

## 3-Tier Finisher Ladder & Automatic Backup Fallback

Owner decision, 2026-12-10: **`good` = HappyWan**, **`best` = Seedance 2.5**, **`backup` = Wan 3.0**.

- Selecting `good` (default, cheapest dev rate `480p`, `4s`) runs **HappyWan**
  (`alibaba/happy-wan/reference-to-video`) with **Wan 3.0** (`alibaba/wan-3.0/reference-to-video`)
  attached as the automatic backup.
- Selecting `best` runs **Seedance 2.5** (`bytedance/seedance-2.5/reference-to-video`) with
  **Wan 3.0** attached as the automatic backup.
- Selecting `backup` runs **Wan 3.0** directly (no self-fallback loop).
- Every slot in the ladder is overridable by environment variable so providers remain swappable
  without code changes (`AGENTS.md`).
- Customer billing always uses published Fal.ai **list rates** from the single canonical tariff in
  `df_commerce::margin::video_tariff_micro_usd_per_second` (never temporary promo discounts), plus
  `DF_PROFIT_MARGIN_BPS` (default `20%` / `2_000` bps), billed at the **actual model that produced
  the clip** (primary or fallback).

## Settings (environment of `df-battle serve`)

| Variable | Default | Meaning |
|---|---|---|
| `DF_BATTLE_FINISHER` | `off` | `off`, `fake` (fixture clip) or `fal` (live). |
| `DF_BATTLE_FINISHER_TIER` | `good` | Quality tier: `good` (HappyWan), `best` (Seedance 2.5), or `backup` (Wan 3.0). |
| `DF_BATTLE_FINISHER_GOOD_MODEL` | `alibaba/happy-wan/reference-to-video` | Swappable model override for the `good` ladder slot. |
| `DF_BATTLE_FINISHER_BEST_MODEL` | `bytedance/seedance-2.5/reference-to-video` | Swappable model override for the `best` ladder slot. |
| `DF_BATTLE_FINISHER_BACKUP_MODEL` | `alibaba/wan-3.0/reference-to-video` | Swappable model override for the `backup` slot & automatic fallback. |
| `DF_BATTLE_FINISHER_MODEL` | active tier's model | Explicit model override bypassing the selected tier slot. |
| `DF_BATTLE_FINISHER_RESOLUTION` | `480p` | `480p` (cheapest dev default), `720p`, or `1080p`. |
| `DF_BATTLE_FINISHER_SECONDS` | `4` | Clip length, 2 to 45 (model bounds enforced by `df_providers`). |
| `DF_BATTLE_FINISHER_PER_BATTLE` | `1` | Most requests per battle; the last is held for the last foe or a boss. A restart is a new battle. |
| `DF_BATTLE_FINISHER_PER_HOUR` | `2` | Most requests in any rolling hour, across restarts (ledger). |
| `DF_BATTLE_FINISHER_SPEND_CAP_USD` | none | **Required for `fal`.** Total estimated spend the ledger allows, ever. Without it the finisher stays off. |
| `DF_BATTLE_FINISHER_USD_PER_SECOND` | canonical `df_commerce::margin` list rate | Estimated supplier price per clip second (overridable via env). |
| `DF_BATTLE_FINISHER_LEAST_DRAMA` | `critical` | `killing_blow`, `critical`, `boss`, `last_foe`. |
| `DF_BATTLE_FINISHER_DEADLINE_S` | `300` | Whole-call deadline per attempt. Primary failure/timeout falls back once to `backup`. |
| `DF_BATTLE_FINISHER_FAKE_DELAY_MS` | `4000` | The fake's stand-in for provider time. |
| `DF_BATTLE_FINISHER_LEDGER` | `artifacts/battle/finisher-ledger.json` | Request ledger: spend, requests, cache hits, refusals, each entry's status and time. |
| `DF_BATTLE_FINISHER_CLIPS` | `artifacts/battle/finisher-clips` | Cached clips, `<sha256>.mp4`. The same request is never paid twice. |
| `DF_FAL_KEY` (else `FAL_KEY`) | none | fal key, read only when the provider is `fal`. Never logged. |

A request is refused, with nothing sent, when:

- the clip is already cached (a cache hit);
- the same clip is in flight (the request joins it);
- the per-battle or per-hour cap is reached, or the blow is ordinary or critical and only the slot
  held for the last foe or a boss is left;
- the request would pass the spend cap;
- the ledger cannot be written, since a request is written down before it is sent.

The cache key is the SHA-256 of provider, model, shape, prompt and reference pictures, so a fake
clip is never served for a live request.

## Seedance 2 on fal

- **Endpoints** (`df_providers::SEEDANCE_2_*`):
  - `bytedance/seedance-2.0/image-to-video`
  - `bytedance/seedance-2.0/fast/image-to-video`
  - `bytedance/seedance-2.0/reference-to-video`
  - `bytedance/seedance-2.0/fast/reference-to-video`
- **Schema source**: fal's model pages and queue OpenAPI
  (`https://fal.ai/api/openapi/queue/openapi.json?endpoint_id=<endpoint>`), read 2026-12-08.
- **Body sent**: `prompt`, `resolution`, `duration` (string), `aspect_ratio`,
  `generate_audio: true`, `codec: "H264"`, and either `image_url` (with an optional
  `end_image_url`) or `image_urls` (up to 9).
- **Output**: `video.url` (with an optional `content_type`). It is fetched only from fal's pinned
  hosts: the media hosts (`fal.media`, `v3.fal.media`, `v3b.fal.media`) and fal's output bucket,
  `https://storage.googleapis.com/falserverless/...`, the host of fal's documented Seedance example
  output. The bucket URL must name that bucket and pass the same path rules as a media host's URL.
  Any other bucket or host on `storage.googleapis.com` is refused before any fetch. The clip is
  checked as an MP4: one H.264 video track (Baseline, Main or High profile) and, for Seedance
  only, at most one AAC track. Wan and Kling clips stay single-track.
- **Price** (fal model pages, read 2026-12-08; check again before a test):
  - Standard: $0.3034 per second at 720p.
  - Fast: $0.2419 per second at 720p.
  - Token pricing as fal states it: $0.014 (standard) and $0.0112 (fast) per 1,000 tokens, where
    tokens = height × width × seconds × 24 / 1024.
  - The default finisher (fast reference-to-video, 5 s, 720p) is about **$1.21 a clip**.

## Running a real test later

1. Build the host and page as usual (`development/battle.sh build`).
2. Start the host with the live finisher, a small cap and the key from your own shell:

   ```sh
   DF_BATTLE_FINISHER=fal DF_BATTLE_FINISHER_SPEND_CAP_USD=2.5 DF_FAL_KEY=... development/battle.sh serve
   ```

   The start line must read
   `BATTLE finisher enabled provider=fal model=... spend_cap_micro_dollars=2500000 clip_cost_micro_dollars=1209500`.
3. Open the battlefield page. Then ask for one finisher with
   `curl -X POST "http://127.0.0.1:7890/dev/battle/finisher?level=<id>"`, or let a critical killing
   blow happen.
4. Watch `GET /dev/battle/finisher` (prompt, state, spend) and the `BATTLE finisher` log lines.
   The page plays the clip live only if it is ready within 15 s of the kill. A slower clip plays in
   the recap 4 s after the battle ends, and stays cached: request it again (a cache hit, free) to
   see it play live.

Before the first live call, check these open points:

- The output bucket's path is taken from fal's example output
  (`storage.googleapis.com/falserverless/...`). A real result on another bucket or host is refused
  (`provider_failed cause=contract`). Widen `df_providers` `fal_output_locator` only with fal's
  documentation or a real result in hand.
- The MP4 check has only seen ffmpeg-made High-profile and AAC fixtures
  (`crates/df-providers/tests/fixtures/`), not a real Seedance clip. A real clip it refuses is
  logged as `invalid_clip`. Keep the clip as a sample and widen the check from it.
- Generation probably takes longer than the 15 s play window, so live clips will mostly play in the
  recap.
- The caps stay: the owner asked for budget limits. Planning rule 8.4 limits the length of model
  answers, not spend.

## Development

- Fake run: set `DF_BATTLE_FINISHER=fake`. The clip is `assets/battle/finisher/fixtures/strike.mp4`,
  named by `assets/battle/finisher/manifest.json`.
- Tests: `cargo test -p df-battle-host --lib finisher`, `cargo test -p df-battlefield --lib finisher`
  and `cargo test -p df-providers --test fal_media`. Every test uses the fake or the loopback fal
  fixture.
