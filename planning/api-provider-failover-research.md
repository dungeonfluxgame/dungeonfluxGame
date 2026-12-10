# DungeonFlux API Provider & Failover Research

Status: research snapshot, 2026-12-10.
All published rates are public list USD prices prior to volume discounts and require account/entitlement qualification before production dispatch (see `planning/pricing-and-costs.md`).

---

## 1. Existing Providers Already Wired in DungeonFlux

DungeonFlux isolates external models behind swappable ports (`df-ai::text::TextBackend`, `df-table-host::speech::SpeechPort`, `df-battle-host::tempo::Composer`, `df-battle-host::finisher::FinisherVideo`, and `df-imagery` private executors) with shared `NativeHttp` transport, metering, and no-duplicate-paid-retry contracts:

| Modality | Crate / Module | Wired Providers & Models | Notes |
| --- | --- | --- | --- |
| **Text / LLM** | `df-providers/src/text_response.rs`, `systemone.rs`, `embeddings.rs`, `df-table-host/src/text.rs` | **OpenAI Responses API** (`POST /v1/responses`, default `gpt-6-luna`, `gpt-6.1-sol`, structured JSON schemas + `ReasoningEffort`), **Codex CLI** (`DF_TEXT_BACKEND=codex`), **SchemaFlux SystemOne** (`/v1/systemone`, `jev-latest`, 4s deadline), **OpenAI Embeddings** (`text-embedding-3-small`/`large`, 1536d) | Currently targets `api.openai.com/v1/responses`; adding one thin OpenAI Chat Completions (`/v1/chat/completions`) `TextBackend` adapter unlocks Gemini, Groq, and OpenRouter via config. |
| **Image Gen & Edit** | `df-providers/src/openai_image.rs`, `df-imagery/src/backends/api/` (`openai`, `fal`, `bfl`), `forge.rs` | **OpenAI Images** (`/images/generations` & `/images/edits`, configurable `base_url`, default `gpt-image-2.6-flare`), **fal.ai** (`flux/schnell`, `flux-pro/v1.1-ultra`, `flux-pro/kontext/max/multi`, `birefnet/v2`), **BFL** (`flux-3-image`), **Local Forge** (`Qwen Image 2.1`, `SAM 3.1`) | Multi-provider image execution is already built in `df-imagery`. |
| **TTS** | `df-providers/src/speech_adapter.rs`, `df-table-host/src/speech/provider.rs`, `forge.rs` | **ElevenLabs** (`eleven_flash_v2_5`, MP3 22kHz 32kbps, `GET /v1/voices`), **Local Forge** (`qwen3-tts-1.7b-customvoice`, 9 voices, 24kHz WAV) | Abstracted behind `SpeechPort`; narration clips cached by `(voice, text)` SHA-256 digest. |
| **STT** | `df-providers/src/speech_adapter.rs`, `df-table-host/src/speech/provider.rs`, `forge.rs` | **ElevenLabs** (`scribe_v2`, 16kHz PCM, up to 32 keyterms), **Local Forge** (`nemotron-speech-streaming-en-0.6b`, WS `/api/asr/realtime`) | Abstracted behind `SpeechPort`. |
| **Music & Video** | `df-providers/src/eleven_music.rs`, `fal_media.rs`, `df-battle-host/src/{tempo,finisher}/` | **Music/SFX:** ElevenLabs `music_v2` (`/v1/music`), `eleven_text_to_sound_v2` (`/v1/sound-generation`), fal.ai `stable-audio-25/text-to-audio`. **Video:** fal.ai queue (`seedance-2.0/{fast/}{reference,image}-to-video` default ~$0.2419/s, `kling-video/o1/image-to-video`, `wan-25-preview/image-to-video`). | Music has 30-min cooldown ledger; finisher video has per-battle/per-hour/USD-cap ledger. |

---

## 2. Recommended Primary + Backup Stack Across All 5 Modalities

### 2.1 Text / LLM (GM Narration, NPC Dialogue, Strict JSON Schema Judge)

