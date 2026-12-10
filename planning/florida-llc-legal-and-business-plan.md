# DungeonFlux: Florida LLC Legal, IP, FinTech & Business Strategy Plan

> **Important Disclaimer:** This document is comprehensive business, regulatory, intellectual property, and FinTech research prepared to help the founder of **DungeonFlux** structure operations, eliminate avoidable launch traps, and prepare an efficient brief for licensed legal and tax counsel. **It is not formal legal, tax, or accounting advice**, and it does not create an attorney-client relationship. Before accepting the first dollar of customer revenue, have a **Florida business/IP attorney** and a **CPA** review and finalize your corporate documents, Terms of Service, Privacy Policy, Credit/Refund Terms, and tax elections.

**Research Date:** December 2026 (incorporating verified 2025/2026 federal and Florida rules)  
**Scope:** Florida LLC formation & taxation, Wizards of the Coast / SRD 5.2.1 (CC-BY-4.0) IP compliance, branding & `dungeonfluxdnd.com` domain risk, FinCEN/Florida OFR Chapter 560 closed-loop prepaid credits & Shared Session Pool structuring, Stripe/PayPal compliance, AI provider commercial rights & voice/biometric privacy, unit economics, and a 6-month launch roadmap.

---

## 0. Audit of Existing Repository Docs & Immediate Red Flags

An audit of the current DungeonFlux repository surfaced several high-impact legal and business alignment findings that directly shape this plan:

| Repo Artifact | Current State Observed | Legal / Business Risk & Action Needed |
| --- | --- | --- |
| `docs/CNAME`, `deploy/demo/compose.yml`, `docs/legal/*/index.html` | Public site, allowed origins, and support email are configured on **`dungeonfluxdnd.com`** (`support@dungeonfluxdnd.com`). | **CRITICAL (UDRP / Trademark):** `dnd` infringes/dilutes Wizards of the Coast's famous `D&D` / `DND` marks in a commercial RPG domain. Migrate to a clean domain **before launch**. |
| `docs/legal/credits/index.html` | Drafts a clean closed-loop credit model, explicitly bans host withdrawals/transfers, and splits session spend proportionally—but refers to the shared funding as a **"pot"** and leaves expiry/refund rules open. | **HIGH (FinTech / Money Transmission):** Replace "pot" with **"Shared Session Compute Allowance"**; add a hard per-account balance cap ($\le \$2,000$, pilot cap $\$200\text{–}\$500$). |
| `docs/legal/refunds/index.html` | Draft proposes that *"unused purchased credit is refundable without an expiry fee."* | **HIGH (FinCEN / Stripe / PayPal):** Unrestricted on-demand cash-out of stored balances makes credits look like a cash wallet / stored-value account. Narrow to a bounded refund window (e.g., 14 days for untouched packs) plus defect remedies. |
| `docs/legal/content/index.html` & `docs/rules/index.html` | Includes SRD 5.2.1 CC-BY-4.0 notice (slightly paraphrased), explicitly bans adult/explicit content and unauthorized voice cloning, and flags *"Use of the term 'Dungeon Master'"* as open for counsel. | **MEDIUM (IP Compliance):** Switch to the **exact verbatim** two-sentence SRD 5.2.1 attribution block; eliminate "Dungeon Master" from UI/marketing in favor of "Storyteller" or "Game Master." |
| `deploy/demo/portal.env.names` | Integrates **Stripe**, **PayPal**, **WorkOS**, **Google Sign-In**, **Resend**, and **Google Workspace Gmail**. | **HIGH (PayPal AUP):** PayPal requires **written pre-approval** for prepaid credits/stored value. Launch **Stripe-only** until PayPal compliance approves in writing. |
| `docs/es/`, `docs/de/`, `docs/fr/` | Public site already ships localized Spanish, German, and French pages. | **MEDIUM (International Privacy/Tax):** Serving EU/UK consumers triggers GDPR, EU VAT on digital services, and UK Online Safety Act rules. **Geo-restrict the pilot to US-only** (18+) until post-pilot scale. |
| `content/customer-prices.json` vs. `planning/pricing-and-costs.md` | `customer-prices.json` sets hourly ceilings (`Story` $3/hr, `Immersive` $8/hr, `Cinematic` $20/hr); `pricing-and-costs.md` models $49–$59/mo subscriptions + video credits; target dynamic margin is 20%. | **HIGH (Unit Economics):** At a **20% markup** on raw AI compute, Stripe fees on $10 packs (5.9%) + failed calls + hosting + $10 free trial credits will produce **negative net contribution**. See Section 6 for fixed math. |

---

## 1. Florida LLC Corporate & Tax Structure

### 1.1 Formation & Governance (Sunbiz)
Form the company as a **Florida Limited Liability Company** (e.g., **DungeonFlux LLC**) via the Florida Department of State Division of Corporations (**Sunbiz.org**):

* **Initial Filing Cost:** **$125.00** ($100.00 Articles of Organization + $25.00 Registered Agent designation).
* **Registered Agent Privacy:** Florida Sunbiz records are public and indexed by search engines. Do **not** use your home address as the Registered Agent or Principal Office if you want personal privacy; hire a commercial Florida Registered Agent (~$50–$125/year) and use a commercial virtual mailbox/suite for the mailing address.
* **EIN (Employer Identification Number):** Free online directly from **IRS.gov** (takes 5 minutes after Sunbiz approval). Required before opening a bank account, Stripe account, or signing vendor contracts.
* **Annual Report (Strict Deadline):** **$138.75** every calendar year between **January 1 and May 1 (11:59 PM ET)**.
  * Missing May 1 triggers an **automatic, non-waivable $400.00 late fee** ($538.75 total).
  * Failure to file by the **third Friday in September** results in **administrative dissolution** (and loss of liability shield). Set recurring calendar reminders for **January 15** and **April 1**.

