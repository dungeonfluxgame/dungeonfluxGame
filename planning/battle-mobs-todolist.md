# Battle Scene Mobs & Creeps Todolist (SRD 5.2.1)

Prioritized 3D battle mob roster covering the bread-and-butter **SRD 5.2.1 (CC-BY-4.0)** enemies for DungeonFlux tactical encounters. All entries are 100% SRD 5.2.1 compliant (zero WotC Product Identity) and match canonical stat block IDs in `assets/battle/data/monsters/`.

> **Asset Standard (per mob — Tripo H3.5 PBR Best Practices):**
> 1. **Concept Art:** FLUX.2 Pro (`768x1408` or `1024x1024`), clean front-facing neutral A-pose, **empty hands** (weapons attach dynamically via `df-rig` sockets), flat shadowless diffused studio lighting on solid neutral backdrop, centered full body filling ~80% of frame, strict visual QA before 3D.
> 2. **3D Mesh:** Tripo H3.5 (`tripo3d/h3.5/image-to-3d`, `geometry_quality: "detailed"`, `texture_quality: "extreme"` / `"detailed"`, `texture_alignment: "original_image"`, `pbr: true`, `face_limit: 50000`) with full 2K WebP PBR maps (`BaseColor` + `NormalGL` + calibrated `ORM` preserving true metals untouched while lifting overly glossy dielectric skin/cloth/bone roughness).
> 3. **Orientation, Rigging & Strict 1-by-1 QA:** Turned to face `+Z` (`development/battle-model-turn.py`), rigged via Meshy (`fal-ai/meshy/rigging`, `skeleton_template: "mixamo"`) at exact SRD height, visually inspected 1-at-a-time from Front (+Z) / Side (+X) / Back (-Z) / 3/4 Hero + PBR channel breakdown (`BaseColor | Roughness | Metallic | Normal`), and mathematically verified through `df_rig::RiggedModel::from_glb` + `party_tests` (all 24 Mixamo bones, exact height, walk/cast retarget <0.5° error, feet planted).

---

## Animation follow-up