| Role | Provider & Model | Published Pricing | API Format & Integration Effort |
| --- | --- | --- | --- |
| **Primary** | **OpenAI** `gpt-6-luna` (95% calls) + `gpt-6.1-sol` (5% complex reasoning) | Luna: **$0.10 in / $0.50 out** per 1M (cache read $0.01). Sol: **$2.00 in / $10.00 out** per 1M. | Native OpenAI Responses API — **Already wired (0 effort)**. |
| **Backup 1** | **Google Gemini** `gemini-2.5-flash-lite` (95%) + `gemini-2.5-flash` (5%) | Flash-Lite: **$0.10 in / $0.40 out** per 1M. Flash: **$0.30 in / $0.50–$2.50 out** per 1M (cache ~$0.03). | **OpenAI-compatible** (`/v1beta/openai/chat/completions`, strict JSON schema supported) — **Low** (1 shared OpenAI Chat Completions `TextBackend` adapter). |
| **Backup 2** | **Groq** `openai/gpt-oss-120b` (narration) & `openai/gpt-oss-20b` (4s intent judge) | 120B: **$0.15–$0.33 in / $0.60–$0.71 out**. 20B: **$0.075–$0.17 in / $0.30–$0.36 out** (50% cache discount). | **OpenAI-compatible** (`api.groq.com/openai/v1/chat/completions`, strict JSON schema, ~500+ tok/s) — **Trivial** (config swap on the same Chat Completions adapter). |
| **Emergency Cheap Fallback** | **OpenRouter** (`models: ["google/gemini-2.5-flash-lite", "deepseek/deepseek-v4.1-flash", "openai/gpt-4o-mini"]`) | **0% token markup** (5.5% credit deposit fee); DeepSeek off-peak **$0.15 in / $0.60 out** (cache hit $0.003). | **OpenAI-compatible** (`openrouter.ai/api/v1/chat/completions`, native `models` fallback array) — **Trivial** (same adapter + config). |

### 2.2 Image Generation & Editing (Portraits, Scene Plates, Reference Sheets)

| Role | Provider & Model | Published Pricing | API Format & Integration Effort |
| --- | --- | --- | --- |
| **Primary** | **fal.ai** `fal-ai/flux/schnell` (scene plates) + `fal-ai/flux-pro/kontext` (character edits/refs) | Schnell: **$0.003 / MP** (~$0.003/1K img). Kontext Pro: **$0.04 / img** (Kontext Dev: **$0.025 / img**). | Native fal queue — **Already wired** in `df-imagery/src/backends/api/fal.rs` (**0 effort**). |
| **Backup 1** | **Black Forest Labs (BFL)** Direct `flux-kontext-dev` / `flux-kontext-pro` / `flux-1-dev` | Dev / Kontext Dev: **$0.025 / img**. Kontext Pro: **$0.04 / img**. FLUX.2/3 Pro: **$0.04–$0.07 / img**. | Native BFL API — **Already wired** in `df-imagery/src/backends/api/bfl.rs` (**Low**, model allowlist). |
| **Backup 2** | **OpenAI Images** `gpt-image-2.6-flare` / `gpt-image-1` (medium) | ~$0.011 (low) / **$0.042 (medium)** / $0.084 (high) per 1024×1024 img. | Native OpenAI Images API — **Already wired** (`df-providers/src/openai_image.rs`, **0 effort**). |
| **Emergency Cheap Fallback** | **Google** `gemini-3.1-flash-lite-image` (or **Together/Replicate** FLUX Schnell; **Local Forge** Qwen Image 2.1) | Gemini Flash Lite Image: **$0.0336 / 1K img**. Together/Replicate Schnell: **$0.003 / img**. Forge: **$0 marginal**. | Together uses **OpenAI-compatible** `/v1/images/generations` (**Trivial** via `OpenAiImageConfig::base_url` override); Forge **already wired**. |

### 2.3 Text-to-Speech / TTS (Multi-Voice NPCs & DM Narration)