### 1.2 Operating Agreement & Founder IP Assignment (CRITICAL)
Even for a single-member Florida LLC, execute a written **Operating Agreement** immediately upon formation. Banks, payment processors, investors, and courts look for it to verify the LLC is a real, separate legal entity.

* **Mandatory IP Assignment Clause / Separate IP Assignment Agreement:** Because DungeonFlux's Rust codebase, game assets, domains, and planning docs were created *before* the LLC existed, they are legally owned by you personally unless formally transferred. Execute a **Founder IP Assignment & Contribution Agreement** assigning 100% of existing and future code, repositories, trademarks, domains, artwork, and domain credentials to **DungeonFlux LLC** in exchange for your membership interest.
* **Contractor / Contributor IP:** Anyone else who writes code, draws art, or composes music must sign an Independent Contractor Agreement with a **"Work Made for Hire" + present IP assignment** clause before touching the repo.

### 1.3 FinCEN Beneficial Ownership Information (BOI) Status (2025/2026)
* **Current Status: EXEMPT for U.S. Domestic LLCs.** Following its March 2025 interim rule, FinCEN adopted a **final rule permanently exempting U.S. domestic companies and U.S. persons** from Corporate Transparency Act (CTA) BOI reporting requirements.
* **Action:** A Florida LLC owned by U.S. persons has **$0 BOI filing obligation** as of 2026. Only foreign-formed entities registered to do business in the U.S. remain subject to BOI reporting. Still, confirm with your CPA annually in case Congress amends the CTA.

### 1.4 Veil-Piercing Prevention (Anti-Commingling Hygiene)
Florida courts can "pierce the corporate veil" of a single-member LLC if the owner treats the LLC as an alter ego. Enforce strict separation from Day 1:
1. **Dedicated Business Bank Account & Credit Card** (e.g., Mercury, Relay, or a Florida bank) in the exact name of `DungeonFlux LLC`.
2. **Zero Commingling:** Never pay personal rent/groceries from the LLC account, and never deposit Stripe payouts into a personal checking account. Move money to yourself solely via documented **Owner's Draws** (or W-2 payroll if S-Corp).
3. **Contract in the LLC's Name:** Every vendor account (Stripe, DigitalOcean, Cloudflare, OpenAI, Google Cloud, fal.ai, ElevenLabs, Deepgram, WorkOS, Resend) and every customer-facing legal policy must name **DungeonFlux LLC** as the contracting party.
4. **Maintain Capitalization & Records:** Keep accounting books (QuickBooks, Wave, or Xero) and retain a separate cash reserve matching 100% of unspent customer credit liabilities.

### 1.5 Florida Sales Tax, Multi-State Nexus & Federal Taxation
* **Florida Sales Tax (Florida DOR):** Under Florida Department of Revenue guidance, **pure SaaS / cloud-hosted software delivered 100% electronically** with no tangible media (CD/USB/box) is **generally exempt from Florida sales tax**.
  * **Communications Services Tax (CST) Trap:** Florida taxes telecommunications/VoIP under Chapter 202 (CST). Because DungeonFlux includes optional microphone speech-to-text and AI narration audio, **never market or unbundle voice/chat as a standalone telecom or VoIP service**. Frame audio strictly as an incidental input/output interface to the interactive AI tabletop software.
* **Multi-State Economic Nexus (*South Dakota v. Wayfair*):** Selling SaaS nationwide creates sales-tax obligations in **other states** once you cross a state's economic nexus threshold (commonly **$100,000 in annual gross sales** or **200 transactions** in that state, though many states have dropped the 200-transaction threshold). Roughly 20–25 U.S. states (including NY, TX, PA, WA, MA, OH, UT, SC) tax B2C SaaS or digital gaming/automated digital products.
  * **Practical Solution:** Enable **Stripe Tax** from launch (or as soon as you exceed minimal pilot volume) to track state-by-state economic nexus thresholds automatically and only register/collect in states where you actually cross nexus.
* **Federal Income & Self-Employment Tax:**
  * Florida has **no state personal income tax** and **no state corporate tax on pass-through LLCs**.
  * By default, a single-member LLC is a **disregarded entity** (Schedule C on Form 1040). Net profit is subject to federal income tax plus **15.3% self-employment (SE) tax** (up to the Social Security wage base, then 2.9% Medicare + 0.9% additional Medicare above threshold). Make quarterly estimated tax payments (Form 1040-ES).
* **S-Corp Election (IRS Form 2553) Break-Even:**
  * Electing S-Corp status lets you split net profit into a "reasonable W-2 salary" (subject to FICA) and owner distributions (exempt from SE/FICA tax).
  * However, S-Corp compliance adds **$3,000–$6,000/year** in fixed overhead (payroll service like Gusto + Form 1120-S corporate tax return + FL reemployment tax filings).
  * **Rule of Thumb:** Stay a default disregarded LLC until consistent annual **net profit exceeds ~$75,000–$100,000/year**, then elect S-Corp with your CPA.

---

## 2. D&D / Wizards of the Coast / SRD 5.2.1 (CC-BY-4.0) IP & Copyright

### 2.1 Exact Mandatory CC-BY-4.0 Attribution Wording
Wizards of the Coast released **SRD 5.2.1** (the 2024 5th Edition reference subset) under **Creative Commons Attribution 4.0 International (CC-BY-4.0)**. You are legally permitted to build commercial software, rules engines, and AI tabletop experiences using SRD 5.2.1 content **provided** you include the exact required attribution:

> This work includes material from the System Reference Document 5.2.1 (“SRD 5.2.1”) by Wizards of the Coast LLC, available at https://www.dndbeyond.com/srd. The SRD 5.2.1 is licensed under the Creative Commons Attribution 4.0 International License, available at https://creativecommons.org/licenses/by/4.0/legalcode.