- [ ] After combat footwork, review [every grip on both arms](battle-models.md#next-combat-review) for wrist and elbow problems across generated proportions.
- [ ] Check each new rig against the [battle animation TODOs](battle-models.md#battle-animation-todos), including get-up variants and motion database coverage for smooth transitions.

## Top 5 Priority Batch (Completed — Core Battle Starter Pack)

These 5 mobs cover the most common Level 1–5 tabletop encounters across Small (`1.10 m`), Medium (`1.75 m`), and Large (`2.80 m`) silhouettes, share the standard 28-joint Mixamo biped skeleton (reusing all battle clips & all 48 PBR weapons), and are wired into `assets/battle/models/manifest.json`, `assets/battle/vfx/manifest.json`, and Character Studio (`crates/df-battlefield/static/creator.html`).

- [x] **1. `goblin`** — *CR 1/4 · Small (`1.10 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/goblin/goblin-rigged.glb` (`4,308 KB`, `48,190 tris`, 28 joints, 2K WebP PBR `Rough p50=0.66`), fallback `assets/battle/vfx/sprites/goblin.webp`
  - Also covers: `goblin_minion` (CR 1/8), `goblin_boss` (CR 1)
  - Typical loadout: `scimitar`, `shortbow`, `shield`
- [x] **2. `skeleton`** — *CR 1/4 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/skeleton/skeleton-rigged.glb` (`3,910 KB`, `46,000 tris`, 28 joints, 2K WebP PBR `Metal>0.5=53.2%` rusted iron armor vs `0.0` matte ivory bone), fallback `assets/battle/vfx/sprites/skeleton.webp`
  - Typical loadout: `shortsword`, `shortbow`, `shield`
- [x] **3. `zombie`** — *CR 1/4 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/zombie/zombie-rigged.glb` (`3,768 KB`, `48,754 tris`, 28 joints, 2K WebP PBR `Rough p50=0.92`, `Metal>0.5=5.2%` rusted shoulder pauldron), fallback `assets/battle/vfx/sprites/zombie.webp`
  - Typical loadout: unarmed slam / improvised
- [x] **4. `bandit`** — *CR 1/8 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/bandit/bandit-rigged.glb` (`3,462 KB`, `48,758 tris`, 28 joints, 2K WebP PBR `Rough p50=0.72` oiled leather cuirass / matte wool cowl & linen / brass buckle), fallback `assets/battle/vfx/sprites/bandit.webp`
  - Also covers: `bandit_captain` (CR 2), default fallback enemy (`FALLBACK_ENEMY_STATBLOCK`)
  - Typical loadout: `scimitar`, `light_crossbow`, `dagger`
- [x] **5. `ogre`** — *CR 2 · Large (`2.80 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/ogre/ogre-rigged.glb` (`4,292 KB`, `46,532 tris`, 28 joints, 2K WebP PBR `Rough p50=0.84` scarred hide & shaggy fur pelt vs riveted iron bracers/chain), fallback `assets/battle/vfx/sprites/ogre.webp`
  - Typical loadout: `greatclub`, `javelin`

---

## Wave 2 — Realistic Human Baddies Pack (Completed — 5/5 Strict 1-by-1 Extreme 8K->2K PBR QA)

Every human baddie was generated individually following Tripo H3.5 official PBR guidelines (`texture_quality: "extreme"` 8K albedo -> Lanczos 2K WebP PBR, dielectric leather/skin/cloth roughness calibration preserving metallic steel/iron/brass untouched, 4-angle visual QA + PBR channel audit + Meshy Mixamo rigging):

- [x] **6. `cultist`** — *CR 1/8 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/cultist/cultist-rigged.glb` (`3,500 KB`, `49,654 tris`, 28 joints, 8K->2K WebP PBR `Rough p50=0.92`, `Metal>0.5=4.6%` iron medallion/chain vs matte robes & skin), fallback `assets/battle/vfx/sprites/cultist.webp`
  - Also covers: `cultist_fanatic` (CR 2)
- [x] **7. `bandit_captain`** — *CR 2 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/bandit_captain/bandit_captain-rigged.glb` (`3,577 KB`, `48,092 tris`, 28 joints, 8K->2K WebP PBR `Rough p50=0.59` calibrated distressed oxblood leather coat, riveted brigandine, brass buckles & scarred face), fallback `assets/battle/vfx/sprites/bandit_captain.webp`
  - Also covers: `pirate_captain` (CR 6)
- [x] **8. `assassin`** — *CR 8 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/assassin/assassin-rigged.glb` (`3,193 KB`, `48,778 tris`, 28 joints, 8K->2K WebP PBR `Rough p50=0.73`, dielectric black stitched leather separated from `3.7%` gunmetal steel clasps/buckles), fallback `assets/battle/vfx/sprites/assassin.webp`
  - Also covers: `spy` (CR 1), `scout` (CR 1/2)
- [x] **9. `berserker`** — *CR 2 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/berserker/berserker-rigged.glb` (`5,131 KB`, `45,894 tris`, 28 joints, 8K->2K WebP PBR `Rough p50=0.92`, photorealistic scarred matte skin, ash war-paint, shaggy wolf-pelt cloak & forged iron ring harness), fallback `assets/battle/vfx/sprites/berserker.webp`
  - Also covers: `tough` (CR 1/2), `tough_boss` (CR 4)
- [x] **10. `knight`** — *CR 3 · Medium (`1.75 m`) · Mixamo Biped* — **DONE & QA PASSED**
  - Asset: `assets/battle/models/knight/knight-rigged.glb` (`3,927 KB`, `47,426 tris`, 28 joints, 8K->2K WebP PBR `Metal>0.5=67.6%` darkened fluted steel plate & riveted chainmail vs calibrated matte crimson wool tabard & scarred veteran face), fallback `assets/battle/vfx/sprites/knight.webp`
  - Also covers: `guard_captain` (CR 4), `warrior_veteran` (CR 3), `gladiator` (CR 5)

---

## Wave 1B — Remaining Core Biped Mobs (Mixamo Rig + 48 Weapons Ready)

- [ ] **11. `kobold`** — *CR 1/8 · Small (`0.95 m`)* — Draconic-scaled tunnel ambusher with rusted bronze scrap armor, leather harness, and sharp reptilian snout.
- [ ] **12. `hobgoblin_warrior`** — *CR 1/2 · Medium (`1.80 m`)* (also `hobgoblin_captain` CR 3) — Disciplined crimson-and-gunmetal lacquered lamellar infantry soldier.
- [ ] **13. `bugbear_warrior`** — *CR 1 · Medium (`2.15 m`)* (also `bugbear_stalker` CR 3) — Hulking furred goblinoid ambush brute in spiked leather harness and iron pauldrons.
- [ ] **14. `gnoll_warrior`** — *CR 1/2 · Medium (`1.95 m`)* — Savage hyena-headed desert/savanna raider in bone-and-scrap-iron hide armor.
- [ ] **15. `ghoul`** — *CR 1 · Medium (`1.75 m`)* (also `ghast` CR 2) — Gaunt feral crypt stalker with elongated claws, sunken eyes, and shredded burial wrappings.
- [ ] **16. `wight`** — *CR 3 · Medium (`1.80 m`)* — Ancient barrow-lord undead knight in blackened tarnished plate and tattered cloak remnants.
- [ ] **17. `animated_armor`** — *CR 1 · Medium (`1.80 m`)* — Hollow haunted Gothic fluted full plate armor held together by faint arcane ember seams.
- [ ] **18. `sahuagin_warrior`** — *CR 1/2 · Medium (`1.80 m`)* — Deep-sea finned coastal raider with coral-and-bronze harnesses.
- [ ] **19. `minotaur`** — *CR 3 · Large (`2.60 m`)* — Horned labyrinth brute in scarred bronze gladiatorial harness and chained gauntlets.
- [ ] **20. `troll`** — *CR 5 · Large (`2.90 m`)* — Lean elongated regenerating bog horror with moss-mottled warty hide and long clawed arms.
- [ ] **21. `guard`** — *CR 1/8 · Medium (`1.75 m`)* (also `warrior_infantry`) — City watchman in steel kettle-helm, chain hauberk, and tabard.
- [ ] **22. `mage`** — *CR 6 · Medium (`1.75 m`)* (also `archmage` CR 12, `priest` CR 2) — Sinister arcane battle-mage in layered embroidered dark vestments and runic leather belt.
- [ ] **23. `imp`** — *CR 1 · Tiny (`0.60 m`)* (also `quasit`, `dretch`) — Winged fiendish familiar/trickster with barbed tail and obsidian horns.

---

## Wave 2 — Wilderness Beasts, Crawlers, Oozes & Constructs (Non-Biped / Custom Rigs)

- [ ] **20. `wolf`** — *CR 1/4 · Medium* (also `dire_wolf` CR 1 Large, `worg` CR 1/2 Large, `hell_hound` CR 3) — Timber wolf quadruped pack hunter.
- [ ] **21. `giant_rat`** — *CR 1/8 · Small* — Mangy sewer/cellar rodent ambusher.
- [ ] **22. `giant_spider`** — *CR 1 · Large* — Bristled subterranean arachnid ambush predator.
- [ ] **23. `stirge`** — *CR 1/8 · Tiny* — Bat-winged proboscis cave bloodsucker.
- [ ] **24. `brown_bear`** — *CR 1 · Large* (also `black_bear` CR 1/2, `boar` CR 1/4) — Heavy woodland beast.
- [ ] **25. `mimic`** — *CR 2 · Medium* — Iron-bound oak treasure chest split open with jagged teeth and glistening violet tongue.
- [ ] **26. `gelatinous_cube`** — *CR 2 · Large* (also `gray_ooze`, `black_pudding`) — Translucent acidic dungeon cube suspending corroded swords and skulls.
- [ ] **27. `gargoyle`** — *CR 2 · Medium* — Weathered basalt-stone winged cathedral guardian.
- [ ] **28. `shadow`** — *CR 1/2 · Medium* (also `specter` CR 1, `ghost` CR 4) — Incorporeal smoky-black umbral silhouette with glowing pale eyes.

---

## Wave 3 — Tier 2–3 Iconic Elites & Bosses

- [ ] **29. `basilisk`** — *CR 3 · Medium* — Eight-legged stone-scaled petrifying reptile.
- [ ] **30. `manticore`** — *CR 3 · Large* — Winged lion-bodied, spike-tailed monstrosity.
- [ ] **31. `harpy`** — *CR 1 · Medium* — Feathered cliff-dwelling winged predator.
- [ ] **32. `fire_elemental`** / **`earth_elemental`** — *CR 5 · Large* — Elemental guardians.
- [ ] **33. `young_red_dragon`** / **`young_black_dragon`** — *CR 7–10 · Large* — Flagship campaign dragon boss.
- [ ] **34. `flesh_golem`** / **`iron_golem`** — *CR 5 / 16 · Medium / Large* — Construct bosses.
- [ ] **35. `lich`** / **`vampire`** — *CR 13–21 · Medium* — High-tier undead campaign villains.