| Role | Provider & Model | Published Pricing | API Format & Integration Effort |
| --- | --- | --- | --- |
| **Primary** | **Deepgram** `aura-2` *(or **Fish Audio** `s3-pro` if prioritizing expressive NPC acting)* | Deepgram Aura-2: **$0.030 / 1k chars** (pure PAYG, ~150ms TTFB). Fish Audio `s3-pro`: **$0.015 / 1k UTF-8 bytes** (~$0.015/1k EN chars). | Native REST (`POST /v1/speak` for Deepgram; `/v1/tts` for Fish) — **Low** (~150 LOC `SpeechPort` adapter). |
| **Backup 1** | **ElevenLabs** `eleven_flash_v2_5` | **$0.040 / 1k chars** (~$0.04/min, 75ms TTFB, largest voice library). | Native ElevenLabs REST — **Already wired** (`df-providers/src/speech_adapter.rs`, **0 effort**). |
| **Backup 2** | **Cartesia** `sonic-3` (or **Google** `gemini-3.1-flash-tts`) | Cartesia: **$0.037–$0.050 / 1k chars** (~40–90ms TTFB). Gemini TTS: **~$0.03 / audio min**. | Native HTTP/WS — **Low** (`SpeechPort` adapter). |
| **Emergency Cheap Fallback** | **DeepInfra** `hexgrad/Kokoro-82M` (or **OpenAI** `gpt-4o-mini-tts` / **Local Forge** Qwen3-TTS) | DeepInfra Kokoro-82M: **$0.001 / 1k chars** ($0.99/1M chars). OpenAI mini-tts: **~$0.015 / min**. | **OpenAI-compatible** (`POST /v1/openai/audio/speech`) — **Low** (1 OpenAI Speech adapter covers DeepInfra + OpenAI); Forge **already wired**. |

### 2.4 Speech-to-Text / STT (Real-Time Player Voice Input)

| Role | Provider & Model | Published Pricing | API Format & Integration Effort |
| --- | --- | --- | --- |
| **Primary** | **Groq** `whisper-large-v3-turbo` | **$0.04 / audio hour** (**$0.00067 / min**), >200× real-time speed. | **OpenAI-compatible** (`POST /openai/v1/audio/transcriptions`) — **Low** (~120 LOC `SpeechPort` adapter, reuses Groq key). |
| **Backup 1** | **ElevenLabs** `scribe_v2` | **$0.20 / hr** batch ($0.0033/min); **$0.22 / hr** realtime; native 32-keyterm fantasy biasing. | Native ElevenLabs REST — **Already wired** (`df-providers/src/speech_adapter.rs`, **0 effort**). |
| **Backup 2** | **Deepgram** `nova-3` | **$0.0043 / min** prerecorded ($0.258/hr); **$0.0048–$0.0077 / min** streaming; native keyterm prompting. | Native REST / WS (`POST /v1/listen`) — **Low** (shares Deepgram key with Aura-2 TTS). |
| **Emergency Cheap Fallback** | **OpenAI** `gpt-4o-mini-transcribe` (or **Local Forge** Nemotron 0.6B) | **~$0.003 / min** ($0.18/hr). Forge: **$0 marginal**. | **OpenAI-compatible** (`POST /v1/audio/transcriptions`) — **Trivial** (same adapter as Groq with base URL swap); Forge **already wired**. |

### 2.5 Music & Short Video Clips (Battle Music & Finisher Clips)