**Critical Compliance Rules:**
1. **Use the exact two-sentence text above** in your website footer, `docs/rules/`, `docs/legal/content/`, and in-app About/Credits screen. *(Audit note: Your current `docs/legal/*.html` footer paraphrases the second sentence; update it to match verbatim.)*
2. **No Extra WotC Attributions:** WotC explicitly requests: *"Please do not include any other attribution to Wizards or its parent or affiliates other than that provided above."*
3. **Permitted Compatibility Language:** You may state that DungeonFlux is **"compatible with fifth edition"** or **"5E compatible."** Do **not** brand DungeonFlux as "Official D&D," "Dungeons & Dragons Online," or imply WotC endorsement.

### 2.2 Product Identity & Non-SRD Traps (What You CANNOT Include)
SRD 5.2.1 is only a subset of the 2024 *Player's Handbook*, *Monster Manual*, and *Dungeon Master's Guide*. Owning physical/digital books or having an LLM "remember" them **does not** grant commercial redistribution rights (as `planning/commercial-validation.md` already notes).

**Strictly Excluded WotC IP (Do Not Ship in Catalogs, Default Prompts, or Marketing):**
* **Iconic Non-SRD Monsters ("Product Identity"):** Beholder (and Gauth/Spectator/Death Tyrant), Mind Flayer / Illithid, Displacer Beast, Carrion Crawler, Githyanki / Githzerai, Umber Hulk, Yuan-Ti, Slaad, Kuo-Toa, Intellect Devourer, Bullywug, Hook Horror, Kenku, Modron, Tabaxi, Tortle, etc.
* **Protected Settings, Lore & Proper Nouns:** Forgotten Realms, Faerûn, Sword Coast, Waterdeep, Baldur's Gate, Neverwinter, Eberron, Ravenloft / Barovia / Strahd, Dragonlance, Greyhawk, Spelljammer, Planescape, Sigil, Vecna, Elminster, Drizzt, Mordenkainen, Tasha, Xanathar, Bigby, Tenser, Leomund, Otto, Melf, Otiluke, Rary, Drawmij.
* **Non-SRD 2024 Core Rulebook Content:** Subclasses, feats, spells, magic items, species, artwork, and verbatim flavor text from the 2024 PHB/MM/DMG that are absent from SRD 5.2.1.
* **Trademarks in UI/Copy:** Replace **"Dungeon Master"** and **"DM"** in product UI, marketing, and page titles with **"Storyteller"**, **"Game Master (GM)"**, or **"AI Narrator."** *(Note: Your `docs/assets/dm-avatar.webp` and `docs/legal/content/index.html` already flagged "Dungeon Master" for counsel review—proactively scrub it from user-facing copy.)*

### 2.3 Guarding AI Prompts, Catalogs & Generated Lore
LLMs like GPT and Gemini are trained on public fantasy lore and will *spontaneously hallucinate* "Beholders," "Mind Flayers," "Waterdeep," or "Tasha's Hideous Laughter" unless actively constrained.

1. **Closed Authoritative Catalog (`df-content`):** Populate `df-content` exclusively from verified **SRD 5.2.1** data plus **100% original DungeonFlux lore/monsters**. Record a `RightsGrant` provenance record for every catalog entry.
2. **System-Prompt IP Guardrails:** Include explicit instructions in the AI storyteller's system prompt:
   * Only reference mechanical entities, spells, and monsters present in the supplied SRD 5.2.1 / original campaign context.
   * Never introduce Wizards of the Coast proprietary settings (Forgotten Realms, Eberron, etc.) or iconic non-SRD monsters (Beholders, Illithids/Mind Flayers, Displacer Beasts, etc.) in generated scenes, NPCs, or image prompts.
3. **Original Campaign Adventures:** Every official DungeonFlux starter module (`content/adventures.json`) and pre-generated image (`docs/assets/`) must be 100% original DungeonFlux setting/lore.
4. **User-Imported Content Boundary:** If users later type private homebrew or reference third-party books at their private table, treat it strictly as user-supplied session input under your ToS/DMCA policy—never ingest user inputs into a shared/global catalog or marketplace.

---

## 3. Branding & Trademarks (CRITICAL RED FLAG)

### 3.1 `DungeonFlux` (Brand Name) vs. `dungeonfluxdnd.com` (Domain)

| Asset | Risk Level | Legal Analysis |
| --- | --- | --- |
| **`DungeonFlux`** (Brand Name) | **LOW–MEDIUM** (Clearable) | Strong, distinctive coined compound mark. "Dungeon" is widely used across fantasy gaming (not exclusively owned by WotC), and "Flux" creates a unique commercial impression. Requires a professional USPTO knock-out & comprehensive trademark search before filing. |
| **`dungeonfluxdnd.com`** (Current Domain in `docs/CNAME`, `compose.yml`, email) | **CRITICAL** (Do Not Launch On This) | Embeds **`dnd`**, which is phonetically and visually identical to WotC's famous registered trademarks **`D&D`** and **`DND`**. Using a famous third-party trademark inside your commercial domain name for a directly related tabletop RPG SaaS is textbook **ICANN UDRP** and **Lanham Act** exposure. |

### 3.2 Why `dungeonfluxdnd.com` Is a Top 6-Month Regret Risk
Under ICANN's **Uniform Domain-Name Dispute-Resolution Policy (UDRP)**, Wizards of the Coast (Hasbro) can strip your domain in ~60 days for ~$1,500–$4,000 if it proves three elements:
1. **Confusing Similarity:** Adding a distinctive word (`dungeonflux`) to a famous mark (`dnd`) does **not** defeat confusing similarity under UDRP panel precedent.
2. **No Rights or Legitimate Interests:** You have no license from WotC to use `DND` in your brand or domain, and commercial use is not non-commercial fan fair use.
3. **Bad Faith:** Registering a domain containing `dnd` to sell a commercial AI RPG platform that competes with or rides on D&D Beyond's market is routinely found to be bad-faith commercial leveraging of goodwill.

