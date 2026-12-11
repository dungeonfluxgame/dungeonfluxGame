# DungeonFlux Live Playtest Spend & Business Unit-Economics Audit

**Audit Date:** `2026-12-11` (`21:22 UTC` snapshot)  
**Scope:** Read-only forensic audit of live alpha session `41e7f720afe55301cbeb78c9b979b019` (`3` players, `121` completed turns, `3.02` wall-clock gameplay hours) and all `5` alpha sessions on `157.230.52.8`, cross-checked against `session-pool.json`, `telemetry.sqlite3` (`22,729` records), `audio-spend.json`, `docker logs dungeonflux-demo-game`, `crates/df-commerce/src/margin.rs`, `crates/df-table-host/src/{spend,audio_cost,locate/scan,imagegen/service}.rs`, `content/pricing.json`, `planning/pricing-and-costs.md`, and `planning/florida-llc-legal-and-business-plan.md`.

---

## Executive Summary

1. **Ledger Arithmetic Is 100% Exact (`$0.000000` Discrepancy), But 3 Metering Gaps & 3 Tariff Distortions Skew Reality:**
   - Across all `5` alpha sessions (`$65.00` contributed, `$33.4914` unspent balance, **`$31.5086` billed**), `contributed - remaining_balance + deficit == total_billed` holds to the **exact micro-dollar (`0` error)** with **zero double-charges**.
   - In `41e7f720`, `telemetry.sqlite3` reconstructs **all `583` metered calls** (`$14.422264` supplier + `$2.884598` margin @ `2,000 bps` = **`$17.306862` billed**), matching `session-pool.json` header totals to **`$0.000000`** (while `session-pool.json`'s `entries[]` ring buffer evicted the earliest `83` calls / `$3.0564` due to `MAX_SPEND_ENTRIES = 500`).
   - **Critical Leakage (`ALPHA-100`):** All **`78` paid `fal.ai` SAM3 segmentation calls** (`562` HTTP exchanges) in `41e7f720` ran **completely unmetered** (`$0.78` supplier leak @ `$0.01/call` `sam-3-1`, including `2` calls dispatched after `pool_balance == $0.00`) because `narrative/scene_plate.rs:1504` invokes `locate::scan::scan_picture(...)`, which hardcodes `spend = None` (`locate/scan.rs:261`).
   - **Critical Tariff Mismatches:** `df-table-host` overstates ElevenLabs `eleven_flash_v2_5` TTS supplier cost by **3.75×** (`$0.15/1K` in `audio_cost.rs:32` vs. `$0.04/1K` in `content/pricing.json` → `$4.62` booked vs. `$1.23` actual cash), ElevenLabs `music_v2` by **4.0×** (`$0.60/min` vs. `$0.15/min`), and `scribe_v2` STT by **1.77×** (`$0.006/min` vs. `$0.22/hr`). Meanwhile, `locate/scan.rs:46` hardcodes `SAM_SEGMENT_SUPPLIER_MICRO_USD = 50_000` (`$0.05/call` — **5×–10×** above `fal.ai` list price).
2. **`ALPHA-086` (Quiet Storyteller on `v0.5.9`) Measurably Cut TTS Cost by `-32.3%` to `-36.6%` per Turn:**
   - Pre-`v0.5.9` (`108` turns): DM spoke on **100.0%** of turns (`261.1` total chars/turn, `$0.0470`/turn billed).
   - `v0.5.9` (`Turns 111–123`, `n=13`): DM voiced dropped to **53.8%**, cutting **DM TTS `-50.3%`** and **total TTS `-32.3%`** (`176.8` chars/turn, `$0.0318`/turn).
   - Direct-dialogue window (`Turns 114–123`, `n=10`): **60%** of turns skipped DM TTS (`0` DM chars), cutting **DM TTS `-57.4%`** and **total TTS `-36.6%`** (`165.5` chars/turn, `$0.0298`/turn).
3. **Unit Economics Verdict — The `20%` Markup (`1.20×`) Loses Money on Commercial Paid APIs:**
   - A `+20%` markup yields only **`16.67%` gross margin on revenue** (`0.20 / 1.20`). After Stripe fees (`5.90%` on `$10` packs, `4.10%` on `$25` packs), `5%` retry/failed-call absorption, unmetered leakage, and `$0.50–$2.00/session` hosting/DB overhead, net contribution is **`-6.5%` to `-3.1%` (net loss)** on optimized or metered sessions.
   - **Path to `48%` Net Contribution Margin at `$3.01/player` for a 3-Hour Night:** Eliminating `60s` wall-clock plate churn (`27` plates = `$3.36` wasted in `41e7f720`), keeping `ALPHA-086` quiet Storyteller, using `sam-3` (`$0.005/call`), and calibrating commercial pricing to **`2.0×–2.5×` (`50%–60%` gross margin)** on real paid-API tariffs cuts 3-hour `Immersive` raw COGS from **`$8.95` → `$3.61`** and yields **`+$4.36/session` pre-tax (`+$3.06` after ~30% FL LLC federal pass-through tax)** at a highly competitive **`$9.03/night` (`$3.01/player`)** on `$25` packs.

---

## 1. Live Spend Metering & Reconciliation Audit

### 1.1 All 5 Alpha Sessions Reconciliation (`2026-12-11`)

Every session persisted under `/var/lib/dungeonflux-table/playground/sessions/*/players/session-pool.json` was verified against `contributed - pool_balance + pool_deficit == total_billed` and `total_supplier + total_margin == total_billed`:

| Session ID | Margin | Contributed | Pool Bal | Deficit | Supplier USD | Margin USD | Billed USD | Recon Diff | Entries (JSON / Total) | Active UTC Window |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| `41e7f720` (snapshot 21:15) | 20% | $17.0000 | $0.0000 | $0.1782 | $14.3151 | $2.8632 | $17.1782 | `$0` | 500 / 581 | `17:58–21:15` |
| **`41e7f720` (final 21:21)** | **20%** | **$37.0000** | **$19.6931** | **$0.0000** | **$14.4223** | **$2.8846** | **$17.3069** | **`$0`** | **500 / 583** | **`17:58–21:21`** |
| `524827c6` | 20% | $7.0000 | $4.0878 | $0.0000 | $2.4269 | $0.4854 | $2.9122 | `$0` | 37 / 37 | `14:20–14:41` |
| `876409b8` | 20% | $7.0000 | $5.4383 | $0.0000 | $1.3014 | $0.2603 | $1.5617 | `$0` | 17 / 17 | `04:36–04:46` |
| `b8f4f365` | 20% | $7.0000 | $1.7087 | $0.0000 | $4.4094 | $0.8819 | $5.2913 | `$0` | 46 / 46 | `16:21–17:52` |
| `c8c6c43e` | 20% | $7.0000 | $2.5636 | $0.0000 | $3.6970 | $0.7394 | $4.4364 | `$0` | 72 / 72 | `12:21–14:10` |
| **Total (5 Sessions)** | **20%** | **$65.0000** | **$33.4914** | **$0.0000** | **$26.2570** | **$5.2516** | **$31.5086** | **`$0`** | **672 / 755** | **`04:36–21:21`** |

- **Deficit Repayment Verification:** Between `21:15:25 UTC` and `21:21:33 UTC`, a `+$20.00` top-up cleanly retired the `$0.178219` deficit (`$20.00 - $0.178219 = $19.821781`), after which `2` metered calls (`$0.127781` clock plate + `$0.000862` identity text) brought the balance to exactly `$19.693138`.
- **Per-Entry Margin Math & Duplicate Check:** Zero rounding/formula errors (`billed == ceil(supplier * 1.20)`) and **zero duplicate/double-charged entries** across all `500` retained JSON entries and all `583` telemetry `SPEND` rows.
- **Note on `session-pool.json` Ring Buffer:** `MAX_SPEND_ENTRIES = 500` (`crates/df-table-host/src/spend.rs:68`) evicted the earliest `83` entries (`$3.0564` billed) from `entries[]` while preserving cumulative header totals. `telemetry.sqlite3` captured all `583` calls with **`0` micro-USD drift** (`$17.306862` vs. `$17.306862`).

### 1.2 Complete Spend Breakdown — Session `41e7f720` (All `583` Metered Calls)

| Kind | Provider | Model | Calls | Supplier USD | Margin USD (20%) | Billed USD | Avg Billed / Call | % of Metered |
| :--- | :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `image` | `codex-cli` | `codex-cli` | 97 | $9.551240 | $1.910290 | $11.461530 | $0.118160 | **66.23%** |
| `tts` | `speech` | `eleven_flash_v2_5` | 176 | $4.624350 | $0.924870 | $5.549220 | $0.031530 | **32.06%** |
| `text` | `codex` | `codex` | 258 | $0.212074 | $0.042518 | $0.254592 | $0.000987 | **1.47%** |
| `stt` | `speech` | `scribe_v2` | 52 | $0.034600 | $0.006920 | $0.041520 | $0.000798 | **0.24%** |
| `music` | `tempo` | `music_v2` (cached) | 0 (`20` hits) | $0.000000 | $0.000000 | $0.000000 | $0.000000 | **0.00%** |
| `video` / `battle` | — | — | 0 | $0.000000 | $0.000000 | $0.000000 | — | **0.00%** |
| **Metered Total** | | | **583** | **$14.422264** | **$2.884598** | **$17.306862** | **$0.029686** | **100.00%** |
| *Unmetered (`ALPHA-100`)* | *`fal`* | *`fal-ai/sam-3-1/image-rle`* | *78* | *$0.780000 (leak)* | *$0.000000* | *$0.000000* | *($0.010000 sup)* | *+4.51% leak* |
| *Absorbed (`ALPHA-104`)* | *`codex-cli`* | *3 failed Look Studio jobs* | *3* | *~$0.240000 (est)* | *$0.000000* | *$0.000000* | *($0.080000 est)* | *+1.39% leak* |

*(Music note: `5` adventure tracks × `60s` were generated once in earlier session `b8f4f365` for `$3.00` supplier / `$3.60` billed, then reused `20` times in `41e7f720` for `$0.00`.)*

### 1.3 Granular Cost Sub-Breakdowns in `41e7f720`

#### A. Image Generation (`97` Stored Images = `$11.4615` Billed / `66.2%` of Session)

| Image Category | Calls | Supplier USD | Billed USD | Avg Billed | Avg In / Out Tokens | Avg Latency | % of Image Spend |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Turn-triggered scene plates (`plate-*-turn-*`) | 53 | $5.6049 | $6.7259 | $0.1269 | 9,445 / 1,006 | 71.2s | **58.7%** |
| **60s clock auto-refresh plates (`plate-*-clock-*`)** | **27** | **$2.7959** | **$3.3551** | **$0.1243** | **9,159 / 1,009** | **69.9s** | **29.3%** |
| Hero creation Look Studio (`look/ref/head/portrait/ready`) | 16 | $1.0418 | $1.2501 | $0.0781 | 7,212 / 247 | 34.7s | **10.9%** |
| Opening scene plate (`plate-*-opening-*`) | 1 | $0.1087 | $0.1305 | $0.1305 | 11,350 / 598 | 126.5s | **1.1%** |

- **Key Finding #1:** **`27` automatic 60-second clock refreshes (`ALPHA-067`) burned `$3.3551` (`19.4%` of the entire session bill!)** — nearly 3× the entire one-time hero-creation cost for all 3 players (`$1.2501`).
- **Key Finding #2:** `imagegen/service.rs:779-785` prices Codex CLI images using `image_token_supplier_micro_usd` (`$8/1M` input, `$30/1M` output) applied to the Codex CLI agent harness's ~9.2K input tokens + ~1K output tokens (`~$0.105/plate`).

#### B. TTS Voice Synthesis (`176` Calls, `30,829` Chars = `$5.5492` Billed / `32.1%` of Session)

| Role | Calls | Total Chars | Avg Chars/Call | Metered Supplier (`$0.15/1K`) | Billed (`+20%`) | % of TTS | True ElevenLabs Cash (`$0.04/1K`) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Storyteller (`narrator`) | 116 | 25,105 | 216.4 | $3.7658 | $4.5189 | **81.4%** | $1.0042 |
| NPCs (`11` cast characters) | 60 | 5,724 | 95.4 | $0.8586 | $1.0303 | **18.6%** | $0.2290 |
| **Total TTS** | **176** | **30,829** | **175.2** | **$4.6244** | **$5.5492** | **100.0%** | **$1.2332** |

*(Top NPCs: `elira_venn` 14 calls / `$0.23`, `derren_pike` 13 / `$0.22`, `merren_flint` 9 / `$0.18`, `corren_vale` 9 / `$0.16`, `sella_rook` 4 / `$0.09`.)*

#### C. Text LLM (`258` Calls, `1.903M` Input [`10.3%` Cached] / `78.5K` Output = `$0.2546` Billed / `1.5%`)

| Purpose / Output | Calls | Input Tokens | Cached Input | Output Tokens | Metered Supplier (`gpt-6-luna`) | Billed (`+20%`) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `storyteller/storyteller_turn` | 122 | 1,095,884 | 148,736 | 65,984 | $0.1293 | $0.1552 |
| `character_identity/character_matches` | 76 | 496,078 | 6,656 | 10,130 | $0.0541 | $0.0650 |
| `storyteller/npc_epistemic_reply` | 51 | 265,323 | 39,936 | 1,994 | $0.0240 | $0.0288 |
| `storyteller/look_category` + `look_details` + `check` | 9 | 45,500 | 0 | 412 | $0.0047 | $0.0057 |
| **Total Text** | **258** | **1,902,785** | **195,328 (10.3%)** | **78,520** | **$0.2121** | **$0.2546** |

- **Paid OpenAI API Re-Pricing of Exact `41e7f720` Tokens (with 10.3% cache / without cache):**
  - `gpt-6-luna` (`$0.10 / $0.01 / $0.50`): **`$0.2120`** / `$0.2295`
  - `95% Luna / 5% Sol` blend (`pricing-and-costs.md`): **`$0.4123`** / `$0.4476`
  - `gpt-5.4-mini` (`$0.75 / $0.075 / $4.50`): **`$1.6486`** / `$1.7804`
  - `gpt-6.1-sol` (`$2.00 / $0.10 / $10.00`): **`$4.2196`** / `$4.5908`

#### D. STT (`52` Calls = `$0.0415` Billed / `0.24%`)
- `320.5s` (`5.34 min`) raw player speech (`662` words) → `346` ceil-rounded seconds billed at `100 micro-USD/s` (`$0.006/min`) = `$0.0346` supplier / `$0.0415` billed. Actual ElevenLabs `scribe_v2` list (`$0.22/hr`) is **`$0.0196`** (1.77× over-metered).

### 1.4 Flagged Metering Gaps, Tariff Discrepancies & Accounting Bugs

| Issue | Severity | Live Evidence (`41e7f720` / Code) | Financial Impact |
| :--- | :--- | :--- | :--- |
| **`ALPHA-100`: Unmetered `fal.ai` SAM3** | **High** | **`78` job submissions** (`562` HTTP calls) in `41e7f720` (`89` across all sessions) ran with `0` `SPEND` entries; **`2` ran at `$0.00` pool balance**. Root cause: `narrative/scene_plate.rs:1504` calls `scan_picture(...)` which passes `spend = None` (`locate/scan.rs:261`). | **`$0.78`** unmetered leak in `41e7f720` (`sam-3-1` @ `$0.01/call`). |
| **SAM3 Over-Tariff Landmine** | **Medium** | `crates/df-table-host/src/locate/scan.rs:46` hardcodes `SAM_SEGMENT_SUPPLIER_MICRO_USD = 50_000` (`$0.05/call`), **5×** `sam-3-1` (`$0.01`) and **10×** `sam-3` (`$0.005`). | Fixing `ALPHA-100` without lowering this constant would overbill `$4.68` vs. `$0.94` for 78 scans! |
| **TTS & Music Supplier Over-Metering** | **High** | `audio_cost.rs:32,34` hardcodes TTS at **`$0.15/1K`** (vs. `$0.04/1K` ElevenLabs Flash v2.5 = **3.75×**) and Music at **`$0.60/min`** (vs. `$0.15/min` `music_v2` = **4.0×**). | `$3.39` phantom TTS supplier cost in `41e7f720`; `$2.25` phantom music cost in `b8f4f365`. Under FTC/FDUTPA, internal cost tables must match actual supplier tariffs. |
| **`ALPHA-104`: Failed ImageGen & Rejected Turn** | **Low** | `3` failed Look Studio jobs (`look-2-v1`, `look-3-v1`, `look-3-v2`) rightly charged players `$0`, unbooked to `5200`. Conversely, `1` schema-rejected `turn:18` (`8,758` in / `616` out) billed the pool **`$0.001421`**. | `~$0.24` unbooked supplier exposure; `$0.0014` unfair player charge. |
| **`ALPHA-099` / `ALPHA-101` / `ALPHA-103`** | **Blocker** | `session-pool.json` is uncoupled from PostgreSQL `finance` (`$33.49` unspent across 5 sessions never refunded to Postgres wallet); manual top-ups (`+$15`, `+$20`) omit `operation_id`; `14` `scene_plate_failed kind=clock` errors fired on depleted pool (`7` consecutive retries). | Blocks real-money launch; must settle atomically against Postgres `finance` + pause clock plates on `InsufficientPool`. |

---

## 2. `ALPHA-086` Quiet Storyteller Impact Analysis (`v0.5.9`)

Session `41e7f720` upgraded live across `v0.5.6 → v0.5.7 → v0.5.8 → v0.5.9` (`ALPHA-086` landed at `20:59 UTC`, Turn `111`). Excluding the one-time opening narration (`voice-40.mp3`, `328` chars):

| Build Cohort | Turns (`n`) | DM Voiced % | Quiet-DM + NPC Turns | DM TTS Chars / Turn | NPC TTS Chars / Turn | Total TTS Chars / Turn | Metered Billed TTS / Turn | True ElevenLabs (`$0.04/1K`) / Turn |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `v0.5.6` (Turns 1–31) | 30 | 100.0% | 0 | 233.0 | 30.9 | 263.9 | $0.04750 | $0.01055 |
| `v0.5.7` (Turns 32–44) | 13 | 100.0% | 0 | 210.2 | 71.4 | 281.5 | $0.05068 | $0.01126 |
| `v0.5.8` (Turns 46–110) | 65 | 100.0% | 0 | 210.1 | 45.7 | 255.8 | $0.04604 | $0.01023 |
| **Pre-`v0.5.9` Combined** | **108** | **100.0%** | **0 (0%)** | **216.5** | **44.7** | **261.1** | **$0.04700** | **$0.01045** |
| **`v0.5.9` All (Turns 111–123)** | **13** | **53.8%** | **6 (46%)** | **107.6** | **69.2** | **176.8** | **$0.03182** | **$0.00707** |
| **`v0.5.9` Direct-NPC Window (114–123)** | **10** | **40.0%** | **6 (60%)** | **92.1** | **73.4** | **165.5** | **$0.02979** | **$0.00662** |

- **Measured Savings (`v0.5.9` all `13` turns vs. Pre-`v0.5.9`):** **DM TTS fell `-50.3%`** (`$0.03896 → $0.01937`/turn) and **Total TTS fell `-32.3%`** (`$0.04700 → $0.03182`/turn; `-30.9%` vs. `v0.5.8` alone).
- **Measured Savings (`Turns 114–123`, `n=10`):** Every single direct-NPC turn (`114, 118, 119, 120, 121, 122`) skipped DM narration completely, cutting **DM TTS `-57.4%`** and **Total TTS `-36.6%`**.
- **Extrapolated 120-Turn Campaign Impact:** Saves **`~10,100–11,500` TTS chars per 3-hour night** (`-$1.82` to `-$2.07` billed at current tariffs, or **`-$0.40` to `-$0.46` true ElevenLabs supplier COGS** per night — while simultaneously making NPC dialogue feel snappier).

---

## 3. Real-World Unit Economics (3-Player Campaign Night)

### 3.1 Observed Activity Baseline (`41e7f720`)
- **Party Size:** `3` players (`hero-1`, `hero-2`, `hero-3`).
- **Time Profile:** `21.81 min` hero creation (`$1.255` one-time Look Studio cost = `$0.42/hero`) + **`3.02 hrs` (`181.34 min`) gameplay wall-clock** (`2.23 hrs` net active play excluding `47.3 min` of deploy restarts and empty-pool pauses).
- **Turn Velocity:** `121` completed turns → **`40.0` turns/wall-clock hour** (`54.2` turns/net active hour), **`~120` turns per standard 3-hour campaign night**.

### 3.2 Cost-Per-Turn, Per-Player-Hour & Per-3-Hour Campaign Night (4 Models)

> **Critical Commercial Constraint:** Alpha ran text & images on `codex-cli` (a developer subscription, `$2.03` actual out-of-pocket ElevenLabs + `fal.ai` cash for `41e7f720`). Consumer/dev Codex CLI **cannot** serve commercial SaaS traffic (`planning/florida-llc-legal-and-business-plan.md §5.1`). Commercial scenarios below price **100% paid commercial APIs** (`content/pricing.json`) for a recurring **3-hour / 120-turn / 3-player (`9` player-hour) campaign night** (excluding one-time `$1.25` hero creation):

| Cost Model (Recurring 3-Hr / 120-Turn / 3-Player Night) | Images + SAM3 | TTS | Text + STT + Music | Raw Supplier COGS | Buffered COGS (`+5%` retries) | Cost / Turn | Cost / Player-Hr (`9 ph`) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **A. Current Alpha Metered Settings** (`81` plates @ `$0.105` + `78` SAM3 `$0.01`, `30.8K` ch @ `$0.15/1K`, Luna) | $9.29 | $4.62 | $0.24 | **$14.15** | **$14.15** *(+$0.78 leak)* | $0.118 | $1.57 |
| **B. Paid-API Unoptimized** (`81` plates @ `$0.08` Kontext/gpt-img + `78` SAM3 `$0.01`, `30.8K` ch @ `$0.04/1K`, 95/5 Luna/Sol) | $7.26 | $1.23 | $0.48 | **$8.97** | **$9.42** | $0.079 | $1.05 |
| **C. Optimized Commercial `Immersive`** (`32` event plates + `5` amortized NPC refs @ `$0.06` + `32` SAM3 @ `$0.005`, Quiet DM `21K` ch @ `$0.04/1K`, cached 95/5 text) | $2.38 | $0.84 | $0.39 | **$3.61** | **$3.79** | **$0.032** | **$0.42** |
| **D. Lean Commercial `Story`** (`18` location/beat plates @ `$0.04` + `18` SAM3 @ `$0.005`, Quiet DM `21K` ch @ `$0.04/1K`, cached Luna) | $0.81 | $0.84 | $0.23 | **$1.88** | **$1.97** | **$0.016** | **$0.22** |

*(Observed `41e7f720` total including 3-hero creation was `$17.31` billed = `$0.143/turn` / `$1.91/player-hr` wall-clock; gameplay-only was `$16.05` billed = `$0.133/turn` / `$1.77/player-hr`.)*

---

## 4. Gross Margin vs. Net Contribution Margin (Stripe, Infra & Tax)

### 4.1 Fixed Infrastructure & Payment Processing Drag
- **Stripe Domestic Card Fees (`2.9% + $0.30` per pack):**
  - `$10` pack: `$0.59` (**`5.90%`**) | `$15` pack: `$0.735` (**`4.90%`**) | `$25` pack: `$1.025` (**`4.10%`**) | `$50` pack: `$1.75` (**`3.50%`**).
- **Infrastructure Overhead:**
  - Current alpha droplet (`157.230.52.8`): `2 vCPU / 2 GiB RAM / 60 GB` DigitalOcean Basic (`~$12–$18/mo`) running local PostgreSQL 18 (`$0` managed DB fee).
  - Commercial single-node envelope (`planning/pricing-and-costs.md`): **`$100/month`** (`$48` 8 GiB / 4 vCPU DO droplet + `$30.45` Managed Postgres + `$21.55` R2/backups) → **`$2.00/session`** at `50` pilot sessions/mo, dropping to **`$0.50/session`** at `200` sessions/mo (`50` weekly tables) and **`$0.25/session`** at `400` sessions/mo.
- **Florida LLC & Federal Pass-Through Tax Impact (`planning/florida-llc-legal-and-business-plan.md §1.5`):**
  - **Florida State Income Tax:** **`0%`** (pass-through LLC); pure electronic SaaS exempt from FL sales tax (avoid marketing audio as standalone VoIP/CST; enable Stripe Tax for multi-state economic nexus).
  - **Federal Income + Self-Employment Tax (Disregarded LLC):** `15.3%` SE tax (on `92.35%` of net profit ≈ `14.13%` effective) plus federal marginal income tax (net of 1/2 SE & 20% QBI deductions) ≈ **`~30%` combined effective federal tax on positive net profit** (stay disregarded LLC until consistent net profit exceeds `$75k–$100k/yr`, then elect S-Corp via Form 2553).

### 4.2 Margin Sensitivity Matrix (Markup on Cost vs. Net Contribution)

*Note: Markup `m` on raw supplier cost gives Gross Margin `= m / (1 + m)`. Net Contribution deducts raw COGS, retries/leaks, Stripe pack fees, and allocated infra. `After-Tax` applies `30%` effective FL LLC federal pass-through tax to positive net profit.*

#### Current Alpha Reality (`41e7f720`: `$14.42` metered sup + `$0.78` SAM3 leak + `$0.20` failed img + `$2.00` pilot infra)
| Markup (`×`) | Rev / Session | Gross Margin | Net Margin (`$10` Pack) | Net Margin (`$25` Pack) | Net Margin (`$50` Pack) | Net `$` (`$25` Pack) | After-Tax `$` (`$25`) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **+20% (`1.20×`)** | **$17.31** | **16.7%** | **-6.5% (LOSS)** | **-4.7% (LOSS)** | **-4.1% (LOSS)** | **-$0.81** | **-$0.81** |
| +50% (`1.50×`) | $21.63 | 33.3% | 13.7% | 15.5% | 16.1% | +$3.34 | +$2.34 |
| +100% (`2.00×`) | $28.84 | 50.0% | 33.8% | 35.6% | 36.2% | +$10.26 | +$7.18 |

#### Scenario B: Paid-API Unoptimized (`$8.95` raw COGS + `5%` retries + `$0.50` infra @ 200 sess/mo)
| Markup (`×`) | Rev / Session | Gross Margin | Net Margin (`$10` Pack) | Net Margin (`$25` Pack) | Net Margin (`$50` Pack) | Net `$` (`$25` Pack) | After-Tax `$` (`$25`) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **+20% (`1.20×`)** | **$10.74** | **16.7%** | **1.9%** | **3.7%** | **4.3%** | **+$0.40** | **+$0.28** |
| +75% (`1.75×`) | $15.67 | 42.9% | 30.9% | 32.7% | 33.3% | +$5.12 | +$3.59 |
| +100% (`2.00×`) | $17.90 | 50.0% | 38.8% | 40.6% | 41.2% | +$7.27 | +$5.09 |

#### Scenario C: Optimized Commercial `Immersive` (`$3.61` raw COGS + `5%` retries + `$0.50` infra @ 200 sess/mo) — **TARGET**
| Markup (`×`) | Rev / Night (`$/Player` @3p) | Gross Margin | Net Margin (`$10` Pack) | Net Margin (`$25` Pack) | Net Margin (`$50` Pack) | Net `$` (`$25` Pack) | After-Tax `$` (`$25`) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **+20% (`1.20×`)** | **$4.33 (`$1.44`)** | **16.7%** | **-4.9% (LOSS)** | **-3.1% (LOSS)** | **-2.5% (LOSS)** | **-$0.14** | **-$0.14** |
| +75% (`1.75×`) | $6.32 (`$2.11`) | 42.9% | 26.2% | 28.0% | 28.6% | +$1.77 | +$1.24 |
| **+100% (`2.00×`)** | **$7.22 (`$2.41`)** | **50.0%** | **34.7%** | **36.5%** | **37.1%** | **+$2.63** | **+$1.84** |
| **+150% (`2.50×`)** | **$9.03 (`$3.01`)** | **60.0%** | **46.6%** | **48.4%** | **49.0%** | **+$4.36** | **+$3.06** |
| +200% (`3.00×`) | $10.83 (`$3.61`) | 66.7% | 54.5% | 56.3% | 56.9% | +$6.10 | +$4.27 |

#### Scenario D: Lean Commercial `Story` (`$1.88` raw COGS + `5%` retries + `$0.50` infra @ 200 sess/mo)
| Markup (`×`) | Rev / Night (`$/Player` @3p) | Gross Margin | Net Margin (`$10` Pack) | Net Margin (`$25` Pack) | Net Margin (`$50` Pack) | Net `$` (`$25` Pack) | After-Tax `$` (`$25`) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **+20% (`1.20×`)** | **$2.26 (`$0.75`)** | **16.7%** | **-15.6% (LOSS)** | **-13.8% (LOSS)** | **-13.2% (LOSS)** | **-$0.31** | **-$0.31** |
| **+150% (`2.50×`)** | **$4.70 (`$1.57`)** | **60.0%** | **41.5%** | **43.3%** | **43.9%** | **+$2.03** | **+$1.42** |
| +200% (`3.00×`) | $5.64 (`$1.88`) | 66.7% | 50.2% | 52.0% | 52.6% | +$2.93 | +$2.05 |

---

## 5. Top 3 Cost Drivers & Ranked Engineering / Pricing Levers

### Top 3 Cost Drivers (Observed & Projected Commercial)
1. **Scene Plate Image Generation (`66.2%` of alpha metered spend; `72%` of Paid-API COGS):** `81` gameplay plates (`53` turn + `27` 60s clock refreshes + `1` opening) burned `$10.21` billed in `41e7f720` (`$6.48` at `$0.08` commercial API). Wall-clock `60s` refreshes alone accounted for **one-third of all gameplay plates (`27/81`)**.
2. **TTS Voice Synthesis (`32.1%` of alpha metered spend; `14%–23%` of Paid-API COGS):** `30,829` chars (`81.4%` DM narrator vs. `18.6%` NPCs) cost `$1.23` real ElevenLabs Flash v2.5 cash (over-metered as `$4.62` supplier / `$5.55` billed).
3. **SAM3 Segmentation + Paid Text/Vision (`13%–24%` of Paid-API COGS):** `78` unmetered `fal.ai` SAM3 scans (`$0.78` on `sam-3-1`) + `258` text/vision calls (`$0.41` on 95/5 Luna/Sol, rising to `$1.65` on `gpt-5.4-mini`) scale linearly with every scene plate and turn.

### Ranked Engineering & Pricing Levers (FinCEN / Florida Ch. 560 Compliant)

| Rank | Lever | Target Impact | Concrete Action |
| :---: | :--- | :--- | :--- |
| **1** | **Replace `60s` Clock Plates with Event-Driven + `300s` Cadence & Tiered Image API** | **`-55%` to `-65%` Image + SAM3 COGS** (`-$4.88/night`) | Disable or lengthen `DF_SCENE_PLATE_INTERVAL_SECS` from `60s → 300s` (or `0` in `Story`, `240s` in `Immersive` only when `turns_since_last_plate >= 2`), reuse cached backtrack plates (`ALPHA-063`), cap recurring NPC ref sheets (`ALPHA-113`) at 1 cached portrait per named NPC, and route `Story` plates to `$0.04` / `Immersive` to `$0.06` commercial image APIs. |
| **2** | **Fix Metering & Tariffs (`ALPHA-099`, `ALPHA-100`, `audio_cost.rs`, `locate/scan.rs`)** | **Eliminates `100%` SAM3 leak & `3.75×` tariff distortion** | Wire `app.spend()` into `scan_picture(...)` (`ALPHA-100`), switch SAM3 `DEFAULT_MODEL` to `fal-ai/sam-3/image-rle` (`$0.005/call`, halving SAM3 COGS) and set `SAM_SEGMENT_SUPPLIER_MICRO_USD = 5_000`; set `audio_cost.rs` defaults to actual ElevenLabs rates (`$0.04/1K` TTS, `$0.15/min` music); settle pools atomically in PostgreSQL `finance` (`ALPHA-099`) and book failed calls to `5200` (`ALPHA-104`). |
| **3** | **Raise Commercial Pricing to `2.0×–2.5×` (`50%–60%` GM) + Pack Floors (`$15/$25/$50`)** | **Lifts Net Margin from `-4.7%` → `+36.5%` to `+48.4%`** | Replace `DF_PROFIT_MARGIN_BPS = 2000` (`+20%`) with a published **Customer Price Schedule** calibrated to **`2.5×` (`+150%` markup = `60%` GM)** on true supplier tariffs (never advertise "at-cost + 20%" per FTC/FDUTPA). Retire `$10` packs (`5.9%` Stripe drag) for **`$15 Starter` (4.9%)**, **`$25 Table` (4.1%)**, and **`$50 Campaign` (3.5%)** non-expiring closed-loop packs. Replace unconditional `$10` free trials with **`$3–$5` 30-day promotional credits** (or *"Buy `$15`, get `$5` bonus"*). |
| **4** | **Preserve `ALPHA-086` Quiet Storyteller + Prompt Caching** | **`-32%` to `-37%` TTS COGS** & **`-25%` Text COGS** | Keep empty `narration: ""` on direct NPC dialogue (`ALPHA-086`) and structure stable system/atlas prefixes in `turn_loop.rs` to raise prompt cache hit rate from `10.3%` → `50%+`. |

### FinCEN / Florida Ch. 560 & Launch Compliance Verification
All recommended pricing and pack structures preserve full regulatory compliance (`planning/florida-llc-legal-and-business-plan.md §4`):
- **Closed-Loop Ceiling:** Maintain hard `$500` pilot cap (`DEFAULT_PILOT_BALANCE_CAP_MICRO_USD`) and permanent `< $2,000` (`$1,999`) ceiling (`FINCEN_CLOSED_LOOP_MAX_MICRO_USD`) on both player accounts and session pools.
- **No P2P / No Cash-Out:** Frame multi-player funding strictly as **Shared Session Compute Authorization** (non-transferable, non-cashable, unconsumed authorization returns to original payer's own balance on session close once `ALPHA-099` lands).
- **Expiry & Refunds:** Purchased compute credits **never expire** (Fla. Stat. § 501.95 / § 717.1045); promotional trial credits expire in **30 days** with zero cash value; refunds follow a bounded **14-day untouched-pack window** + defect/shutdown remedies.
- **Processor & Geo Guardrails:** Launch **Stripe-only** (`DF_PAYPAL_LIVE=false`), US 18+ adults only, `mip_opt_out=true` on Deepgram / ZDR on Groq, zero voiceprints/raw audio persistence, and paid commercial AI APIs only (retire `codex-cli` and `dungeonfluxdnd.com` before commercial revenue).