| Sub-Modality | Role | Provider & Model | Published Pricing | API Format & Integration Effort |
| --- | --- | --- | --- | --- |
| **Music** | **Primary** | **fal.ai** `CassetteAI` Music Generator | **$0.02 / output min** (44.1kHz stereo, up to 3 min). | Native fal queue — **Low** (extends existing `fal_media.rs` `Sound` family). |
| **Music** | **Backup 1** | **Google** `Lyria 3.5 / 3 Pro` | **$0.08 flat / track** (up to 3 min ≈ $0.027/min); 30s clip $0.04. | Native Gemini/Vertex REST — **Medium** (new `Composer` adapter). |
| **Music** | **Backup 2** | **ElevenLabs** `music_v2` | **$0.15 / output min** (up to 10 min, MP3 128kbps). | Native ElevenLabs REST — **Already wired** (`df-providers/src/eleven_music.rs`, **0 effort**). |
| **Music** | **Emergency Cheap** | **fal.ai** `stable-audio-25` / `minimax-music-v2` | Stable Audio: **~$0.04–$0.08 / min**; MiniMax v2: **$0.03 / track**. | Native fal queue — **`stable-audio-25` already in `fal_media.rs`**. |
| **Video (Finishers)** | **Primary (Cheap)** | **Google** `Veo 3.1 Lite` (720p w/ audio) *or* **fal.ai** `Kling Standard` | Veo 3.1 Lite: **$0.05 / sec** ($0.25 per 5s clip). Kling Std: **$0.04–$0.05 / sec**. | Kling on fal: **Low** (`fal_media.rs` endpoint config). Veo 3.1: **Medium** (new `FinisherVideo` adapter). |
| **Video (Finishers)** | **Backup 1** | **fal.ai** `Wan 2.5/3.0` (720p) or `Kling 2.6 Pro` / `LTX-Video` | Wan 720p: **$0.10 / sec** (480p $0.05/s). Kling Pro / LTX: **$0.06–$0.11 / sec**. | Native fal queue — **Already wired** (`fal_media.rs`, **0 effort** for Wan/Kling). |
| **Video (Finishers)** | **Backup 2** | **Runway** `gen4_turbo` (direct, non-fal vendor) | **$0.05 / sec** (5 credits/s @ $0.01/credit). | Native Runway REST — **Medium** (new `FinisherVideo` adapter; removes fal SPOF). |
| **Video (Finishers)** | **Premium Opt-In** | **fal.ai** `bytedance/seedance-2.0/fast/reference-to-video` | **$0.2419 / sec** ($1.21 per 5s clip, multi-ref character fidelity). | Native fal queue — **Already wired as current default** in `finisher/settings.rs`. |

---

## 3. Recommended Failover Architecture

To guarantee zero single-provider outage risk while strictly honoring DungeonFlux's **no-duplicate-paid-retry**, **exact spend reservation**, and **no-silent-cost-escalation** contracts (`df-providers`, `planning/pricing-and-costs.md`):

1. **Tiered Fallback Chain per Modality:**
   - **Tier 1 (Primary Direct):** Lowest-cost, lowest-latency direct vendor (OpenAI `gpt-6-luna`, Groq Whisper Turbo, Deepgram Aura-2 / Fish Audio `s3-pro`, fal.ai FLUX Schnell / CassetteAI).
   - **Tier 2 (Secondary Direct — Independent Infrastructure):** Independent cloud/vendor so a single provider or cloud outage cannot cascade (Google Gemini Flash-Lite, ElevenLabs Flash/Scribe/Music, BFL Direct, Runway Direct).
   - **Tier 3 (Multi-Provider Aggregator / Emergency Cheap):** OpenRouter (for LLMs with automatic provider failover + `models` fallback list), DeepInfra Kokoro-82M (for TTS), or fal.ai multi-model swap (for images/video/music).
2. **Per-Provider Circuit Breaker:**
   - Track rolling 60s error rate per `(modality, provider)` keyed on `ProviderFailureClass` (trip on `RateLimited (429)`, `Unavailable (5xx)`, or `Timeout/Transport` — **never** trip on `InvalidRequest (400)` or content `Refused`).
   - **Closed → Open** after 3 consecutive transient failures or >25% 5xx/429 over 10 calls; hold **Open for 30s** with jitter, then **Half-Open** (admit 1 canary probe).
3. **Spend-Safe Failover Rules:**
   - **Failover only on proven-unsent or confirmed-rejected transient errors** (`429`, `502/503/504`, DNS/connect refusal, circuit already Open).
   - **Never auto-failover an ambiguous timeout after send** for non-idempotent paid calls (images, video, music) — retain the spend reservation as `Unknown` exposure, log via OTEL, and let the caller/UI decide.
   - **Cost-Cap Guard on Fallback:** Each fallback route declares a `max_unit_cost_micros`. If a backup exceeds the session's cost policy, route to the Emergency Cheap tier instead or surface a quote before spending.
   - **High-Leverage Engineering Win:** Building just **3 small OpenAI-compatible adapters** (`ChatCompletions`, `AudioSpeech`, `AudioTranscriptions`) with configurable `base_url` immediately unlocks **Google Gemini, Groq, OpenRouter, DeepInfra, Together AI, and OpenAI** across Text, Image, TTS, and STT with config-only failover.