Even worse than losing the domain in a UDRP is receiving a **federal trademark cease-and-desist letter** *after* you have built SEO backlinks, Stripe descriptors, WorkOS/Google OAuth callbacks, email reputation (`support@dungeonfluxdnd.com`), and customer bookmarks.

### 3.3 Recommended Clean Domain & Trademark Strategy
1. **Migrate Domain Immediately (Before Launch):** Acquire and move all production configs (`docs/CNAME`, `deploy/demo/compose.yml`, OAuth callbacks, Resend/Gmail support inbox, Stripe descriptor) to a clean brand domain:
   * Primary targets: **`dungeonflux.com`**, **`playdungeonflux.com`**, **`dungeonflux.app`**, **`dungeonflux.gg`**, or **`dungeonfluxgame.com`**.
   * **What to do with `dungeonfluxdnd.com`:** Let it expire or hold it inactive (do **not** park it with ads, do **not** offer to sell it to WotC, and do **not** use it in marketing).
2. **USPTO Federal Trademark Filing Strategy (Month 3–6, or Day 1 if budget permits):**
   * Run a comprehensive clearance search (USPTO + state + common-law gaming titles) via your IP attorney before investing heavily in brand assets.
   * File **`DUNGEONFLUX`** (standard character word mark first—broadest protection) with the USPTO (**$350/class** base filing fee as of 2025/2026):
     * **Class 41:** Entertainment services, namely, providing online non-downloadable interactive role-playing games and multiplayer tabletop gaming sessions.
     * **Class 42:** Software as a service (SaaS) featuring artificial intelligence for interactive storytelling, rules adjudication, and visual/audio scene generation.
     * **Class 9 (Optional / Later):** Downloadable mobile/desktop gaming software (only needed if you ship native app-store binaries; browser/WASM SaaS is covered by Classes 41 & 42).
   * Use `™` immediately on launch; switch to `®` only after USPTO registration issues.

---

## 4. Prepaid Credits, Shared Session Pool & Money-Transmitter / FinTech Laws (CRITICAL)

This is the single most sensitive regulatory area of DungeonFlux's business model. Get the framing right in both **code** and **legal copy** before accepting a single dollar.

### 4.1 Federal (FinCEN) vs. Florida (OFR Chapter 560) Money-Transmitter Analysis
* **Federal FinCEN Rules (31 CFR § 1010.100):**
  * Prepaid access is **exempt** from federal Money Services Business (MSB) "prepaid program" registration and heavy AML/SAR compliance under **31 CFR § 1010.100(ff)(4)(iii)(A)** if it is **strictly closed-loop** (usable only for goods/services from a single defined merchant: DungeonFlux LLC) **AND** the maximum value associated with any account/device does **not exceed $2,000 on any day** (plus policies preventing >$10,000 sales to one person in a day).
