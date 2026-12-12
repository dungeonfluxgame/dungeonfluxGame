# Network Bandwidth Optimization & Connection Resilience Architecture

- **Status:** Evidence-Backed Audit & Build-Ready Plan
- **Date:** 2026-12-12
- **Codebase Baseline:** `v0.6.5` (`main`)
- **Related Blueprints:** `planning/collage-vs-full-frame-research.md`, `planning/rpc-transport.md`, `planning/runtime-reliability.md`, `planning/alpha-playtest-log.md` (`ALPHA-038`, `ALPHA-041`, `ALPHA-160`, `ALPHA-161`, `ALPHA-167`), `planning/battle-integration.md`

---

## Executive Summary

A full-stack, byte-level audit of Nginx (`deploy/demo/nginx/dungeonflux.conf`), `df-table-host`, `df-battle-host`, `df-rpc-bridge`, `df-playground`, `df-battlefield`, `df-battle-hand`, `df-portal`, and on-disk media/3D assets shows that a standard **4-player DungeonFlux table (1 TV + 4 Phones: 45 min Narrative + 15 min 3D Battle)** currently consumes **`~368.3 MB / table-hour`** (**`92.1 MB / player-hour`** amortized; **`51.2 MB / phone / hour`** on cellular 5G/Wi-Fi).

Over **80% of this bandwidth is avoidable waste** caused by six concrete defects measured directly in the repository:

1. **Uncompressed multi-MB PNG delivery + cache-busting `?ml=` URL rotation (`204.8 MB / table-hr`, 55.6% of total):** `assets/playground/media/` holds `805` PNGs totaling **`2,137.58 MB`** (median **`2,793 KB`**, `story-*` avg `2,863 KB`, `portrait-*` avg `2,255 KB`, `item-*` avg `2,188 KB`), served with `Cache-Control: no-cache` (`crates/df-table-host/src/media_library.rs:360`) and rotated `?ml=` query strings every 15 minutes (`MEDIA_LINK_LIFETIME_S = 900`, `crates/df-playground/src/limits.rs:196`). Reusing `df-imagery`'s existing static `libwebp-sys2` encoder (`crates/df-imagery/src/raster/webp_lossy.rs`) cuts `head-4.png` (`2,915 KB`) to **`14.0 KB`** (`256×256` WebP q80, **-99.5%**) and scene plates (`3,864 KB`) to **`292–482 KB`** (**-87.5% to -92.4%**).
2. **Broken HTTP caching & unbuffered static proxying (`51.3 MB / table-hr` WASM/dice + repeated battle assets):** `df-battle-host` serves battle WASM (`package_file`, `routes.rs:1414`), all `29` animation clips (`models.rs:91`), and all `16` VFX sprites (`vfx.rs:193`) with **`Cache-Control: no-store`**, and omits `Cache-Control`, `ETag`, and `Range` on `.glb` models, splat chunks, music, narration, and finisher `.mp4` clips (`routes.rs:1368-1393`). `df-portal` serves `/app/assets/*` with `no-cache` and **no `ETag`** (`static_files.rs:68`). `nginx/dungeonflux.conf` sets `proxy_buffering off` globally across `/sessions/` (L104) and `/gameplay` (L275), kills upstream keepalive via `Connection: close` (L3, L101, L273), lacks Brotli/zstd, and omits `model/gltf-binary` from `gzip_types`.
3. **Oversized 3D `.glb` textures immediately discarded by the client GPU + serial `no-store` clips (`25.2 MB / battle`):** The 6 rigged hero `.glb`s (`5.43–6.83 MB` each, `35.13 MB` total) embed `2048×2048` PNG/JPEG textures (`51.6%` of file size), yet **`crates/df-battlefield/src/model_stage.rs:65, 1656, 1675` ALREADY supports `image/webp` AND downscales every texture to `MOST_TEXTURE_PX = 1024` on decode!** Re-encoding `wren-rigged.glb` textures to `1024px` WebP q82 cuts textures from `4,002 KB` to **`248 KB` (-93.8%)**, shrinking the `.glb` from `6.83 MB` → **`3.16 MB` (-53.7%)** before gzip/meshopt. Meanwhile, `model_stage.rs:1604-1610` fetches all `29` `.clip.json` files (`2.99 MB`) **serially** (29 RTTs) with `no-store`.
4. **Unconditional hidden dev & redundant REST polling alongside live gRPC-WS (`28.0+ MB / table-hr`):**
   - `df-battlefield/src/app.rs:570` unconditionally starts `timeline::start_bar` even without `?dev=1`, polling `GET /battle/timeline/{level}` every **`500ms`** (`timeline.rs:198, 391-396`) with zero `ETag` (`1,800` growing JSON responses per 15-min battle!).
   - `df-battlefield/src/finisher_play.rs:187-192` polls `GET /battle/finisher/{level}` every **`1,000ms`** (`900` polls/battle).
   - `df-playground/src/app/seat.rs:2008-2105` polls `GET /play/seat/view` + `GET /play/seat/pages` every **`2,000ms`** (`SEAT_POLL_MS`) **even while `WatchSeat` gRPC-over-WS is connected**, and phones open **two separate WebSockets** to `/playground/grpc` (`frames.rs:288` + `seat.rs:2054`) instead of multiplexing on one HTTP/2 `BrowserConnection`.
5. **Uncompressed full-snapshot gRPC-over-WS streams (`34.7 KB` `BattleView`, `WatchFrame`, `WatchHand`):** Neither `df-rpc-bridge` nor Tonic enables compression (`permessage-deflate` or `tonic::codec::CompressionEncoding::Gzip/Zstd`), and `WatchBattle` resends static `grid.heights`/`grid.walls`, full `scene`, and all `64` historical `feed` entries on every tick (`df-battle-host/src/grpc.rs:185-282`).
6. **Connection resilience gaps on flaky mobile 5G & rolling deploys:** `df-battlefield/src/app.rs:149` and `df-battle-hand/src/app.rs:32` use a fixed `1,500ms` reconnect timer (zero exponential backoff, zero jitter, zero `online`/`visibilitychange` listeners); `df-playground/src/backoff.rs:11-16` lacks jitter (lockstep thundering herd); and unlike `df-playground` (which already has `said`-id idempotent action retry in `seat.rs:1771-1793`), **`df-battle-hand` (`app.rs:449-463`) has zero idempotency keys or retry outbox**—dropping attack/roll taps on a 2-second blip.

### Projected Impact Summary

| Workload Metric (4-Player Table: 1 TV + 4 Phones, 45m Narrative + 15m 3D Battle) | Current (`v0.6.5`) | Optimized Cold (1st Visit) | Optimized Blended (25% Cold / 75% Warm) | Optimized Warm (Returning) | Reduction (Blended) |
|---|---:|---:|---:|---:|---:|
| **TV Bandwidth / hour** | `163.62 MB` | `34.80 MB` | `16.10 MB` | `9.87 MB` | **-90.2%** |
| **Per-Phone Bandwidth / hour** | `51.16 MB` | `2.69 MB` | `1.44 MB` | `1.02 MB` | **-97.2%** |
| **Total Table Bandwidth / hour (TV + 4 Phones)** | **`368.26 MB`** | **`45.55 MB`** | **`21.84 MB`** | **`13.94 MB`** | **-94.1%** |
| **Amortized per Player / hour** | `92.06 MB` | `11.39 MB` | **`5.46 MB`** | `3.49 MB` | **-94.1%** |
| **Egress per 1,000 Table-Hours** | `359.6 GB` | `44.5 GB` | **`21.3 GB`** | `13.6 GB` | **-94.1%** |
| **DigitalOcean Egress Cost / 1,000 Table-Hours (`$0.01/GB`)** | `$3.60` | `$0.44` | **`$0.21`** | `$0.14` | **-94.1%** |
| **Capacity Within `1 TB/mo` Droplet Allowance** | `2,847 tbl-hrs` | `23,020 tbl-hrs` | **`48,006 tbl-hrs`** | `75,221 tbl-hrs` | **16.9×** |