---

## 4. Estimated Cost per 2-Hour 4-Player Session

Workload assumptions (scaled to 2/3 of `planning/pricing-and-costs.md`'s 3-hour baseline, with push-to-talk/VAD gating and clip caching):
- **LLM:** 270k input / 40k output tokens (95% fast tier, 5% heavy tier)
- **Images:** 8 fresh images (6 disposable scene plates + 2 reference-consistent character edits)
- **TTS:** 16,000 characters (~20 min new narration & NPC dialogue)
- **STT:** 60 aggregate submitted audio minutes
- **Music:** 2 new 2-minute battle tracks (4 min total; amortized via battle music pool)
- **Optional Finisher Video:** 2 × 5-second 720p clips (10s total)

*(Note: **20% Gross Margin** = `Supplier Cost ÷ 0.80` (`× 1.25`). For reference, a **20% Markup** = `Supplier Cost × 1.20` is also shown in parentheses.)*

| Modality | Primary Stack (Cheap + Fast) | Primary Supplier Cost | Backup 1 Stack (Independent Vendors) | Backup 1 Supplier Cost |
| --- | --- | ---: | --- | ---: |
| **Text / LLM** | OpenAI `gpt-6-luna` (95%) + `gpt-6.1-sol` (5%) | **$0.092** | Google `gemini-2.5-flash-lite` (95%) + `flash` (5%) | **$0.050** |
| **Images (8)** | fal.ai: 6× FLUX Schnell + 2× Kontext Pro | **$0.098** | BFL Direct: 6× FLUX.1 Dev + 2× Kontext Pro | **$0.230** |
| **TTS (16k chars)** | Deepgram `aura-2` ($0.030/1k) *(Fish `s3-pro`: $0.240)* | **$0.480** | ElevenLabs `eleven_flash_v2_5` ($0.040/1k) | **$0.640** |
| **STT (60 min)** | Groq `whisper-large-v3-turbo` ($0.04/hr) | **$0.040** | ElevenLabs `scribe_v2` ($0.20/hr) | **$0.200** |
| **Music (4 min)** | fal.ai `CassetteAI` ($0.02/min) | **$0.080** | Google `Lyria 3.5` (2 tracks @ $0.08) | **$0.160** |
| **Core Non-Video Subtotal** | | **$0.790** | | **$1.280** |
| **Billed @ 20% Margin** *(20% markup)* | | **$0.988** *($0.948)* | | **$1.600** *($1.536)* |
| *+ Optional Video (2× 5s 720p)* | Google `Veo 3.1 Lite` / fal `Kling Std` ($0.05/s) | *+$0.500* | fal.ai `Wan 720p` ($0.10/s) | *+$1.000* |
| **Total w/ Finishers (Supplier)** | | **$1.290** | | **$2.280** |
| **Total Billed @ 20% Margin** *(20% markup)* | | **$1.613** *($1.548)* | | **$2.850** *($2.736)* |

### Key Takeaways
- **TTS is 61% of core non-video cost** ($0.480 of $0.790). Switching Primary TTS to **Fish Audio `s3-pro`** ($0.015/1k chars) drops Core Non-Video supplier cost to **$0.550/session** ($0.688 billed @ 20% margin). In an emergency outage, **DeepInfra Kokoro-82M** drops the entire non-video session floor to **~$0.19/session**.
- **Video finishers** on the current default (`Seedance 2.0 Fast Ref-to-Video` @ $0.2419/s = **$2.42** for two 5s clips) cost **3× more than the entire rest of the 2-hour session combined** — keep Seedance as a prepaid credit / opt-in premium tier and default standard finishers to **$0.05/s** (Veo 3.1 Lite / Kling Standard / Runway Gen-4 Turbo).
- **Quick wins:** Switching STT from ElevenLabs `scribe_v2` ($0.20/hr) to **Groq `whisper-large-v3-turbo`** ($0.04/hr) saves **80% on STT**, and routing disposable scene plates to `fal-ai/flux/schnell` ($0.003/img) saves **>90% on scene plate imagery**.