* **Florida OFR Chapter 560 (Florida Money Transmitters' Code):**
  * **Crucial Nuance:** Unlike FinCEN, Florida Chapter 560 **does not contain a blanket statutory closed-loop exemption** for intermediaries or multi-merchant stored-value systems.
  * However, Chapter 560 regulates *transmitting monetary value to another person or third-party merchant* or issuing third-party *payment instruments*. A **single-merchant software provider** selling **prepaid usage credits exclusively for its own first-party compute/SaaS services**—where funds never pass to another user, host, or third-party merchant—is selling prepaid services, not transmitting money.
  * **The Trigger to Avoid:** The moment Player A can send credits to Player B, or a Host can withdraw/receive credits contributed by players, you cross into **P2P money transmission** (requiring a Florida Chapter 560 license + 48+ state MTLs—a $500k–$2M+ compliance barrier).

### 4.2 Exact Legal Framing for the "Shared Session Pool"
To keep the **Shared Session Pool** 100% outside money transmission, escrow, and gambling laws:

1. **Terminology Discipline (Update UI & `docs/legal/credits/index.html`):**
   * **NEVER use:** "wallet," "cash balance," "pot," "escrow," "send credits," "pay the host," "pool money," or "withdraw."
   * **ALWAYS use:** **"Prepaid Compute Credits," "Service Allowance," "Shared Session Compute Authorization,"** and **"Usage Metering."**
2. **Legal Mechanism — Concurrent Multi-Payer Usage Authorization:**
   * Each player buys **non-transferable, closed-loop Compute Credits** directly from **DungeonFlux LLC** for DungeonFlux LLC's own AI/server services.
   * When a group starts a session, each contributing player independently grants DungeonFlux LLC a **Session Usage Authorization** (up to their personal cap, e.g., $10).
   * As DungeonFlux LLC incurs AI compute for that shared session, DungeonFlux LLC **meters and debits** each authorized player's own credit balance proportionally (e.g., 50% / 25% / 25%) directly to DungeonFlux LLC.
   * **Zero P2P Movement:** Credits **never** move from Player A's account to Player B's account or to the Host's account.
   * **Zero Host Control:** A Host can start/pause a session within agreed table settings, but can **never** see another player's total balance, raise another player's personal cap, or receive/withdraw anyone else's credits.
   * **Automatic Release:** Unconsumed authorizations simply release back to the original payer's own available balance when the session ends or the player leaves.
3. **Hard Technical & Contractual Invariants:**
   * **Strict Balance Cap:** Enforce a hard server-side maximum purchased credit balance of **$200–$500 during pilot** (and permanently **$\le \$1,999$** to stay strictly beneath FinCEN's $2,000 daily closed-loop ceiling).
   * **No Cash-Out / No Resale:** Credits have **zero cash value**, cannot be transferred, traded, or redeemed for cash/prizes.
   * **No Gambling / Wagering:** Dice rolls and game mechanics strictly advance tabletop storytelling—never tied to monetary payouts, prizes, or credit transfers between players.

### 4.3 Unclaimed Property / Escheatment & Gift-Card Rules
* **Florida Unclaimed Property (Fla. Stat. § 717.1045 & § 501.95):**
  * Single-merchant gift certificates and credit memos are **exempt from Florida escheatment** (unredeemed balances remain the property of the issuer, not turned over to the state).
  * Under **Fla. Stat. § 501.95**, Florida **prohibits expiration dates and dormancy/post-sale service fees** on paid gift certificates/stored-value cards.
* **Multi-State Gift-Card Trap (e.g., California, New York, Federal CARD Act):**
  * Federal CARD Act (5-year minimum expiry) and state laws (e.g., CA Civil Code § 1749.5 requiring cash-out for gift cards under $10) target *gift cards*.
  * **Best Practice for DungeonFlux:**
    1. **Purchased Credits:** Make purchased compute credits **never expire** (eliminates CARD Act & Fla. Stat. § 501.95 expiry violations) and charge **zero dormancy fees**.
    2. **Promotional / Trial Credits ($10 Free Trial):** Explicitly label as **promotional / bonus compute allowance** with **no monetary consideration**, **no cash value**, and a clear expiration window (e.g., **30 or 60 days**—promotional awards given for free are exempt from gift-card no-expiry rules).
    3. **Fix the Draft Refund Policy (`docs/legal/refunds/index.html`):** Your current draft promises blanket refunds of unused purchased credit at any time. **Caution:** An open-ended "deposit money, withdraw unused balance to card anytime" promise looks like a redeemable stored-value wallet to FinCEN, Stripe, and PayPal, and invites fraud/card-testing. Instead, offer:
       * **14-day refund window** for **unconsumed** credit pack purchases back to the original payment method;
       * **Service-defect credit/refund** if a verified platform failure causes billed loss;
       * **Account termination / service shutdown** pro-rata refund of unused purchased credits (as required by consumer protection law);
       * Otherwise, **final sale, non-transferable, no cash redemption**. *(Have your Florida attorney confirm this exact language.)*

### 4.4 Stripe & PayPal Compliance + Chargeback & Pricing Rules
* **Stripe Acceptable Use / Restricted Businesses:**
  * **First-Party Credits Allowed (with Limits):** Stripe permits seller-maintained, closed-loop SaaS credits when they cannot be cashed out or transferred P2P and have reasonable balance/purchase caps.
  * **Zero Tolerance for Adult/NSFW AI Content:** Stripe's Restricted Businesses policy **explicitly bans AI-generated sexually explicit / adult content**. Your `docs/legal/content/index.html` already prohibits explicit sexual content—**enforce this technically** via model safety filters and prompt guardrails, because a single Stripe AUP strike causes immediate, permanent account termination and fund holds.
  * **Time-to-Fulfillment & Chargebacks:** Keep credit pack sizes modest ($10, $20, $50) so credits are consumed quickly (reduces Stripe's "future delivery" risk score). Keep chargeback rate well below **0.75%** (ideally <0.25%).
* **PayPal Acceptable Use Policy (CRITICAL LAUNCH BLOCKER):**
  * PayPal's AUP explicitly lists **stored value / prepaid credit systems** as activities requiring **written pre-approval** from PayPal Compliance (`compliance@paypal.com` / `aup@paypal.com`).
  * **Action:** Keep `DF_PAYPAL_LIVE=false` at launch. Launch **Stripe-only** (cards + Apple Pay + Google Pay + Link) until you either receive written PayPal pre-approval or offer fixed-price session passes/subscriptions.
* **Chargeback Mitigation Checklist:**
  * Clean billing descriptor: **`DUNGEONFLUX`** (matching your new domain—never `DUNGEONFLUXDND`).
  * Require **3D Secure / Stripe Radar** rules for high-risk cards.
  * Send immediate transactional email receipts via Resend showing pack size, amount, and link to ToS/Refund Policy.
  * Log immutable evidence per purchase & session: user ID, IP address, timestamp, accepted `terms_version` (already in `content/portal.json`!), session start/end, and itemized compute consumption.
  * Isolate disputes: as `docs/legal/refunds/index.html` already specifies, freeze only the disputing payer's unspent credit—never penalize other players at the table.
* **Pricing Transparency & "20% Dynamic Margin" Compliance (FTC / FDUTPA):**
  * Under the FTC Act and Florida's Deceptive and Unfair Trade Practices Act (**FDUTPA**, Fla. Stat. § 501.201 et seq.), pricing must be transparent, accurate, and free of hidden "junk fees."
  * **Do NOT advertise "at-cost + 20%"** unless you are prepared to legally substantiate and audit every single fraction of a cent of underlying provider cost (including retries, caching, prompt tokens, and Stripe fees).
  * **Clean Compliance Path:** Publish a clear **Customer Price Schedule** (versioned `price_version_id`, locked at session start, with explicit rolling hourly ceilings like Story/Immersive/Cinematic and upfront quotes for expensive actions like video: *"Generate for up to $X"*). Internally, calibrate your Customer Price Schedule to achieve your target margin (see Section 6).

---

## 5. AI Provider Commercial Rights, Copyright & Voice/Biometric Laws

### 5.1 AI Provider Commercial License & Data-Retention Audit (2025/2026)

| Provider | Commercial SaaS Use? | Trains on API Data? | Default Retention | Mandatory Production Configuration |
| --- | --- | --- | --- | --- |
| **FLUX.1 [dev] (Self-Hosted Weights)** | **NO — NON-COMMERCIAL ONLY** | N/A | Local | **DO NOT self-host `FLUX.1 [dev]`** for DungeonFlux! Violates BFL Non-Commercial License. |
| **FLUX via fal.ai / BFL Commercial API** | **YES** (via paid commercial API) | No (per commercial API terms) | Transient / provider-managed | Use paid commercial API endpoints (or Apache-2.0 `FLUX.1 [schnell]`) for all production art. |
| **OpenAI API** | **YES** | **No** (API excluded by default) | Up to 30 days (abuse logs) | Use API org account (never consumer ChatGPT); request Enterprise ZDR when eligible. |
| **Google Gemini API / Veo (Paid / Vertex AI)** | **YES** | **No** on Paid Tier / Vertex AI | Transient (up to 30 days for Search Grounding) | **NEVER use Free Google AI Studio tier** (Google trains on free-tier data). Pin billing to Paid API or Vertex AI. |
| **ElevenLabs** | **YES** (Paid tiers only—Free tier is non-commercial) | Restricted on commercial/enterprise | Up to 2 yrs for conversational agents unless configured | Use Paid Commercial tier; disable unnecessary history retention; enable Zero Retention Mode (ZRM) on enterprise tier; ban unauthorized voice cloning. |
| **Deepgram** | **YES** | **YES by default (MIP)** | Audio/transcripts retained unless opted out (90d metadata) | **CRITICAL:** Pass **`mip_opt_out=true`** on every single STT request to opt out of Model Improvement training and persistent audio retention. |
| **Groq** | **YES** | **No** | None for standard inference (30d error/abuse unless ZDR) | Toggle **self-serve Zero Data Retention (ZDR)** ON in Groq Console Data Controls. |

*Action:* Publish the final production list of sub-processors (WorkOS, Stripe, DigitalOcean, Cloudflare, Resend, and active AI providers) in `docs/legal/privacy/index.html` before launch (resolving the current `TODO` in that file).

### 5.2 US Copyright Office Stance on AI Outputs (Jan 2025 Part 2 Report)
* **Purely AI-Generated Outputs Are Not Copyrightable:** In Part 2 of its *Report on Copyright and Artificial Intelligence* (January 2025), the U.S. Copyright Office reaffirmed that **human authorship is required**. Text, images, audio, and video generated solely by AI—even from elaborate, iterative text prompts—**cannot be copyrighted**.
* **What *IS* Copyrightable for DungeonFlux LLC:**
  * Your **Rust source code**, game engine, rules engine, WASM client, and UI design.
  * **Human-authored** adventure modules, original worldbuilding, lore bibles, and human-edited/arranged compilations.
  * **Trademarks** (`DUNGEONFLUX`, logo) and **Trade Secrets** (prompt architectures, orchestration pipelines, tuning weights).
* **ToS IP Clause Strategy:**
  * **User Inputs & Characters:** Users retain ownership of their original human-written character concepts, backstories, and uploads; they grant DungeonFlux LLC a non-exclusive, worldwide, royalty-free license to host, process, transmit to AI sub-processors, and display that content to operate the service.
  * **AI-Generated Outputs:** Assign/grant users broad permission to use session outputs for personal/non-commercial (or general) use, **explicitly disclaiming any representation or warranty** that AI outputs are copyrightable, unique, or free of third-party IP claims.

### 5.3 Voice, Biometrics, Minors, Privacy & DMCA Safe Harbor
1. **Biometrics & Voice Data (Florida FDBR vs. Illinois BIPA):**
   * **Florida Digital Bill of Rights (FDBR):** Applies only to businesses with **>$1 billion** in global annual revenue. DungeonFlux LLC is **exempt**.
   * **Illinois BIPA (740 ILCS 14) & Texas CUBI:** Applies to private companies of **ALL sizes** with a **private right of action** ($1,000–$5,000 statutory damages per violation). BIPA explicitly covers **"voiceprints."**
   * **Mandatory Engineering & Legal Guardrails:**
     * **Never extract, store, or process voiceprints** or speaker-recognition embeddings.
     * Keep microphone **strictly opt-in** (push-to-talk default, as planned in `pricing-and-costs.md`).
     * Process raw audio strictly in-memory / transiently to STT with `mip_opt_out=true` / ZDR, and **immediately discard raw audio** after transcription (no persistent voice recordings).
     * Show a clear **Voice Processing Consent Notice** before a user enables their microphone for the first time.
2. **COPPA & Age Gate (18+ Adults-Only Launch):**
   * Keep DungeonFlux strictly **18+ adults-only** (as drafted in `docs/legal/terms/index.html`). This avoids COPPA (<13 parental consent) and emerging state minor-protection laws (such as Florida's HB 3 social-media age-restriction rules).
   * Upgrade from a passive checkbox to an explicit **date-of-birth / 18+ affirmative attestation** logged with timestamp and `terms_version` at account creation.
3. **GDPR / CCPA / Geographic Launch Boundary:**
   * **CCPA/CPRA:** Applies at >$25M revenue or 100k+ CA consumers (exempt at launch, though honoring export/deletion is good hygiene).
   * **GDPR / UK GDPR / EU VAT:** Applies from User #1 if you actively target EU/UK residents (including offering `/es/`, `/de/`, `/fr/` site pages and Euro/international checkout).
   * **Recommendation:** **Restrict the Paid Pilot to U.S. residents (18+)** (geofence checkout billing country to `US` in Stripe, state US-only eligibility in ToS, and temporarily hide or mark non-English marketing pages as informational/waitlist-only) until post-pilot revenue justifies EU VAT/GDPR representation.
4. **DMCA Designated Agent Registration ($6 — Do Before Launch):**
   * Because users can upload custom character portraits and enter custom text, register a **DMCA Designated Agent** with the U.S. Copyright Office online directory (`dmca.copyright.gov`) for **$6.00** (renew **every 3 years**).
   * Publish the agent's name, address, phone, and email (`dmca@<clean-domain>`) in your Terms/Content Policy and implement a repeat-infringer termination policy to qualify for **17 U.S.C. § 512 safe harbor** immunity.

---

## 6. Refined, Legally Smooth Business Plan & Unit Economics

### 6.1 The "20% Dynamic Margin" Trap — Why You Must Adjust the Markup
A critical financial finding from combining `content/customer-prices.json`, `planning/pricing-and-costs.md`, and Stripe's actual fee schedule:

**A 20% markup over raw AI API cost will LOSE money on every transaction.** Here is the exact math on a **$10 credit pack** at a 20% markup ($1.20 customer price per $1.00 raw AI cost):

| Line Item (per $10 Credit Pack) | Amount | % of Gross |
| --- | ---: | ---: |
| Gross Credit Pack Purchase | $10.00 | 100.0% |
| Less: Stripe Domestic Card Fee (2.9% + $0.30) | -$0.59 | -5.9% |
| Less: Raw AI API Cost (at 1.20× markup = $10 / 1.20) | -$8.33 | -83.3% |
| Less: Billed Retries / Regenerations / Failed Calls (~15% buffer) | -$1.25 | -12.5% |
| **Gross Margin Before Hosting, DB, Support & Free Trial** | **-$0.17** | **-1.7% (LOSS)** |

Add server/Postgres/R2 hosting, support labor, chargeback reserve, and a **$10 free promotional trial** (which costs ~$8.33+ in real API spend per trial user!), and a 20% markup is mathematically unsustainable.

### 6.2 Recommended Financially & Legally Smooth Pricing Model
Keep the brilliant **table-shared, pay-as-you-go prepaid credit + hourly ceiling** UX already designed in `docs/pricing/index.html`, but calibrate the economics properly:

1. **Target 2.5× to 3.0× Markup on Buffered AI Cost (60%–67% Gross Margin before Fixed Overhead):**
   * **Why:** After ~4% blended Stripe fees (encouraging $20/$50 packs) and ~15% retry/regeneration contingency, a **2.5×–3.0×** price-to-raw-AI ratio leaves **~50%–60% contribution margin** to pay for DigitalOcean/Postgres/R2 hosting, support, legal/accounting, and trial acquisition.
   * **Verify against `content/customer-prices.json`:**
     * `Story` ($3/hr max → $9 for 3 hrs): With ~$1.56 raw non-video session cost (`pricing-and-costs.md`), $9 max represents a healthy ~5.7× ceiling (or ~3× if actual metered usage averages $4.50–$6.00 for 3 hrs).
     * `Immersive` ($8/hr max → $24 for 3 hrs; $6/player for 4 players): Very competitive vs. movie tickets or $49/mo subscriptions, with strong margin for voice + frequent images.
     * `Cinematic` ($20/hr max → $60 for 3 hrs; $15/player for 4 players): Explicitly gates expensive video behind *"Generate for up to $X"* approval.
2. **Prepaid Credit Packs (Closed-Loop, Non-Expiring):**
   * **$15 Starter Pack** (replaces $10 to cut Stripe's $0.30 fixed-fee drag from 5.9% down to 4.9%), **$30 Table Pack**, **$60 Campaign Pack** (hard account cap: **$250 during pilot**, **$1,500 permanent ceiling** < $2,000 FinCEN cap).
3. **Abuse-Resistant Free Trial (Replace Unconditional $10 Promo):**
   * Unconditional "$10 free credit per email" is a magnet for AI-credit farming bots.
   * **Safer Pilot Offer:** Offer **$3.00–$5.00 in Promotional Compute Credit** (enough for 1 full `Story` session or ~45 mins of `Immersive`), **expiring in 30 days**, gated by:
     * Verified email + `DF_TRIAL_EMAIL_HMAC_KEY` deduplication (already built in `portal.env.names`!),
     * SMS/phone verification **or** $1.00 refundable card authorization / first pack bonus (e.g., *"Buy $15, get $5 bonus promo credit"*),
     * Promo credits cannot be used for expensive video generation (`Cinematic` / Veo).
4. **Accounting & Cash Reserve Discipline:**
   * Treat unspent purchased credits on your balance sheet as **Deferred Revenue (Liability)**—**never** as earned profit.
   * Recognize revenue only as compute credits are **actually consumed** during sessions (or upon lawful breakage/expiry rules confirmed by your CPA).
   * Keep **100% of unspent customer credit balances** in a segregated savings/operating sub-account so refunds or sudden usage spikes never cause a cash crunch.

---

## 7. 6-Month Legal & Compliance Launch Checklist

### Phase 0: Day 1 — Before Accepting $1 (Hard Launch Blockers)
- [ ] **Form Florida LLC on Sunbiz.org** ($125) using a commercial Registered Agent.
- [ ] **Obtain IRS EIN** (free) and open a dedicated **DungeonFlux LLC business bank account & credit card**.
- [ ] **Execute Operating Agreement + Founder IP Assignment Agreement** transferring all existing code, assets, and domains to DungeonFlux LLC.
- [ ] **Migrate off `dungeonfluxdnd.com`:** Register clean domain (e.g., `dungeonflux.com` / `playdungeonflux.com`), update `docs/CNAME`, `deploy/demo/compose.yml`, OAuth callbacks, support email, and Stripe descriptor (`DUNGEONFLUX`).
- [ ] **Lock Down Legal Policies (Attorney-Reviewed):** Finalize and remove `noindex`/draft banners from `Terms of Service`, `Privacy Policy` (with full sub-processor list), `Credit Terms` (replace "pot" with "Shared Session Compute Authorization," add $\le \$500$ pilot balance cap, non-transferable, no cash-out), `Refund Policy` (bounded 14-day unused-pack window + defect remedy), and `Content Policy`.
- [ ] **Verify SRD 5.2.1 Attribution & IP Scrub:** Use exact verbatim two-sentence CC-BY-4.0 notice; scrub "Dungeon Master" from UI/copy; add non-SRD monster/setting guardrails to AI system prompts.
- [ ] **Audit AI Provider Configurations:** Confirm **zero** self-hosted `FLUX.1 [dev]`; confirm **Paid/Vertex** Gemini tier (no Free AI Studio); pass **`mip_opt_out=true`** to Deepgram; enable **ZDR** on Groq; confirm **Paid** ElevenLabs tier; verify zero raw audio persistence.
- [ ] **Payments & Geo-Fence:** Launch **Stripe-only** (`DF_PAYPAL_LIVE=false`), enable Stripe Radar, geo-restrict checkout to **US-only (18+)**, and enforce explicit 18+ DOB/attestation at signup.
- [ ] **Register DMCA Designated Agent** at `dmca.copyright.gov` ($6) and publish contact details in ToS.

### Phase 1: Month 1–3 — Pilot Operations & Risk Hygiene
- [ ] **Accounting & Deferred Revenue Setup:** Configure bookkeeping to separate **Deferred Credit Liability** from **Earned Usage Revenue**; set aside 25%–30% of net profit for quarterly IRS estimated taxes (Form 1040-ES).
- [ ] **Stripe Tax / Nexus Monitoring:** Turn on Stripe Tax threshold tracking across all 50 states (no need to register in other states until approaching nexus).
- [ ] **Monitor Chargeback & Dispute Ratios:** Maintain <0.25% dispute rate; audit itemized usage logs and receipt delivery.
- [ ] **PayPal Pre-Approval (Optional):** If users request PayPal, submit written business-model description to PayPal Compliance (`aup@paypal.com`) and wait for written approval before setting `DF_PAYPAL_LIVE=true`.
- [ ] **Measure Real Unit Economics:** Track P50/P95 raw AI cost per session, retry rate, and support minutes per table; calibrate `customer-prices.json` to sustain $\ge 55\%\text{–}65\%$ contribution margin.

### Phase 2: Month 3–6 — Scale, IP Protection & Tax Optimization
- [ ] **File USPTO Trademark Application** for **`DUNGEONFLUX`** in Classes **41 & 42** ($700 USPTO filing fees + attorney search/filing).
- [ ] **Business Insurance:** Obtain **General Liability + Tech E&O / Cyber Liability** policy (~$800–$2,000/yr) once monthly revenue scales.
- [ ] **Calendar Florida Annual Report:** File on Sunbiz before **May 1** ($138.75) to avoid the $400 late fee.
- [ ] **Evaluate S-Corp Election (Form 2553):** Review with CPA if annualized net profit approaches **$75k–$100k+**.
- [ ] **International Expansion Gate (If Desired):** Before opening to EU/UK/Canada, implement GDPR DPA/SCCs, EU VAT/UK VAT collection (via Stripe Tax or a Merchant of Record like Paddle/Lemon Squeezy if switching), and UK Online Safety Act age-assurance review.

---

## 8. Focused Attorney Prep Brief (How to Minimize Legal Fees)

To keep initial Florida business/IP attorney review efficient (target **$2,000–$4,500 fixed/capped fee** instead of $15k+ open-ended hourly billing), send counsel this exact packet—**your existing `docs/legal/` drafts are already 70% of the way there**:

**Documents to Attach:**
1. This planning document (`planning/florida-llc-legal-and-business-plan.md`).
2. Your 5 existing plain-language drafts (`docs/legal/terms/`, `privacy/`, `credits/`, `refunds/`, `content/`).
3. Your proposed `customer-prices.json` and 1-page diagram of the **Shared Session Compute Authorization** flow.

**7 Specific Questions for Your Florida Business/IP Attorney:**
1. **Entity & IP:** Please draft/review our single-member Florida LLC **Operating Agreement** and **Founder IP Assignment Agreement** transferring all pre-formation Rust code, assets, and domains into DungeonFlux LLC.
2. **Domain & Mark:** Confirm our migration off `dungeonfluxdnd.com` and run a knock-out/clearance search for **`DUNGEONFLUX`** in USPTO Classes 41 & 42.
3. **Shared Session Compute Credits (Chapter 560 / FinCEN):** Confirm that our first-party, closed-loop, non-transferable, non-cashable **Shared Session Compute Authorization** model (with a $250–$500 pilot cap and no host withdrawals) avoids Florida Chapter 560 money-transmitter licensing and FinCEN MSB registration.
4. **Refund & Expiry Language:** Finalize the exact **Credit Terms & Refund Policy** (14-day untouched-pack refund window, no expiry on paid credits, 30-day expiry on free promo credits) to comply with Fla. Stat. § 501.95 / § 717.1045 and Stripe's AUP.
5. **SRD 5.2.1 & AI Output Clauses:** Review our verbatim CC-BY-4.0 attribution, non-affiliation disclaimer, user-upload license, and AI-output non-copyrightability / limitation-of-liability / Florida arbitration & venue clauses.
6. **Voice / Biometrics & Age Gate:** Confirm our opt-in mic consent notice (no voiceprints, zero audio retention, `mip_opt_out=true`) adequately mitigates Illinois BIPA / state biometric risk for US-wide 18+ users.
7. **Sales Tax & CST (with CPA):** Confirm pure electronic SaaS exemption under Florida DOR and verify that optional AI narration/STT does not trigger Florida Communications Services Tax (CST).