*(With Phase 3 CDN/R2 offload for immutable static assets, Origin Droplet egress falls to `~10.5 GB / 1,000 table-hours` -> **`>95,000 table-hours / TB`**.)*

---

## 1. Reverse Proxy & HTTP Transport Audit (`deploy/demo/nginx/dungeonflux.conf`)

### 1.1 Measured Findings & Exact Line Citations

| Defect | Exact Location | Current Behavior | Impact & Concrete Fix |
|---|---|---|---|
| **Missing `upstream` keepalive pool + `Connection: close` bug** | `dungeonflux.conf:1-4`, `93-101`, `200-206`, `219-225`, `265-273` | `map $http_upgrade $connection_upgrade` sets `'' close;`, and `/sessions/` (L101) and `/gameplay` (L273) send `proxy_set_header Connection $connection_upgrade;`. Every non-WebSocket HTTP request tears down and re-handshakes a fresh loopback TCP connection to `127.0.0.1:8099` / `__GAME_PORT__`. | Define `upstream df_portal { server 127.0.0.1:8099; keepalive 32; keepalive_requests 10000; }` and `upstream df_game { server 127.0.0.1:__GAME_PORT__; keepalive 64; keepalive_requests 10000; }`. Change the map default from `'' close;` to `'' "";` (empty string enables HTTP/1.1 upstream keepalive while preserving `upgrade` on WS). |
| **Global `proxy_buffering off` on static & media routes** | `dungeonflux.conf:104`, `275` | `proxy_buffering off;` is set on the parent `location ^~ /sessions/` and `location ^~ /gameplay` blocks. Only nested `/battle/(audio\|music)/` overrides it; `/playground/media/`, `/playground/pkg/`, `/battle/pkg/`, `/battle/models/`, `/battle/levels/`, `/battle/vfx/` all run unbuffered. | Keep `proxy_buffering off;` **strictly** on WebSocket upgrade blocks (L132, L300) and long-poll `/frame` endpoints. Enable `proxy_buffering on;` (default) + `proxy_buffer_size 16k; proxy_buffers 8 64k;` on all static/media/API routes so Nginx drains Axum immediately, frees backend workers, and compresses cleanly. |
| **Gzip level 1, missing Brotli/zstd, incomplete `gzip_types`** | `dungeonflux.conf:42-54` | `gzip on` uses Nginx default `gzip_comp_level 1` (weak compression), no `gzip_proxied any`, no Brotli (`ngx_http_brotli_module`) or `zstd`, and `gzip_types` omits `model/gltf-binary` (3D `.glb` geometry buffers compress ~35–45%!). Note: `gzip_proxied` defaults to `off` — meaning **proxied responses with `Via` or certain headers may skip gzip**, and `gzip_comp_level 5` saves an additional `12–18%` on WASM & JSON vs level 1. | Add `gzip_comp_level 5; gzip_proxied any;`, add `model/gltf-binary` and `application/octet-stream` (or scope `.glb`/`.json`/`.wasm` blocks) to `gzip_types`, and enable `brotli on; brotli_static on; brotli_comp_level 5;` (Debian `libnginx-mod-http-brotli-filter` / `static`) + pre-compressed `.wasm.br` & `.wasm.gz` built at Docker image build time (`gzip_static on; brotli_static on;`). |
| **Zero caching on `/pkg/`, `/assets/splat/`, `/battle/models/`, `/battle/levels/`, `/battle/vfx/`, `/battle/pkg/`, `/app/assets/`** | `dungeonflux.conf:366-402`; `df-battle-host/src/routes.rs:1382-1386, 1414`; `models.rs:91`; `vfx.rs:193`; `df-table-host/src/playground/files/served.rs:48-69`; `df-portal/src/app_api/static_files.rs:68` | Battle WASM (`df_battlefield_bg.wasm`, `df_battle_hand_bg.wasm`), all 29 `.clip.json`, and all 16 VFX `.webp` files return **`Cache-Control: no-store`**. Level splats & `.glb` models emit **no `Cache-Control` and no `ETag`**. Playground `/pkg/` returns `no-cache` (revalidates every load). Portal `/app/assets/*` returns `no-cache` with **no `ETag`** (full re-download every reload!). | Content-hash WASM/JS/CSS/clip-pack filenames (or append `?v=<sha8>` from manifest) and serve `Cache-Control: public, max-age=31536000, immutable` on `/pkg/`, `/battle/pkg/`, `/battle/models/`, `/battle/levels/`, `/battle/vfx/`, `/assets/splat/`, and `/app/assets/`. Keep HTML entrypoints (`index.html`, `/tv`, `/play`, `/app/`) `Cache-Control: no-cache` with strong `ETag`. |
| **Signed `/playground/media/*?ml=*` uncached & cache-busted** | `df-table-host/src/media_library.rs:360`, `media_links.rs:614-635`, `df-playground/src/limits.rs:196` | Signed media URLs carry HMAC token `?ml=<sig>` valid for `MEDIA_LINK_LIFETIME_S = 900s`, yet `media_file` unconditionally sets `Cache-Control: no-cache` (forcing 304 round-trips on every redraw/tab return). Worse, when `?ml=` rotates after 15 minutes, the URL string changes, **evicting the browser cache entry and re-downloading every active portrait & scene plate in full (`200 OK`)!** | 1) On `signed_media_file` (immutable generated media like `story-*.webp`, `item-*.webp`, `cast-*.webp`, `head-*.webp`), set **`Cache-Control: private, max-age=3600, immutable`** (keep `private` so shared proxies never leak session-scoped media!). 2) Move media auth for seated clients from rotating `?ml=` query strings to the existing session-scoped `HttpOnly; SameSite=Strict` `df_seat_key` / `df_display_token` cookie (already set by `seat/routes.rs:284` and `frames.rs:267`!) or issue stable content-addressed URLs `/playground/media/<name>?v=<etag8>` backed by cookie auth so browser & Cache API hits survive the entire multi-hour session! |
| **HTTP/2 & HTTP/3 status + Rate-limit `429` resilience** | `deploy/demo/enable-tls.sh:174-205`; `dungeonflux.conf:13-19, 85, 110, 134, 257, 302` | `enable-tls.sh` already enables `http2 on; http3 on; listen 443 quic reuseport;` when Nginx has `http_v3_module`! Good: `limit_conn df_ws 32` was scoped to WS upgrades in `v0.6.5` (`ALPHA-160`). Gap: `limit_req` still returns bare `429` without `Retry-After` header, and `df_gameplay`/`df_sessions` (`120r/s burst=300`) still count immutable cached static assets that should hit CDN or browser cache. | Add `add_header Retry-After 1 always;` on `error_page 429` JSON/text response; exempt `/pkg/`, `/battle/models/`, `/battle/levels/`, `/battle/audio/`, `/battle/vfx/` from tight `df_sessions` dynamic rate-limits once served from edge/Nginx `proxy_cache` (`zone=df_static:20m max_size=2g`). **Privacy guardrail (`ALPHA-041` / BIPA):** preserve `client_body_buffer_size 2m;` strictly in RAM on `/sessions/` and `/gameplay` so raw STT voice uploads never touch disk. |

### 1.2 WASM Binary Size & Compression Audit

Measured directly on `artifacts/` and verified against `deploy/demo/Dockerfile`:

| WASM Artifact | Dev Size (`artifacts/`) | Dev Gzip-6 | Release Config (`Dockerfile`) | Est. Current Release Raw / Gzip | Optimized Release (`opt-level="z"` + `lto` + `wasm-opt -Oz` + Brotli-11) |
|---|---:|---:|---|---|---|
| `df_playground_bg.wasm` | `22.25 MB` | `3.46 MB` (`15.6%`) | Plain `--release` (`Dockerfile:37` — **NO `opt-level=z`, NO `lto`, NO `wasm-opt`!**) | `~4.50 MB` raw / `~1.60 MB` gz | **`~2.60 MB` raw / `~0.95 MB` br** (`-41%` wire!) |
| `df_battlefield_bg.wasm` | `18.05 MB` | `3.17 MB` (`17.5%`) | `--profile battle-wasm` (`lto=true, cgu=1`, `Cargo.toml:82-85` -> `2.39 MB` raw; **NO `opt-level=z`, NO `wasm-opt`!**) | `2.39 MB` raw / `~0.78 MB` gz | **`~1.65 MB` raw / `~0.55 MB` br** (`-29%` wire!) |
| `df_battle_hand_bg.wasm` | `4.32 MB` | `0.93 MB` (`21.5%`) | `--profile battle-wasm` (**served `no-store`!**) | `~0.95 MB` raw / `~0.32 MB` gz | **`~0.60 MB` raw / `~0.20 MB` br** (`-38%` wire + cached `immutable`!) |
| `account_app_bg.wasm` | — | — | `opt-level=z, lto=true, cgu=1, panic=abort` (`Dockerfile:57-60`, served `no-cache` w/o `ETag`!) | `~0.85 MB` raw / `~0.28 MB` gz | **`~0.22 MB` br** + content-hashed `immutable` |

**Actionable Docker Build Win:** Apply `[profile.wasm-release]` (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`) to `df-playground`, `df-battlefield`, and `df-battle-hand`, run `wasm-opt -Oz --enable-bulk-memory --enable-simd` in `Dockerfile`, and pre-generate `.wasm.br` (level 11) + `.wasm.gz` (level 9) alongside content-hashed filenames (`df_playground.<sha8>.wasm`) so Nginx serves zero-CPU static Brotli with `Cache-Control: public, max-age=31536000, immutable`.

---

## 2. Images, Portraits, Dice Art & Scene Plates

### 2.1 Measured On-Disk Sizes (`assets/playground/` & `scratch/alpha154-samples/`)

| Asset Category | On-Disk Count | Total Size | Median / Avg File Size | Max File Size | Current Wire Format & Cache |
|---|---:|---:|---:|---:|---|
| `assets/playground/media/story-*.png` (Scene Plates) | `483` | `1,350.42 MB` | **`2,863 KB` avg** | `3,812 KB` | Raw PNG, `no-cache`, `?ml=` rotates 15m |
| `assets/playground/media/item-*.png` (Clue / Prop Cards) | `157` | `335.48 MB` | **`2,188 KB` avg** | `~3,100 KB` | Raw PNG, `no-cache`, sent to TV + 4 phones |
| `assets/playground/media/explore-*.png` (World Looks) | `103` | `320.22 MB` | **`3,184 KB` avg** | `3,864 KB` | Raw PNG, `no-cache` |
| `assets/playground/media/portrait-*.png` / `head-*.png` / `ref-*.png` | `30` | `65.49 MB` | **`1,932–2,519 KB` avg** | `2,915 KB` | Raw PNG (`head-4.png` = `2,915 KB`!) sent to TV + 4 phones! |
| `assets/playground/media/*.webp` (existing WebP samples) | `26` | `1.99 MB` | **`38.3 KB` med** | `341.5 KB` | **73× smaller** than PNG median! |
| `assets/playground/dice/*.png` (`tray.png` + 6 die PNGs) | `7` | **`4.08 MB`** | `tray.png` = **`2,267 KB`**; dice = `257–376 KB` | `2,267 KB` | Raw PNG, `Cache-Control: max-age=600` (`files.rs:68` — expires 6×/hr!) |

### 2.2 Empirical WebP & Responsive Thumbnail Benchmarks (Measured on Repo Samples)

| Real Repo Sample | Dimensions | Original PNG | WebP (Orig, q82) | WebP (`1280px`, q80) | WebP (`256px` Phone Thumb, q80) |
|---|---|---:|---:|---:|---:|
| `scratch/alpha154-samples/head-4.png` | `1254×1254` | `2,915 KB` | `277 KB` (**-90.5%**) | `257 KB` (-91.2%) | **`14.0 KB` (-99.5%!)** |
| `scratch/alpha154-samples/ref-4.png` | `1672×941` | `2,832 KB` | `270 KB` (**-90.5%**) | `163 KB` (-94.3%) | **`9.5 KB` (-99.7%!)** |
| `scratch/alpha154-samples/ref-3.png` | `1672×941` | `2,347 KB` | `145 KB` (**-93.8%**) | `89 KB` (-96.2%) | **`6.5 KB` (-99.7%!)** |
| `assets/playground/media/explore-12032332-01-w02-look-16.png` | `1672×941` | `3,864 KB` | `482 KB` (**-87.5%**) | `292 KB` (-92.4%) | **`11.7 KB` (-99.7%!)** |
| `assets/playground/media/explore-12032332-01-w02-look-3.png` | `1672×941` | `2,793 KB` | `246 KB` (**-91.2%**) | `156 KB` (-94.4%) | **`10.2 KB` (-99.6%!)** |

### 2.3 Delivery Architecture (Zero New Dependencies — Reuse `df-imagery::raster`)

Per `AGENTS.md`, **do not add a parallel image encoder**: `crates/df-imagery/Cargo.toml` already pins `image = "=0.25.10"` (`png`, `jpeg`, `webp`) **and** statically linked `libwebp-sys2 = "0.2.0"` (`crates/df-imagery/src/raster/webp_lossy.rs`, `encode_lossy_rgb` / `encode_lossy_rgba` at method 4, bounded memory!).

1. **Canonical `.webp` storage for display-only media (`df-table-host/src/imagegen/service.rs:905`, `look/studio.rs:2027`, `narrative/scene_plate.rs`):**
   - **Scene plates (`story-*.webp`), beat panels, and clue props (`item-*.webp`):** Encode directly to lossy WebP (`q=82`) via `df-imagery`'s `libwebp` path at ingest time before `store_bytes`. Keeps 100% crisp 1080p/1536px TV quality at `~250–350 KB` instead of `2.86 MB` (**-89% disk + wire**).
   - **AI edit references (`ref-*.png`, `cast-*.png`, source hero sheets):** Keep canonical PNG on disk strictly for server-side AI image-to-image / Cast Contact Sheet compositing (`cast_sheet.rs` never sends `cast-*.png` to browsers!), and generate sibling delivery variants automatically on write:
     - `head-<id>.webp` (`512×512` WebP q82, `~35 KB`, for TV hero cards / intro),
     - `head-<id>.thumb.webp` (`256×256` WebP q80, **`~14 KB`**, for phone party bar, NPC "Who is here", and Battle Hand cards),
     - `item-<id>.thumb.webp` (`512px` WebP q80, **`~35–45 KB`**, for clue board cards; full `1024px` WebP loaded only on fullscreen inspect).
2. **On-the-fly `Accept: image/webp` + `?w=256|512|1280` variant cache in `media_library.rs`:**
   - For legacy `.png` files already on disk (or fallback callers), add an allow-listed width tier parameter (`enum MediaVariant { Original, Thumb256, Card512, Stage1280 }`) in `media_library.rs::media_file` backed by a disk/LRU derivative cache (`media/.variants/<sha8>-<tier>.webp`). Never allow arbitrary dimensions (prevents resize DoS!).
   - Emit `Vary: Accept` if negotiating format on the same path, or better yet, emit explicit `.webp` / `?v=<tier>` URLs so CDN/browser caches remain simple and key-collision free.
3. **Convert `assets/playground/dice/*.png` (`4.08 MB`) to lossless/high-q RGBA WebP (`~350 KB`, -91%)** and raise `DICE_CACHE_CONTROL` (`files.rs:68`) from `max-age=600` to `public, max-age=31536000, immutable` with content-hashed filenames in `release_assets.json`.
4. **Synergy with `planning/collage-vs-full-frame-research.md` (Option 4 "Living Storyboard"):**
   - Today's full-frame pipeline sends `~15` full `1536×1024` PNGs/45 min (`42.9 MB` TV alone).
   - Under Option 4 Living Storyboard + WebP: **4 cached Room Anchors** (`1536×1024` WebP q82 = `4 × 270 KB = 1.08 MB`) + **15 fast Beat Panels** (`1024×768` WebP q80 = `15 × 120 KB = 1.80 MB`) = **`2.88 MB` total narrative TV art for 45 minutes** (**-93.3% vs `42.9 MB`**, while also cutting AI image spend by **-82%**!).

---

## 3. 3D Models, Animation Clips, Gaussian Splats & Battle Audio

### 3.1 Measured On-Disk Sizes & Load Behavior (`assets/battle/`, `df-battle-host`, `df-battlefield`)

| Battle Asset Class | Measured Size | Current Fetch Pattern & Headers | Root Cause of Waste |
|---|---:|---|---|
| **6 Rigged Hero `.glb` Models** (`bram`, `kaelen`, `lyra`, `maren`, `vex`, `wren`) | **`35.13 MB`** (`5.43–6.83 MB` each; `41.07 MB` across all 26 `.glb`s) | Lazy per-combatant (`model_stage.rs:1620`), `GET /battle/models/<id>/<id>-rigged.glb`, **no `Cache-Control`, no `ETag`, no gzip** (`routes.rs:1380`). | **51.6% (`21.18 MB`) is `2048×2048` embedded PNG/JPEG textures** (`wren-rigged.glb`: `2,144 KB` PNG + `1,085 KB` JPG + `773 KB` JPG = `3.91 MB`) — **yet `model_stage.rs:65, 1675` immediately downscales EVERY texture to `1024×1024` on the client!** |
| **29 Standard Animation Clips** (`assets/battle/models/clips/*.clip.json`) | **`2.99 MB`** raw (`3,057,242 B`), `1.17 MB` gzip-6 | **`model_stage.rs:1604-1610` fetches all 29 SERIALLY in a `for ... .await` loop!** Served with **`Cache-Control: no-store`** (`models.rs:91`). | `29` sequential RTTs (`~1.5s` stall on 50ms link) + `1.17 MB` re-downloaded on every single battle start/reload! |
| **Gaussian Splat Levels** (`/battle/levels/{level}/{*file}`, `SingleSog` / `StreamedSog` WebP streams) | `~14–22 MB` per room (`splat.rs:153-244`, `MAXIMUM_CHUNKS_IN_FLIGHT = 4`) | `routes.rs:1431-1441` calls `send_file_within(..., false)` -> **no `Cache-Control`, no `ETag`, full-file `std::fs::read`**. | Re-downloads entire room splat on page refresh or second encounter in same location; zero persistent browser caching. |
| **Battle Audio Library** (`assets/battle/audio/manifest.json`) | **`3.24 MB`** (`110` unique files: `69` battle = `2.82 MB` + `41` UI = `0.41 MB`) | `audio_mixer.rs:463-479` (`preload_manifest`) enqueues **ALL `110` files** upfront (capped at 4 concurrent via `audio_loader.rs:14`). | Downloads ambience beds for **all 3 scenes** (`church` `860 KB` + `barn` `908 KB`) even though only 1 scene is active, plus ~80 monster/spell SFX never triggered in that encounter! |
| **Battle Music (`assets/music/*.mp3`) & Finisher Clips (`.mp4`)** | `assets/music`: `32` files = `12.16 MB` (`894 KB` max track); Finisher `.mp4`: `185 KB–2 MB` | `tempo.rs:787`, `narration.rs:1159`, `finisher/routes.rs:62` use `send_file_within` -> **no `Accept-Ranges: bytes`, no `206 Partial Content`, no `ETag`**. | Cannot stream/seek audio or `<video>` finisher clips; Safari/iOS requires `Range` support for reliable `<video>` playback. |
| **Battle VFX Sprites (`assets/battle/vfx/`)** | `17` files = `378.8 KB` (`16` `.webp` + `manifest.json`) | `vfx.rs:193` passes `fresh = true` -> **`Cache-Control: no-store`** on every sprite! | Re-downloads all 16 immutable VFX sprites on every battle. |

### 3.2 Concrete Optimization Plan for 3D & Audio Assets

1. **Offline/Build-Time `.glb` Texture Optimization (`1024px` WebP + Meshopt/Quantization):**
   - Because `crates/df-battlefield/src/model_stage.rs:1653-1657` already decodes `PictureKind::Webp => "image/webp"` via `createImageBitmap` and caps GPU textures at `MOST_TEXTURE_PX = 1024`, converting embedded GLB textures (`KHR_texture_basisu` or standard `EXT_texture_webp`, already supported by `df-rig`!) from `2048px` PNG/JPEG → `1024px` WebP q82 cuts **zero visible quality** while slashing textures by **-93.8%** (`wren-rigged.glb`: `6.83 MB` → **`3.16 MB`**).
   - Enable `gzip`/`brotli` for `model/gltf-binary` in Nginx (compresses raw float32 vertex/skinning buffers `~2.7 MB` → `~1.6 MB`), bringing each rigged hero `.glb` down to **`~1.8 MB` on the wire (-70%)**—and apply the same pipeline to custom Meshy `.glb` uploads (`df-battle-host/src/custom_model.rs`).
   - Phase 2 follow-up: `gltfpack -cc` (`EXT_meshopt_compression` + 16-bit vertex quantization) cuts geometry buffers another `~50%` (`~1.0–1.2 MB` per hero!).
2. **Bundled, Versioned Animation Clip Pack (`clips.pack.json` or binary `.clips.bin`):**
   - Replace the 29 serial `.clip.json` fetches (`model_stage.rs:1604-1610`) with **1 single bundled endpoint** `/battle/models/clips-pack.<sha8>.json` (or parallel `join_all` fallback), pre-compressed with Brotli (`2.99 MB` raw → **`~0.65 MB` br**, **-78% bytes**, **29 RTTs → 1 RTT**), served with `Cache-Control: public, max-age=31536000, immutable`.
   - Fix `models.rs:91` so only `manifest.json` uses `no-cache` + `ETag`, while `.glb` and clip packs use `public, max-age=31536000, immutable` (keyed by content hash in `manifest.json`).
3. **Tiered / Lazy Battle Audio Preloading (`df-battlefield/src/audio_mixer.rs:463-479`):**
   - **Tier 0 (Immediate on battle load, `~0.95 MB`, ~18 files):** Active scene's ambience set ONLY (`battle.scene.ambience`, skipping unused `church`/`barn` beds -> saves `~900 KB` immediately!), dice rolls (`roll`, `critical`, `fumble`), footsteps, basic UI cues, and active combatant weapon/spell families derived from `battle.combatants`.
   - **Tier 1 (Idle background / On-Demand, `~2.3 MB`):** Remaining 80+ rare monster/spell SFX loaded strictly on-demand via existing `AudioFetchQueue::request_now` (`audio_loader.rs:108`) or lazily when a spell/attack enters the combatant action palette.
4. **Browser Persistent Asset Cache (`Cache API` / `IndexedDB` in Rust WASM via `web-sys`):**
   - Wrap `df-battlefield/src/fetch.rs` (`bytes()` for `/battle/models/*`, `/battle/levels/*`, `/battle/audio/*`, `/battle/vfx/*`) in a lightweight `window.caches()` (`CacheStorage`, cache name `"df-assets-v1"`) lookup keyed by content-hashed URL (with LRU eviction at `150 MB` quota).
   - Result: **0 bytes downloaded on returning visits or across rolling container deploys** for unchanged splats (`18 MB`), rigged hero GLBs (`7.2 MB`), clip packs, and battle audio!
5. **Streamed `Range` + `ETag` + `Cache-Control` File Helper in `df-battle-host`:**
   - Replace `send_file_within`'s full-file `std::fs::read` (`routes.rs:1368-1393`) with a shared streaming helper (mirroring `df-table-host/src/media_library.rs:219-402`) that emits `Accept-Ranges: bytes`, handles `206 Partial Content`, computes `ETag` (`"<len>-<mtime>"`), answers `304 Not Modified`, and applies explicit `CachePolicy` (`Immutable` for hashed/static models/splats/audio/VFX, `Revalidate` for manifests).

---

## 4. Real-Time gRPC-over-WS Streams & REST Polling Audit

### 4.1 Complete Inventory of Live Streams & Polling Loops

| Stream / Endpoint | Code Location | Current Payload & Frequency | Measured Defect / Waste |
|---|---|---|---|
| **`WatchBattle` (gRPC-WS)** | `df-battle-host/src/grpc.rs:140-292`, `df-battlefield/src/app.rs:1185-1218` | **`34.7 KB` uncompressed JSON** per push (`alpha-playtest-log.md:859`); pushed on every host-wide `state_version` bump (`routes.rs:132`). | 1) `ALPHA-161` idle spin pushed `32× 34.7 KB = 1.11 MB` of identical snapshots while waiting on one hero. 2) Even after `ALPHA-161`, every push resends static **`grid.heights`** + **`grid.walls`** (`wire.rs:394-396`), static **`scene`** (`wire.rs:970`), static combatant metadata/visual URLs, and **all 64 historical `feed` lines** (`view.rs:97`, `FEED_LINES`)! 3) Host-wide `state_version` wakes Level A watchers when Level B ticks! |
| **`GET /battle/timeline/{level}` (REST Poll)** | `df-battlefield/src/app.rs:570`, `timeline.rs:198, 391-396` | **`500ms` (`2 req/sec`) unconditional `set_interval`**, NO `ETag`, grows linearly (`steps: Vec<TimelineStep>`). | **Runs in production even when `?dev=1` is OFF!** Fires **`1,800` requests / 15-min battle** (`~21.6 MB` raw / `~4.5 MB` gzip) for a hidden dev scrubber bar! |
| **`GET /battle/finisher/{level}` (REST Poll)** | `df-battlefield/src/app.rs:571`, `finisher_play.rs:187-192` | **`1,000ms` (`1 req/sec`)** unconditional REST poll (`900` reqs / 15-min battle). | Redundant polling channel—finisher clip availability should be a 1-field `finisher: Option<FinisherClipView>` inside `WatchBattle`! |
| **`WatchHand` (gRPC-WS)** | `df-battle-host/src/grpc.rs:294-488`, `df-battle-hand/src/app.rs:160-216` | `~8–12 KB` uncompressed JSON per push across 4 phones. | No server-side byte deduplication in `grpc.rs:448-475` (unlike `WatchSeat` which checks `seat_view_json == last_bytes` at `df-table-host/src/grpc.rs:394`!), so `WatchHand` pushes identical JSON to all 4 phones on every unrelated tick, forcing each phone to discard duplicates client-side (`df-battle-hand/src/app.rs:189`). |
| **`GET /play/seat/view` & `/play/seat/pages` (REST Poll)** | `df-playground/src/app/seat.rs:2008-2105`, `pages.rs:647`, `limits.rs:220` | **`2,000ms` (`SEAT_POLL_MS`) unconditional loop** on all 4 phones **even when `watch_seat_grpc()` is live!** | `1,350` redundant `/play/seat/view` + `1,350` `/play/seat/pages` polls per phone per 45 min (`10,800` requests / table-hr!). Worse, `pages` (character sheet/inventory) is NOT on gRPC push yet, so it polls every 2s even when unchanged! |
| **Duplicate WebSocket Connections per Phone** | `df-playground/src/app/frames.rs:288` + `seat.rs:2054` | Each phone opens **2 separate WS + HTTP/2 tunnels** to `/playground/grpc` (`WatchFrame` on tunnel #1, `WatchSeat` on tunnel #2). | Doubles TLS/WS handshake overhead, doubles server `KEEP_ALIVE` pings (`native.rs:38-42`), and consumes `2/4` of `MAX_GRPC_TUNNELS_PER_PRINCIPAL = 4` (`df-table-host/src/grpc.rs:51`) per single tab! |
| **`WatchFrame` (gRPC-WS)** | `df-table-host/src/grpc.rs:238-343`, `df-playground/src/app/frames.rs:281-312` | `~15–25 KB` uncompressed JSON pushed on every `announce_change()`. | 1) No wire compression (`permessage-deflate` or Tonic zstd/gzip). 2) No `last_bytes` dedup for `FrameAudience::Player` (phones receive full `WatchFrame` pushes when TV-only backdrop/camera/SAM3 anchors change!). 3) Re-injects the entire semicolon-separated `media_links` string (`media_links.rs:542`) on every single frame! |
| **Table-Host → Battle-Host Internal Poll (`ALPHA-167`)** | `df-table-host/src/battle_session.rs` (`alpha-playtest-log.md:900`) | Polls `GET /battle/state` every `500ms` (`242` calls = 40% of battle logs). | Replace with `BattleHost::subscribe_state_version()` (in-process) or `WatchBattle` stream + `If-None-Match` ETag. |

### 4.2 Concrete Real-Time Wire Optimizations

1. **Kill Redundant Polling Immediately (Zero Protocol Breakage):**
   - **Gate `timeline::start_bar` strictly on `dev_panels`** (`df-battlefield/src/app.rs:570`: `if dev_panels { crate::timeline::start_bar(...)?; }`) and add `ETag` / `304` to `/battle/timeline/{level}`. Eliminates `1,800` wasted requests/battle overnight.
   - **Fold `FinisherList` into `BattleView`** and remove the `1,000ms` `finisher_play.rs` poll (`900` reqs/battle eliminated).
   - **Suppress `PLAY_SEAT_VIEW` REST polling in `seat.rs:2008-2105` while `watch_seat_grpc()` is healthy:** Track an `Rc<Cell<bool>>` (`ws_seat_connected`). While connected, `run()` pauses `PLAY_SEAT_VIEW` polling and only fetches `PLAY_SEAT_PAGES` when `SeatView` reports a bumped `pages_revision: u64` (or on `visibilitychange` wake). Eliminates **`>95%` of phone REST polling** (`10,800` → `<200` reqs / table-hr).
   - **Pause / throttle backgrounded tabs via `visibilitychange`:** In `df-playground/src/app/events.rs:59-70`, when `document.hidden() == true`, throttle heartbeat/poll intervals from `1s–2s` to `30s` (or pause REST polls entirely while hidden); on visible, fire immediate `frames::wake()` resync.
2. **Multiplex `WatchFrame` + `WatchSeat` Over One Shared `BrowserConnection`:**
   - `df-rpc-bridge` already runs full HTTP/2 (`h2`) with `CONCURRENT_STREAMS` multiplexing inside a single WebSocket! Share one `Rc<RefCell<Option<SharedPlaygroundChannel>>>` between `frames.rs` and `seat.rs` so each phone holds **1 WebSocket tunnel instead of 2** (halves server tunnel permits, doubles headroom under `MAX_GRPC_TUNNELS_PER_PRINCIPAL = 4` & `limit_conn df_ws 32`).
3. **Server-Side Stream Deduplication & Level-Scoped Notifications:**
   - **Per-level `watch::Sender<u64>`** in `BattleHost` (instead of one global `state_version` at `routes.rs:132`) so multi-table/multi-level hosts never wake idle battles.
   - **Deduplicate `WatchHand` (`df-battle-host/src/grpc.rs:448`) & `WatchFrame(Player)` (`df-table-host/src/grpc.rs:321`)** by comparing serialized bytes (`last_bytes`) before emitting—matching `WatchSeat`'s existing pattern (`grpc.rs:394`).
4. **Split Static vs Dynamic State + Incremental Delta Frames (`BattleView` & `Frame`):**
   - **Move `grid.heights` and `grid.walls` into `LevelEntry` (or `GET /battle/static/{level}`)** right alongside `drape_cm` (which was already moved to `LevelEntry::drape_cm` in `wire.rs:274`!), and send `scene` once on connect/fingerprint change. That alone removes **`~60–70%` of `BattleView`'s `34.7 KB` static terrain/scene bloat**!
   - **Incremental `feed` & `after_seq` (`BattleDeltaEvent`):** Add `since_version: u64` and `after_feed_seq: u64` to `WatchBattleRequest` (`df-protocol`). After the initial snapshot, send only **new `feed` lines (`seq > last_seq`)**, changed `combatants` (HP/pos/conditions, omitting static `visual` URLs unless changed), `turn_order` delta, `dice_rolls`, and `narration`. Reduces steady-state `WatchBattle` pushes from **`34.7 KB` → `~1.2–2.0 KB` raw (`~0.5–0.8 KB` compressed — a 98% reduction!)**.
5. **Enable Stream Compression (`tonic` gzip/zstd + WS `permessage-deflate`):**
   - Enable Tonic's built-in `CompressionEncoding::Gzip` (or `Zstd` via `flate2`/`zstd` already available on native + pure-Rust `flate2`/`ruzstd` in WASM) on `PlaygroundService` and `BattleService` (thresholds: compress messages `> 512 B`). JSON snapshots compress **4.5×–6×** (`34.7 KB` → `~5.8 KB`; `18 KB` `WatchFrame` → `~3.2 KB`).
   - Optionally enable WebSocket `permessage-deflate` at the Axum/Tungstenite edge for cross-message sliding-window dictionary compression (compounding repeated JSON keys/UUIDs across consecutive frames to **8×–12× compression**!).

---

## 5. Connection Resilience (Flaky 5G/Wi-Fi, Carrier NAT Drops & Rolling Deploys)

### 5.1 Current Resilience Matrix Across Clients

| Resilience Capability | `df-playground` (TV & Phone) | `df-battlefield` (TV 3D) | `df-battle-hand` (Phone 3D) | `df-rpc-bridge` (WS Tunnel) |
|---|---|---|---|---|
| **Server WS Ping / Keepalive** | Uses `df-rpc-bridge` | Uses `df-rpc-bridge` | Uses `df-rpc-bridge` | **GOOD:** Ping every `15s`, idle drop `45s`, write timeout `15s` (`native.rs:36-42`) — well under typical 30–60s Carrier NAT / Cloudflare timeouts! |
| **Client Dead-Socket Detection** | `FRAME_REQUEST_TIMEOUT_MS = 30s` on HTTP fallback; **no client-side WS silence watchdog** | **NONE** (waits until browser OS TCP timeout, up to 2–15 min on silent NAT blackhole!) | **NONE** (same silent-blackhole hang!) | Server pings every `15s`, but JS `WebSocket` API does not expose Pong frames to WASM—if downlink dies silently, client `stream.message().await` can hang until OS keepalive fires! |
| **Exponential Backoff + Jitter** | Exponential `1s → 10s` (`backoff.rs:11-16`), **ZERO jitter**; `watch_seat_grpc()` uses fixed `1,000ms` (`seat.rs:2085`) | **FIXED `1,500ms`** (`app.rs:149`), zero backoff, zero jitter | **FIXED `1,500ms`** (`app.rs:32`), zero backoff, zero jitter | `CONNECTION_TIMEOUT_MS = 5,000ms` (`browser.rs:201`) |
| **`online` & `visibilitychange` Fast Reconnect** | **GOOD** (`events.rs:59-70` calls `frames::wake()`, interrupting backoff within `250ms` `WAKE_CHECK_MS`) — **but does NOT force-abort a hung WS socket!** | **MISSING** (`wake_lock.rs:157` only reacquires screen wake lock) | **MISSING** (zero event listeners!) | No explicit `reconnect` hook on `BrowserConnection` |
| **Resumable `after_seq` / `revision` Sync** | HTTP fallback sends `?after=<frame>&boot=<id>` (`frames.rs:316`), **but `WatchFrame` & `WatchSeat` gRPC always resend full state** | **MISSING** (`WatchBattleRequest { level }` has no `last_version`/`after_seq`) | **MISSING** (`WatchHandRequest { level, actor_id }` has no `last_version`) | — |
| **Idempotent Action Retry Outbox** | **GOOD** (`seat.rs:1771-1830`: `said` idempotency key + `unsettled` outbox retries on lost link/502/timeout until settled!) | Dev actions only | **MISSING** (`app.rs:449-463`: `act()`, `roll()`, `claim()` drop on 2s blip/502 with error toast; no `client_request_id`!) | — |
| **Rolling Deploy / `503` Graceful Handling** | `apply_controls` detects `boot_id` change (`frames.rs:76-83`), marks stale links, and resyncs; Nginx `@session_waiting` returns `503` + `Retry-After: 3` (`dungeonflux.conf:159-169`). | `fetch::json` fails to connection banner, waits `1.5s`, retries | `refresh` shows `"Lost the battle host. Trying again."` | Clean EOF on server shutdown |

### 5.2 Concrete Connection Resilience Upgrades

1. **Shared `df-rpc-bridge` Client-Side Liveness Watchdog & Application Heartbeat:**
   - Because browser `WebSocket` hides protocol-level `Ping`/`Pong` from WASM, add a lightweight server-emitted `Heartbeat` frame (or HTTP/2 `PING` frame every `20s` via `h2::PingPong` in `df-rpc-bridge/src/native.rs` and `browser.rs`!).
   - If the browser sees **no inbound HTTP/2 frame or PING ACK for `35s`**, `BrowserConnection` proactively tears down the zombie WebSocket and signals EOF so clients reconnect immediately instead of hanging on a silent mobile NAT drop!
2. **Unified Jittered Exponential Backoff + `online`/`visibilitychange` Instant Reconnect Across ALL 3 WASM Clients:**
   - Replace fixed `1,500ms` loops (`df-battlefield/src/app.rs:149`, `df-battle-hand/src/app.rs:32`) and fixed `1,000ms` (`seat.rs:2085`) with **Full-Jitter Exponential Backoff**: `delay = rand(0..min(15_000ms, 500ms * 2^attempt))` using `js_sys::Math::random()`. Prevents thundering-herd reconnect spikes when a container restarts with 50 active tables (`250` devices).
   - Wire `window.addEventListener("online")` + `document.addEventListener("visibilitychange")` into `df-battlefield`, `df-battle-hand`, AND `df-playground`'s WebSocket loops: when a phone unlocks or switches Wi-Fi→5G, cancel any sleep timer, probe the active `BrowserConnection` (via HTTP/2 `PING` with `2s` deadline), and immediately reconnect if dead!
3. **Idempotent `client_request_id` Outbox for `df-battle-hand` (`act`, `roll`, `claim`, `release`, `next_wave`):**
   - Port `df-playground`'s proven `said`-id retry pattern (`seat.rs:1771-1830`) to `df-battle-hand`:
     - Add optional `client_request_id: Option<String>` (UUID/monotonic per-client id) to `ActRequest`, `RollRequest`, and `HeroRequest` (`df-battle-hand/src/wire.rs`).
     - In `df-battle-host/src/hand/routes.rs`, keep a bounded per-arena ring buffer (`128` entries) mapping `(hero, client_request_id) -> HandReply` so a retried `POST /battle/hand/{level}/act` or `/roll` after a 2-second dropout or rolling deploy **returns the exact cached `HandReply` without ever double-attacking or double-rolling!**
     - In `df-battle-hand/src/app.rs`, retry transient failures (`FetchError::Unreachable`, HTTP `408`/`429`/`502`/`503`/`504`) up to 5 times with jittered backoff (`300ms, 700ms, 1.5s, 3s, 5s`) while displaying a subtle `"Reconnecting — holding your move…"` indicator instead of dropping the tap!
4. **Resumable Stream Cursors (`known_version` / `after_seq`) & Rolling-Deploy Grace:**
   - Add `known_version: u64` and `after_feed_seq: u64` to `WatchFrameRequest`, `WatchSeatRequest`, `WatchBattleRequest`, and `WatchHandRequest`. On reconnect after a 2s Wi-Fi blip, if `server_version == known_version`, the server emits **0 bytes** (no redundant `34.7 KB` re-download!); if `after_feed_seq` is within the 64-event ring buffer, it sends only the missed delta!
   - During rolling container deploys (`deploy.sh`), send a clean WebSocket `Close(1012 Service Restart)` frame before container shutdown so clients know to expect a `2–4s` reconnect with jitter rather than flashing a scary error banner.

### 5.3 Edge / CDN & Droplet Egress Strategy

- **Origin Constraint:** DigitalOcean Droplets include `1–4 TB/mo` pooled transfer (small Droplet = **`1 TB/mo`**) with **`$0.01/GB`** overage (`$10 / TB`). At current `368.3 MB / table-hr`, just **`2,847 table-hours/month`** (~95 table-hours/day) exhausts a `1 TB` Droplet!
- **Recommended Zero-Egress-Fee Tiered Offload (Phase 3):**
  1. **Cloudflare Free/Pro DNS Proxy (or DO Spaces + CDN / Cloudflare R2):**
     - **Static immutable assets (`assets.dungeonflux.com` on Cloudflare R2 = `$0.00/GB` egress!):** Offload all versioned WASM packages (`/pkg/*`, `/battle/pkg/*`, `/app/assets/*`), Gaussian splat SOG bundles (`/battle/levels/*`), rigged starter `.glb` models, bundled clip packs, battle SFX/music, VFX sprites, and dice art.
     - **Benefit:** Cuts Origin Droplet egress by **another ~50–65% on cold sessions** (`44.5 GB` → **`~10.5 GB / 1,000 table-hours`**) and delivers WASM + 18 MB splats from `<20ms` edge PoPs globally!
     - **Important Cloudflare WebSocket / Caching Rules:** Ensure `wss://dungeonflux.com` passes through with HTTP/3 + WebSockets enabled (Cloudflare's 100s idle WS timeout is safely cleared by `df-rpc-bridge`'s `15s` Ping!). Keep session-scoped `/playground/media/` `Cache-Control: private, max-age=3600, immutable` so Cloudflare NEVER caches private player/campaign images in shared edge cache.

---

## 6. Quantified Bandwidth & Egress Cost Model

### 6.1 Workload Definition (Apples-to-Apples)
- **Table:** **1 Shared TV + 4 Player Phones** (`5` devices total).
- **Session Hour (`60 min`):** **45 min Narrative Roleplay** (4 locations, 15 visual beats, 7 hero/NPC portraits, 4 clue illustrations, 68 TTS lines, 3 music tracks) + **15 min 3D Tactical Battle** (1 SOG splat room, 4 rigged 3D heroes, 180 active combat state ticks, 10 DM narration clips, 2 combat music tracks).
- **Blended Optimization Case:** Assumes `25%` Cold First-Visit sessions (empty browser cache) + `75%` Warm Returning sessions (WASM, dice, splats, starter GLBs, clips, and core SFX served from immutable HTTP / `Cache API` storage).

### 6.2 Current (`v0.6.5`) vs. Optimized Breakdown (MB per Table-Hour)

| Traffic Category | Current TV (`MB`) | Current 4 Phones (`MB`) | **Current Table Total** | Optimized Cold (`MB`) | Optimized Warm (`MB`) | **Optimized Blended (`MB`)** | Savings (Blended) |
|---|---:|---:|---:|---:|---:|---:|---:|
| **1. WASM, CSS & Dice Art Bootstrap** | `10.62` | `40.66` | **`51.29 MB`** | `8.43` | `0.55` | **`2.52 MB`** | **-95.1%** |
| **2. Narrative Images (Plates, Portraits, Clues)** | `75.29` | `129.54` | **`204.82 MB`** | `4.31` | `4.31` | **`4.31 MB`** | **-97.9%** |
| **3. Narrative Audio (TTS + Music + UI)** | `5.73` | `1.60` | **`7.33 MB`** | `4.80` | `4.80` | **`4.80 MB`** | **-34.5%** |
| **4. Narrative Real-Time (`WatchFrame`/`WatchSeat` + REST)** | `2.46` | `23.44` | **`25.90 MB`** | `1.53` | `1.53` | **`1.53 MB`** | **-94.1%** |
| **5. 3D Battle Assets (GLBs, Clips, Splat, Audio, VFX)** | `48.97` | `1.40` | **`50.37 MB`** | `26.03` | `2.30` | **`8.23 MB`** | **-83.7%** |
| **6. 3D Battle Real-Time (`WatchBattle`/`WatchHand` + Polls)** | `20.55` | `8.00` | **`28.55 MB`** | `0.45` | `0.45` | **`0.45 MB`** | **-98.4%** |
| **TOTAL (1 Table-Hour = TV + 4 Phones)** | **`163.62 MB`** | **`204.64 MB`** | **`368.26 MB`** | **`45.55 MB`** | **`13.94 MB`** | **`21.84 MB`** | **-94.1%** |
| **Per-Phone Mobile Data / Hour** | — | **`51.16 MB`** | — | `2.69 MB` | `1.02 MB` | **`1.44 MB`** | **-97.2%** |
| **Amortized per Player / Hour (`Table / 4`)** | — | — | **`92.06 MB`** | `11.39 MB` | `3.49 MB` | **`5.46 MB`** | **-94.1%** |

### 6.3 Scale & Egress Cost Projection (Per 1,000 Table-Hours)

| Scenario | MB / Table-Hr | GB / 1,000 Table-Hrs | DO Droplet Egress (`$0.01/GB`) | Table-Hours Fit in `1 TB` Allowance |
|---|---:|---:|---:|---:|
| **Current Baseline (`v0.6.5`)** | `368.26 MB` | `359.6 GB` | `$3.60` | `2,847 table-hours` |
| **After Phase 1 Only (Quick Wins — ~1 day)** | `~74.0 MB` | `~72.3 GB` | `$0.72` | `~14,160 table-hours` (**5.0×**) |
| **After Phase 2 (Deltas, GLB WebP, Cache API, Resilience)** | `21.84 MB` | `21.3 GB` | `$0.21` | `48,006 table-hours` (**16.9×**) |
| **After Phase 3 (R2/CDN Static Offload + HTTP/3 + Meshopt)** | `~10.7 MB` origin | `~10.5 GB` origin | **`$0.10` origin** (`$0` R2 egress) | **`~97,500 table-hours`** (**34.2×**) |

---

## 7. Phased Execution Plan & Verification Gates

### Phase 1 — Quick Wins (~80% Bandwidth Savings in ~1 Engineering Day)

Highest ROI, lowest risk, zero protocol breaking changes:

| # | Work Item | Exact Files / Routes | Verification Benchmark |
|---|---|---|---|
| **1.1** | **WebP Delivery + `256px`/`512px` Thumbnails** using existing `df-imagery::raster::webp_lossy` (`libwebp-sys2`) | `crates/df-table-host/src/media_library.rs`, `imagegen/service.rs`, `look/studio.rs`, `narrative/scene_plate.rs` | `head-*.png` (`2.9 MB`) serves as `~14 KB` (`256px` WebP) on phones; scene plates (`2.86 MB`) serve as `<350 KB` WebP on TV; PNG retained only for internal AI edit refs. |
| **1.2** | **Fix `Cache-Control`, `ETag`, `Range`, & `proxy_buffering`** across Nginx, `df-battle-host`, `df-table-host`, & `df-portal` | `deploy/demo/nginx/dungeonflux.conf`, `crates/df-battle-host/src/{routes.rs, models.rs, vfx.rs}`, `crates/df-table-host/src/{media_library.rs, media_links.rs, playground/files.rs}`, `crates/df-portal/src/app_api/static_files.rs` | Zero `no-store` on `/battle/pkg/*`, `/battle/models/*`, `/battle/vfx/*`; `private, max-age=3600, immutable` on signed media; `upstream keepalive` active (`Connection: ""`); `gzip_comp_level 5` + `model/gltf-binary` enabled; `Accept-Ranges: bytes` (`206`) on battle music & finisher `.mp4`. |
| **1.3** | **Eliminate Redundant Prod REST Polls** | `crates/df-battlefield/src/app.rs:570` (gate `timeline::start_bar` on `dev_panels`), `crates/df-playground/src/app/seat.rs:2008-2105` (pause `PLAY_SEAT_VIEW` poll while `watch_seat_grpc()` is connected), `events.rs` (throttle polls when `document.hidden()`) | `0` `/battle/timeline/*` requests in non-dev play; `>95%` drop in `/play/seat/view` HTTP requests during active WS play. |
| **1.4** | **Convert `assets/playground/dice/*.png` (`4.08 MB`) → WebP (`~350 KB`)** + `immutable` cache | `assets/playground/dice/*`, `crates/df-table-host/src/playground/files.rs:68` | Dice package drops from `4.08 MB` to `<400 KB`; zero 10-minute cache expirations. |
| **1.5** | **Fix `df-battle` `WatchHand` Server-Side Dedup + `ALPHA-161` Idle Tick Suppression** | `crates/df-battle-host/src/{grpc.rs:448, arena.rs}` | `0` duplicate `WatchHand` / `WatchBattle` frames pushed during waiting turns. |

### Phase 2 — Delta Streams, GLB/Clip/Audio Compression & Mobile Resilience (~2–3 Days)

| # | Work Item | Exact Files / Routes | Verification Benchmark |
|---|---|---|---|
| **2.1** | **GLB `1024px` WebP Texture Re-pack + Bundled Animation Clip Pack** | `assets/battle/models/*/*.glb`, `crates/df-battle-host/src/{models.rs, custom_model.rs}`, `crates/df-battlefield/src/model_stage.rs:1594-1616` | Hero `.glb` wire size drops `6.0 MB` → **`~1.8 MB` gzipped (-70%)**; 29 serial `.clip.json` requests (`2.99 MB`, 29 RTTs) collapse into **1 immutable bundled fetch (`~0.65 MB` br, 1 RTT)**. |
| **2.2** | **Split Static Grid/Scene From `BattleView` + Incremental `feed` Delta + Tonic Gzip/Zstd Compression** | `crates/df-protocol/proto/battle.proto`, `crates/df-battlefield/src/wire.rs`, `crates/df-battle-host/src/{routes.rs, grpc.rs}`, `crates/df-table-host/src/grpc.rs` | Steady-state `WatchBattle` push drops from **`34.7 KB` → `<1.0 KB` compressed (-97%)**; fold `FinisherList` into `BattleView` (kills 1s poll); per-level `watch::Sender`. |
| **2.3** | **Multiplex `WatchFrame` + `WatchSeat` on 1 WS Tunnel per Phone** | `crates/df-playground/src/app/{frames.rs, seat.rs}` | Active WebSocket count per 4-player table drops from `9` → **`5`** (1 TV + 4 phones); halves keepalive overhead. |
| **2.4** | **Tiered Battle Audio Loading + Browser `Cache API` Persistence** | `crates/df-battlefield/src/{audio_mixer.rs:463-479, fetch.rs}` | Initial battle audio download drops from `3.24 MB` (`110` files) → **`~0.95 MB`** (~18 active-scene files); warm battle revisit fetches **`0` bytes** for splats/GLBs/clips/SFX. |
| **2.5** | **Full Connection Resilience Suite (Jittered Backoff, `h2` Ping Watchdog, `online`/`visibilitychange`, `df-battle-hand` Idempotent Outbox)** | `crates/df-rpc-bridge/src/{native.rs, browser.rs}`, `crates/df-playground/src/backoff.rs`, `crates/df-battlefield/src/app.rs`, `crates/df-battle-hand/src/{app.rs, wire.rs}`, `crates/df-battle-host/src/hand/routes.rs` | Automated fault-injection test: kill network for `5s` or restart container mid-turn -> `100%` of phones auto-reconnect within `<3s` with jitter spread, `0` dropped/duplicated attack or roll actions, and `0` zombie hangs on silent NAT drop. |

### Phase 3 — Edge/CDN Offload, WASM `opt-level=z` + `wasm-opt`, Brotli & Meshopt (~1–2 Days)

| # | Work Item | Exact Files / Routes | Verification Benchmark |
|---|---|---|---|
| **3.1** | **Production WASM Size Pipeline (`opt-level="z"` + `wasm-opt -Oz` + Pre-compressed `.br`/`.gz` + Content Hashes)** | `Cargo.toml`, `deploy/demo/Dockerfile`, `deploy/demo/build-playground-pkg.py`, `deploy/demo/nginx/dungeonflux.conf` | `df_playground_bg.wasm` drops to `<1.0 MB` Brotli; `df_battlefield_bg.wasm` `<0.6 MB` Brotli; zero runtime CPU spent compressing WASM in Nginx (`brotli_static on;`). |
| **3.2** | **Immutable Static Asset CDN Offload (Cloudflare R2 / DO Spaces CDN)** | `deploy/demo/`, asset base URL config (`DF_STATIC_CDN_URL`) in `df-table-host`, `df-battle-host`, `df-portal` | Splat bundles, starter GLBs, WASM packages, dice, and music served from `<25ms` edge PoPs with `$0` R2 egress; Origin Droplet egress drops to **`~10.5 GB / 1,000 table-hours`**. |
| **3.3** | **GLB Geometry Quantization (`EXT_meshopt_compression`) + Audio Opus `32–48 kbps` + WS `permessage-deflate`** | `crates/df-rig`, `assets/battle/models/`, `assets/battle/audio/`, `crates/df-rpc-bridge` | Hero GLBs drop to `~1.0–1.2 MB`; battle/narrative audio shrinks another `30–40%`; WS JSON frames gain cross-message dictionary compression. |

---

## 8. Top 5 Highest-ROI Optimizations (Ranked by Impact / Effort)

1. **WebP Delivery + `256px`/`512px` Responsive Thumbnails + Stable Immutable Caching (`df-table-host/src/media_library.rs` + `df-imagery::raster::webp_lossy`):** Cuts **`~200 MB / table-hour` (-98% of narrative image egress)** using the `libwebp-sys2` encoder already compiled into `df-imagery`.
2. **Fix Broken Static Caching (`no-store` → `immutable`), Enable Upstream Keepalive & Brotli, Remove Global `proxy_buffering off` (`nginx/dungeonflux.conf`, `df-battle-host/src/routes.rs`, `df-portal/src/app_api/static_files.rs`):** Cuts **`~48 MB / table-hour`** on WASM/dice/clips/VFX/splats and eliminates loopback TCP churn + proxy stalling.
3. **Kill Hidden Dev & Redundant REST Polling (`timeline.rs` 500ms, `finisher_play.rs` 1s, `seat.rs` 2s while WS live) + Multiplex 1 WS/Phone:** Eliminates **`>13,500` wasted HTTP requests / table-hour** (`~28–45 MB/hr`) and halves live WebSocket connection counts.
4. **`1024px` WebP GLB Re-pack + Bundled Animation Clip Pack + Tiered Audio + `Cache API` (`model_stage.rs`, `audio_mixer.rs`):** Cuts 3D battle load by **`~24 MB` cold / `~47 MB` warm**, eliminates 29 serial clip RTTs, and leverages `model_stage.rs`'s existing `1024px` WebP decode support with zero visual loss.
5. **`BattleView` Static/Dynamic Delta Split + Tonic Compression + Mobile Resilience (`h2` Ping Watchdog, Jittered Backoff, `df-battle-hand` Idempotent Outbox):** Shrinks `WatchBattle` pushes by **-97%** (`34.7 KB` → `<1 KB`) and makes 5G drops, lock-screens, and rolling deploys completely seamless with zero dropped or duplicated combat turns.
