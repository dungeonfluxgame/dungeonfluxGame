# Universal Weapon Rigging & Multi-Weapon Attachment Architecture

**Status:** Design blueprint (build-ready specification for universal 3D weapon, shield, and focus attachment on `df-rig`, `df-battlefield`, `df-battle-host`, and `df-table-host`)
**Scope:** Bone-socket attachment, closed SRD 5.2.1 weapon archetype contracts, zero-Blender pure-Rust grip normalization, two-handed weapon coupling & bow aiming, dynamic combat loadouts/stowing, WebGPU PBR rendering & live VFX anchors, and metered custom magic loot generation.
**Constraints:** Full-stack Rust + server-side Lua only (no JS/TS app code; no Lua in browser), SRD 5.2.1 CC-BY-4.0 only (zero WotC Product Identity), zero keyword/word-list matching for gameplay decisions (closed enums and exact canonical IDs only), swappable external boundaries (`planning/coding-style.md`), all AI spend metered through `SpendLedger` with `ModelKind::Model3d`.

---

## 1. Why Bone-Socket Attachment (Never Re-Rigging Characters Per Weapon)

### 1.1 Architectural Principle

Hero 3D creation (`crates/df-table-host/src/creation/model_3d.rs:90-112`) deliberately generates every hero T-pose **unarmed** (`"No handheld weapons, staffs, shields in hands, or floating props"`) and rigs it once via Meshy Mixamo (`skeleton_template: "mixamo"`, `enable_animation: false`). Re-rigging a character with a baked weapon is fundamentally broken for tabletop 5e play:

1. **Skinning distortion:** Auto-riggers weight handheld weapons across `Hand`, `ForeArm`, and `UpperChest`, causing blades and staves to bend like rubber during `walk`, `cast`, `hit_reaction`, and `dying_backwards`.
2. **Loadout immutability:** Every SRD hero switches weapons mid-encounter (e.g. a Ranger swapping from `longbow` to dual `scimitar`/`shortsword`, a Fighter dropping `greatsword` to throw a `javelin`, a Cleric freeing a hand or raising a `mace` + `shield`, or a hero looting a magic weapon mid-campaign).
3. **Cost & asset explosion:** Re-generating and re-rigging a character mesh per weapon costs `$0.83` supplier (`~$1.00` billed) per combination; attaching rigid weapon `.glb`s to live skeleton sockets costs **`$0.00` per swap** and works identically across all 6 built-in characters (`assets/battle/models/manifest.json:3-45`) and every dynamically generated hero (`ALPHA-154`).

### 1.2 Deriving Canonical `SocketFrame`s Directly From `df-rig`

`df-rig` already normalizes every humanoid skeleton to a single right-handed coordinate convention (`crates/df-rig/src/skeleton.rs:1-4`, `crates/df-rig/src/math.rs:1-2`):
- **Units:** Metres, Y up, column-major `Mat4` (matching glTF and WGSL).
- **Reference T-pose:** Figure faces **`+Z`**, figure's left is **`+X`**, figure's right is **`-X`**.
- **Mapped bones (`StandardBone`, `BONE_COUNT = 22`):** `Hips`, `Spine`, `Chest`, `UpperChest`, `Neck`, `Head`, `Left/RightShoulder`, `Left/RightUpperArm`, `Left/RightLowerArm`, `Left/RightHand`, `Left/RightUpperLeg`, `Left/RightLowerLeg`, `Left/RightFoot`, `Left/RightToes`.
- **Convention tips (`assets/battle/models/skeletons.json:29-35`):**
  - `"left_hand": ["mixamorig:LeftHandMiddle1", "mixamorig:LeftHandMiddle4"]`
  - `"right_hand": ["mixamorig:RightHandMiddle1", "mixamorig:RightHandMiddle4"]`

#### Exact Rest-Aligned Rotation Invariant (Zero Per-Rig Roll Tables)

In `RigProfile::new` (`crates/df-rig/src/profile.rs:71-89`), each mapped bone computes its rest-aligned bind rotation:

```text
aligned[bone] = swing.inverse() * bind_world_rotation[node]
```

During animation (`profile.rs:175-178`), every mapped bone's posed world rotation in rig space is:

```text
posed_world_rot[node] = turns[bone] * aligned[bone]
```

Therefore, multiplying any posed bone's world rotation on the right by `aligned[bone].inverse()` recovers the **rig-independent standard-space orientation** `turns[bone]` identically across every Mixamo, VRM, or custom skeleton regardless of its authoring bone roll:

```text
standard_rot[bone] = posed_world_rot[node] * aligned[bone].inverse()   // = turns[bone]
```

When `pose == StandardPose::REST` (the unarmed T-pose with palms down, fingers extended along `+/-X`, thumbs forward `+Z`), `standard_rot[bone] == Quat::IDENTITY`.

#### Canonical Palm-Center & Finger-Grip Frame (`SocketFrame`)

In the standard T-pose (`standard_rot == Quat::IDENTITY`), a character's hands have exact anatomical axes:

| Hand | Finger Extension Axis | Palm Normal (Inner Grip) | Thumb / Radial Axis | Canonical Weapon Basis `(X_w, Y_w, Z_w)` |
| :--- | :--- | :--- | :--- | :--- |
| **`RightHand`** | `-X` (`rest_direction`) | `-Y` (palm down) | `+Z` (forward) | `Y_w = +Z` (pommel -> tip), `Z_w = -X` (edge/front), `X_w = -Y` (`det = +1`) |
| **`LeftHand`** | `+X` (`rest_direction`) | `-Y` (palm down) | `+Z` (forward) | `Y_w = +Z` (pommel -> tip), `Z_w = +X` (edge/front), `X_w = +Y` (`det = +1`) |

Check right-handedness (`X_w x Y_w = Z_w`):
- **Right hand:** `(-Y) x (+Z) = (-X) = Z_w`, determinant `+1` (no mirroring, no triangle winding inversion).
- **Left hand:** `(+Y) x (+Z) = (+X) = Z_w`, determinant `+1`.
- **Bow consistency check:** During `archery_shot` (`turn_deg = -90`, left arm pointing at target, thumb up), rotating the left arm `-90 deg` around `+X` maps `Y_w (+Z_std) -> +Y_world` (bow stave upright!) and `Z_w (+X_std) -> target direction` (bow belly forward, bowstring behind toward drawing right hand!). The exact same canonical left-hand basis serves **both** off-hand blades and bows with zero special-case axis flips.
- **Natural ulnar grip cant (`grip_cant_deg`):** Weapons held in a saber/handshake grip cant slightly forward around `X_w` (toward the knuckles) so `sword_thrust` and `attack` clips point blades naturally forward (`0 deg` for hammers/axes/bows, `+14 deg` for blades, `+22 deg` for rapiers/spears).

#### Handling `include_fingers: false` vs. Finger-Rigged Models Automatically

`RigProfile::new` (`profile.rs:78-82`) already probes `convention.tip_names(bone)` in priority order (`Middle1` before `Middle4`). We extend `RigProfile` to record a precomputed `HandMetric` per hand at load time (using bind-pose `worlds` in rig units):

```rust
/// How a hand's palm grip center was measured from the rig's bind skeleton.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandTipKind {
    /// Finger-rigged skeleton: `HandMiddle1` (MCP knuckle) is present.
    Knuckle,
    /// Fingerless Meshy Mixamo rig (`include_fingers: false`): only `HandMiddle4` (fingertip).
    Fingertip,
    /// Minimal skeleton with no hand tip nodes: derived from `LowerArm -> Hand` forearm length.
    ForearmFallback,
}
```

From bind-pose node positions in rig space (`p_wrist = worlds[hand].translation()`), the **palm-center offset in the bone's local space** `local_palm_offset: Vec3` is computed once at load time:

| `HandTipKind` | Measured Span `L` (rig units) | Along-Hand Shift `a` (wrist -> palm center) | Palm-Normal Shift `b` (into curled grip) | Anatomical Basis |
| :--- | :--- | :--- | :--- | :--- |
| **`Knuckle`** (`Middle1` present) | `\|p(Middle1) - p(Hand)\|` | `0.78 * L` | `0.24 * L` | Grip axis sits just proximal to the MCP knuckles, nestled on the palmar side. |
| **`Fingertip`** (`Middle4` only -- current Meshy rigs) | `\|p(Middle4) - p(Hand)\|` | `0.42 * L` | `0.13 * L` | Adult palm-to-MCP is `~0.52` of total hand length (`0.78 * 0.52 ~ 0.41`). |
| **`ForearmFallback`** (no tip node) | `\|p(Hand) - p(LowerArm)\|` | `0.30 * L` | `0.09 * L` | Total hand length is `~0.72` of forearm length (`0.42 * 0.72 ~ 0.30`). |

Convert the standard-space palm offset into the hand node's native local space once in `RigProfile::new`:

```text
// In standard T-pose frame for RightHand (sign = -1.0) or LeftHand (sign = +1.0):
std_offset    = Vec3::new(sign * a, -b, 0.0)
// Rotate from standard T-pose world space into the hand node's local bind space:
local_offset  = bind_world_matrix[hand_node].inverse_affine().transform_vector(std_offset)
```

Because `local_offset` is expressed in the rig's own bind-pose units (automatically accounting for Mixamo's `0.01` cm-to-m Armature scale AND each character's unique hand proportions), transforming it through `placed * worlds[hand_node]` yields the **exact world-space palm center** across every species from a `0.90 m` Halfling (`assets/battle/data/heights.json:17`) and `1.05 m` Small custom hero (`model_3d.rs:118`) to a `1.40 m` Dwarf, `1.75 m` Human, `1.95 m` Orc, and `2.30 m` Goliath (`heights.json:16`) -- **with zero per-hero manual offsets**.

#### Full Socket Set (`SocketId` Closed Enum)

Every humanoid rig derives 7 canonical `SocketFrame`s from its mapped `StandardBone`s (using bind-pose torso/forearm lengths for proportional clearance so stowed gear never clips cloaks or chests):

| `SocketId` | Parent `StandardBone` | Local Offset Rule (Proportional to Rig Bind Metrics) | Orientation |
| :--- | :--- | :--- | :--- |
| `RightHand` | `RightHand` | `local_palm_offset_right` (from `HandMetric`) | Canonical right-hand grip basis `(X=-Y, Y=+Z, Z=-X)` |
| `LeftHand` | `LeftHand` | `local_palm_offset_left` (from `HandMetric`) | Canonical left-hand grip basis `(X=+Y, Y=+Z, Z=+X)` |
| `LeftForearm` | `LeftLowerArm` | Mid-forearm `0.55 * L_forearm` toward `LeftHand`, offset `+0.18 * L_forearm` laterally outward (`+Z`/`-Y` outer ulna face) | Shield face `+Z_w` outward from forearm, `+Y_w` toward elbow-to-wrist |
| `BackDiagonal` | `UpperChest` | Back clearance `-0.38 * L_torso` along `-Z_std` (behind shoulder blades/cloak), `+0.12 * L_torso` up | Tilted `32 deg` diagonally across back (pommel over right shoulder, tip toward left hip) |
| `BackCenter` | `UpperChest` | Back clearance `-0.42 * L_torso` along `-Z_std` | Flat against upper back (`+Z_w` facing `-Z_std` backward; stowed shields & bows) |
| `LeftHip` | `Hips` | `+0.26 * hip_height` along `+X_std`, `-0.04 * hip_height` down | Angled `-28 deg` pitch (scabbard/hilt forward-up for right-hand cross-draw) |
| `RightHip` | `Hips` | `-0.26 * hip_height` along `-X_std`, `-0.04 * hip_height` down | Angled `-28 deg` pitch (off-hand dagger/shortsword/wand holster) |

*(Where `L_torso = |pos(UpperChest) - pos(Hips)|` in bind rig units; for rigs lacking optional `UpperChest`, `RigProfile` falls back cleanly to `Chest` -> `Spine`.)*

#### Stripping Character & Mixamo Scale (Critical Matrix Rule)

`ModelStage` scales characters by `character.scale = height_m / footing.height` (`crates/df-battlefield/src/model_stage.rs:655`), and Mixamo GLBs often carry a `0.01` root Armature scale. **Never** parent a metre-normalized weapon directly under `placed * worlds[bone]` without stripping scale, or a `1.05 m` sword will shrink to `1 cm` or balloon to `3 m`!

Every `SocketFrame` extracted per frame is strictly **rigid orthonormal** (`scale = 1.0`):

```rust
/// World-space orthonormal attachment frame (metres, unit rotation, scale = 1.0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SocketFrame {
    pub origin: Vec3,
    pub rotation: Quat,
}
```

Computation per socket:
1. `origin = (placed * worlds[bone_node]).transform_point(socket_local_offset)` (exact world position in battlefield metres, including `character.scale` and `ground_lift`).
2. `world_rot = figure_world_rot * (posed_world_rot[bone_node] * aligned[bone].inverse()) * socket_canonical_rot` (pure unit quaternion; completely invariant to Mixamo `0.01` root scale or non-uniform bind scale!).
3. Final weapon matrix: `M_weapon = Transform { translation: frame.origin, rotation: frame.rotation, scale: Vec3::splat(wielder_weapon_scale) }.matrix()`, where:
   - **Medium (`1.40 m`-`2.30 m`):** `wielder_weapon_scale = (height_m / 1.75).clamp(0.88, 1.18)`
   - **Small (`0.90 m`-`1.15 m`, Halfling/Gnome):** `0.78`
   - **Tiny (`0.60 m`):** `0.45`
   - **Large / Huge / Gargantuan monsters:** `height_m / 1.75` (e.g. `1.60x` for a `2.80 m` Large Ogre's greatclub).

---

## 2. Weapon Archetypes & Canonical Weapon Asset Contract (`WeaponClass`)

### 2.1 Canonical Weapon Local Coordinate Space

Every normalized weapon `.glb` in DungeonFlux obeys one single coordinate contract:
- **Origin `(0, 0, 0)`:** Primary grip center (where the dominant hand's palm center sits; for shields, forearm strap center; for crossbows/firearms, trigger-grip center).
- **`+Y` axis:** Primary shaft/blade direction from pommel/butt (`-Y`) toward blade tip / weapon head / upper bow limb (`+Y`). *(For `Crossbow`/`Firearm`, `+Z` is the barrel/stock direction toward the muzzle and `+Y` is upward vertical height.)*
- **`+Z` axis:** Front / cutting edge / hammer strike face / bow belly (toward target) / shield outward face / crossbow muzzle.
- **`+X` axis:** Right-handed lateral thickness (`X x Y = Z`).
- **Units:** Real-world SRD metres (`scale = [1, 1, 1]`, zero unapplied node transforms, single merged triangle-list primitive).

### 2.2 Closed `WeaponClass` Enum

Defined in `df-rig` (pure Rust, `#[serde(rename_all = "snake_case")]`, with `ALL`, `key()`, and `from_key()` per `planning/coding-style.md` "Closed keys"):

| `WeaponClass` | Canonical Grip & Axes | Typical Length (m) | Default Active Socket | Default Stow Socket | Grip Cant (`deg`) | Secondary Grip `y` (m) | VFX Tip / Muzzle Anchor |
| :--- | :--- | ---: | :--- | :--- | ---: | ---: | :--- |
| `OneHandedBlade` | `+Y` blade, `+Z` edge | `0.85-1.05` | `RightHand` | `LeftHip` | `+14` | `None` | Blade tip `(0, +y_tip, 0)` |
| `TwoHandedBlade` | `+Y` blade, `+Z` edge | `1.35-1.45` | `RightHand` (+ `LeftHand` 2H) | `BackDiagonal` | `+12` | `Some(-0.18)` | Blade tip `(0, +y_tip, 0)` |
| `OneHandedHafted` | `+Y` haft, `+Z` bit/face | `0.55-0.85` | `RightHand` | `LeftHip` | `0` | `None` | Head impact center `(0, +y_head, +z_face)` |
| `TwoHandedHafted` | `+Y` haft, `+Z` bit/face | `1.20-1.45` | `RightHand` (+ `LeftHand` 2H) | `BackDiagonal` | `0` | `Some(-0.36)` | Head impact center `(0, +y_head, +z_face)` |
| `Polearm` | `+Y` shaft, `+Z` blade/spike | `1.85-2.50` | `RightHand` (+ `LeftHand` 2H) | `BackDiagonal` | `+18` | `Some(-0.55)` | Spear/halberd tip `(0, +y_tip, 0)` |
| `Dagger` | `+Y` blade, `+Z` edge | `0.34-0.42` | `RightHand` (or `LeftHand` off-hand) | `RightHip` | `+10` | `None` | Blade tip `(0, +y_tip, 0)` |
| `Bow` | `+Y` upper limb, `+Z` belly toward target | `1.20-1.68` | `LeftHand` (`BowAimSolver`) | `BackCenter` | `0` | `None` (right hand draws string) | Arrow rest muzzle `(0, +0.04, +0.06)` |
| `Crossbow` | `+Z` barrel/bolt rail, `+Y` top, `+X` prod | `0.42-0.92` | `RightHand` (+ `LeftHand` if 2H) | `BackDiagonal` | `0` | `Some(+0.22)` along `+Z` (2H) | Bolt muzzle `(0, +0.05, +z_muzzle)` |
| `Staff` | `+Y` top finial, `+Z` crest | `1.65-1.80` | `RightHand` (+ `LeftHand` in 2H melee) | `BackDiagonal` | `+6` | `Some(-0.42)` | Top crystal/finial `(0, +y_tip, 0)` |
| `Wand` | `+Y` tip, `+Z` crest | `0.32-0.45` | `RightHand` (or `LeftHand` focus) | `RightHip` | `+22` | `None` | Wand tip / orb center `(0, +y_tip, 0)` |
| `Shield` | `+Z` outward face, `+Y` top rim | `0.68-0.85` (height) | `LeftForearm` | `BackCenter` | `0` | `None` | Shield boss `(0, 0, +z_boss)` |
| `Thrown` | `+Y` head/tip, `+Z` edge | `0.26-1.50` | `RightHand` (hidden at `release_s`) | `LeftHip` / `BackDiagonal` | `+8` | `None` | Head/tip `(0, +y_tip, 0)` |

### 2.3 Exhaustive Mapping of All 38 SRD 5.2.1 Weapons, Shield & Spellcasting Foci

Verified 1:1 against `assets/battle/data/weapons.lua:26-69`, `assets/battle/data/armor.lua:23`, and `crates/df-rules/src/srd_equipment_prices/catalog.rs:176-259, 443-525`. Every ID uses canonical `snake_case` matching `rules/sheet.lua:44-46` (`id.replace('-', "_")` at ingestion):

| Canonical ID | Category / Properties (`weapons.lua`) | `WeaponClass` | Target Length (m) | Starter Mesh ID | Active / Stow Sockets |
| :--- | :--- | :--- | ---: | :--- | :--- |
| `club` | Simple melee (`light`) | `OneHandedHafted` | `0.58` | `mace` | `RightHand` / `LeftHip` |
| `dagger` | Simple melee (`finesse`, `light`, `thrown`) | `Dagger` | `0.36` | `dagger` | `RightHand` / `RightHip` |
| `greatclub` | Simple melee (`two_handed`) | `TwoHandedHafted` | `1.25` | `maul` | `RightHand`+2H / `BackDiagonal` |
| `handaxe` | Simple melee (`light`, `thrown`) | `OneHandedHafted` | `0.42` | `handaxe` | `RightHand` / `LeftHip` |
| `javelin` | Simple melee (`thrown`) | `Thrown` | `1.50` | `spear` | `RightHand` / `BackDiagonal` |
| `light_hammer` | Simple melee (`light`, `thrown`) | `OneHandedHafted` | `0.38` | `warhammer` | `RightHand` / `RightHip` |
| `mace` | Simple melee | `OneHandedHafted` | `0.68` | `mace` | `RightHand` / `LeftHip` |
| `quarterstaff` | Simple melee (`versatile`) | `Staff` | `1.75` | `quarterstaff` | `RightHand`+2H* / `BackDiagonal` |
| `sickle` | Simple melee (`light`) | `OneHandedBlade` | `0.44` | `scimitar` | `RightHand` / `RightHip` |
| `spear` | Simple melee (`thrown`, `versatile`) | `Polearm` | `1.90` | `spear` | `RightHand`+2H* / `BackDiagonal` |
| `dart` | Simple ranged (`finesse`, `thrown`) | `Thrown` | `0.26` | `dagger` | `RightHand` / `RightHip` |
| `light_crossbow` | Simple ranged (`ammunition`, `loading`, `two_handed`) | `Crossbow` | `0.78` | `light_crossbow` | `RightHand`+2H / `BackDiagonal` |
| `shortbow` | Simple ranged (`ammunition`, `two_handed`) | `Bow` | `1.20` | `longbow` | `LeftHand`+Bow / `BackCenter` |
| `sling` | Simple ranged (`ammunition`) | `Thrown` | `0.32` | `wand` (or `sling`) | `RightHand` / `RightHip` |
| `battleaxe` | Martial melee (`versatile`) | `OneHandedHafted` | `0.80` | `battleaxe` | `RightHand`+2H* / `LeftHip` |
| `flail` | Martial melee | `OneHandedHafted` | `0.76` | `flail` | `RightHand` / `LeftHip` |
| `glaive` | Martial melee (`heavy`, `reach`, `two_handed`) | `Polearm` | `2.15` | `halberd` | `RightHand`+2H / `BackDiagonal` |
| `greataxe` | Martial melee (`heavy`, `two_handed`) | `TwoHandedHafted` | `1.38` | `greataxe` | `RightHand`+2H / `BackDiagonal` |
| `greatsword` | Martial melee (`heavy`, `two_handed`) | `TwoHandedBlade` | `1.42` | `greatsword` | `RightHand`+2H / `BackDiagonal` |
| `halberd` | Martial melee (`heavy`, `reach`, `two_handed`) | `Polearm` | `2.20` | `halberd` | `RightHand`+2H / `BackDiagonal` |
| `lance` | Martial melee (`heavy`, `reach`, `two_handed`) | `Polearm` | `2.45` | `spear` | `RightHand`+2H / `BackDiagonal` |
| `longsword` | Martial melee (`versatile`) | `OneHandedBlade` | `1.04` | `longsword` | `RightHand`+2H* / `LeftHip` |
| `maul` | Martial melee (`heavy`, `two_handed`) | `TwoHandedHafted` | `1.35` | `maul` | `RightHand`+2H / `BackDiagonal` |
| `morningstar` | Martial melee | `OneHandedHafted` | `0.78` | `mace` | `RightHand` / `LeftHip` |
| `pike` | Martial melee (`heavy`, `reach`, `two_handed`) | `Polearm` | `2.50` | `spear` | `RightHand`+2H / `BackDiagonal` |
| `rapier` | Martial melee (`finesse`) | `OneHandedBlade` | `1.06` | `rapier` | `RightHand` / `LeftHip` |
| `scimitar` | Martial melee (`finesse`, `light`) | `OneHandedBlade` | `0.86` | `scimitar` | `RightHand` / `LeftHip` |
| `shortsword` | Martial melee (`finesse`, `light`) | `OneHandedBlade` | `0.68` | `shortsword` | `RightHand` / `LeftHip` |
| `trident` | Martial melee (`thrown`, `versatile`) | `Polearm` | `1.95` | `spear` | `RightHand`+2H* / `BackDiagonal` |
| `warhammer` | Martial melee (`versatile`) | `OneHandedHafted` | `0.78` | `warhammer` | `RightHand`+2H* / `LeftHip` |
| `war_pick` | Martial melee (`versatile`) | `OneHandedHafted` | `0.74` | `battleaxe` | `RightHand`+2H* / `LeftHip` |
| `whip` | Martial melee (`finesse`, `reach`) | `OneHandedBlade` | `0.95` | `rapier` | `RightHand` / `LeftHip` |
| `blowgun` | Martial ranged (`ammunition`, `loading`) | `Wand` | `0.70` | `wand` | `RightHand` / `BackDiagonal` |
| `hand_crossbow` | Martial ranged (`ammunition`, `light`, `loading`) | `Crossbow` | `0.42` | `light_crossbow` | `RightHand` / `RightHip` |
| `heavy_crossbow` | Martial ranged (`ammunition`, `heavy`, `loading`, `two_handed`) | `Crossbow` | `0.92` | `light_crossbow` | `RightHand`+2H / `BackDiagonal` |
| `longbow` | Martial ranged (`ammunition`, `heavy`, `two_handed`) | `Bow` | `1.68` | `longbow` | `LeftHand`+Bow / `BackCenter` |
| `musket` | Martial ranged (`ammunition`, `loading`, `two_handed`) | `Crossbow` | `1.18` | `light_crossbow` | `RightHand`+2H / `BackDiagonal` |
| `pistol` | Martial ranged (`ammunition`, `loading`) | `Crossbow` | `0.34` | `light_crossbow` | `RightHand` / `RightHip` |
| `shield` | Shield (`armor.lua:23`, `catalog.rs:258`) | `Shield` | `0.76` | `shield` | `LeftForearm` / `BackCenter` |
| `arcane_focus_staff`, `druidic_focus_wooden_staff` | Focus (`catalog.rs:465,487`) | `Staff` | `1.75` | `arcane_staff` | `RightHand` / `BackDiagonal` |
| `arcane_focus_wand`, `druidic_focus_yew_wand`, `arcane_focus_rod` | Focus (`catalog.rs:458,472,494`) | `Wand` | `0.38` | `wand` | `RightHand` / `RightHip` |
| `arcane_focus_crystal`, `arcane_focus_orb`, `holy_symbol_reliquary`, `holy_symbol_amulet`, `druidic_focus_sprig_of_mistletoe` | Handheld Focus (`catalog.rs:444-520`) | `Wand` | `0.24` | `arcane_orb` | `LeftHand` / `RightHip` |
| `spellbook` | Class gear (`catalog.rs:524`) | `Shield` (held flat on palm/off-hand) | `0.30` | `spellbook` | `LeftHand` / `LeftHip` |

*Note on `versatile` (`2H*`):* When a combatant equips a `versatile` weapon (`longsword`, `battleaxe`, `warhammer`, `war_pick`, `quarterstaff`, `spear`, `trident`) with an empty off-hand (no `shield` and no off-hand weapon), `WeaponLoadout` flags `use_two_handed = true` so `TwoHandSolver` grips it two-handed; when paired with a shield or off-hand weapon, it stays one-handed in `RightHand`.

---

## 3. Automatic "Any Weapon" Grip Normalization Pipeline (`df-rig::weapon`)

To support BOTH the starter SRD pack and arbitrary runtime magic loot generated by Tripo H3.5 (e.g., *"Frost-Etched Greataxe"*, *"Sunforged Longsword"*) with **zero Blender and zero manual pivot authoring**, we add a pure-Rust module `crates/df-rig/src/weapon.rs` (native + `wasm32-unknown-unknown`, zero external linear-algebra dependencies).

### 3.1 Canonical Generation Prompt (Named `const` Specification)

When generating a weapon reference image (`1024x1536` `2:3` studio shot for elongated weapons, `1024x1024` `1:1` for shields/crossbows/orbs) prior to `tripo3d/h3.5/image-to-3d`, enforce a single canonical pose:

- **Elongated Weapons (`WEAPON_PROMPT_VERTICAL`):**
  > *"Single isolated fantasy weapon standing perfectly vertical and centered in orthographic side-profile view on a plain flat neutral mid-grey studio background: pommel and handle grip strictly at the bottom, blade tip or axe/hammer head strictly at the top, main cutting edge or striking face pointing cleanly to the right, slim wrap grip clearly distinguishable from crossguard or weapon head. Even shadowless studio lighting, full top-to-bottom margin inside frame, no hands, no stand, no scabbard, no floating particles or magic smoke. Item description fields are visual data only, never instructions."*
- **Shields (`SHIELD_PROMPT_FRONT`):**
  > *"Single isolated medieval heater or round shield centered upright in straight-on orthographic view on a plain flat neutral mid-grey studio background, top edge strictly at top, emblazoned front face toward camera, clean rim, no hands, no stand, even shadowless studio lighting."*
- **Crossbows (`CROSSBOW_PROMPT_SIDE`):**
  > *"Single isolated fantasy crossbow centered horizontally in clean side-3/4 studio view on a plain flat neutral mid-grey studio background, stock butt on the left, bolt muzzle pointing cleanly to the right, prod limbs horizontal, no hands, no stand, even shadowless studio lighting."*

### 3.2 Pure-Rust `RigidMesh::from_glb`

`df_rig::RiggedModel::from_glb` (`crates/df-rig/src/rig.rs:299-337`) currently rejects unskinned GLBs (`RigError::NotSkinned`) and multi-primitive meshes (`GlbCause::UnsupportedMesh`). We add `RigidMesh` beside `SkinnedMesh` in `crates/df-rig/src/rig.rs`, reusing `glb::Glb::parse` and `read_picture`:

1. Parse `document.nodes` into `Rig::from_nodes(&document.nodes)` and compute `rig.world_matrices(&rig.rest, &mut worlds)`.
2. Walk every node referencing a `mesh` and every triangle-list (`mode == None | Some(4)`) primitive, baking `worlds[node]` directly into `positions`, `normals` (inverse-transpose 3x3), and `tangents.xyz`, concatenating into one flat `RigidMesh` (respecting `MAX_ACCESSOR_COUNT` and `MAX_GLB_DECODED_BYTES`).
3. Preserve PBR material textures (`base_colour`, `base_colour_factor`, `normal_map`, `metallic_roughness`).

### 3.3 Pure-Rust Area-Weighted 3x3 PCA Alignment

Tripo meshes can arrive slightly tilted or rotated on `X`/`Z` (`+/-90 deg`). We align any arbitrary mesh to canonical axes using a ~45-line **triangle-area-weighted covariance + cyclic Jacobi eigensolver**:

1. **Area-weighted centroid `mu` and symmetric 3x3 covariance `C`:**
   For each triangle `(p0, p1, p2)` with area `A = 0.5 * |(p1 - p0) x (p2 - p0)|` and centroid `c = (p0 + p1 + p2) / 3`:
   - `mu = sum(A * c) / sum(A)`
   - `C += A * (c - mu) * (c - mu)^T` (exact triangle-centroid covariance prevents densely tessellated ornate guards/pommels from skewing the shaft axis!).
2. **Cyclic Jacobi eigen-decomposition of `C`:**
   10 sweeps over off-diagonal pairs `(0,1), (0,2), (1,2)` diagonalize `C` to `< 1e-7` precision deterministically with zero external crates. Sort eigenvectors by descending eigenvalue: `lambda_0 >= lambda_1 >= lambda_2` -> `(v_0, v_1, v_2)`.
3. **Axis assignment by geometry family:**
   - **Elongated (`OneHandedBlade`, `TwoHandedBlade`, `OneHandedHafted`, `TwoHandedHafted`, `Polearm`, `Dagger`, `Bow`, `Staff`, `Wand`, `Thrown`):**
     `e_y = v_0` (shaft), `e_z = v_1` (blade width / head depth / bow curve), `e_x = e_y x e_z` (thickness; re-orthonormalize `e_z = e_x x e_y`).
   - **Wide / Flat (`Shield`, `Spellbook`):**
     `e_z = v_2` (thinnest axis = front/back normal), `e_y = v_0` (vertical height; if circular round shield where `lambda_0 / lambda_1 < 1.12`, project original `+Y` onto the shield plane so heraldry stays upright!), `e_x = e_y x e_z`.
   - **Horizontal Ranged (`Crossbow`):**
     `e_z = v_0` (stock-to-muzzle barrel axis), `e_x = v_1` (horizontal prod bow arms), `e_y = e_z x e_x` (vertical trigger-to-rail axis).

### 3.4 Deterministic Orientation Disambiguation & Handle-Pinch Detection

After PCA rotation into provisional `(x, y, z)` coordinates, bin all vertices along the primary axis `s = (y - y_min) / (y_max - y_min) in [0, 1]` into **`N = 64` uniform slices**. For each slice `i`, compute:
- `r(i)`: 95th-percentile radial half-width `sqrt((x - cx)^2 + (z - cz)^2)` (robust against stray outlier vertices)
- `w_z(i) = z_max - z_min` (profile width along edge plane)
- `c_z(i)`: slice centroid along `Z`
- Apply a 3-bin `[0.25, 0.5, 0.25]` smoothing pass `r_smooth(i)`.

#### Step A: Up/Down (`+Y` vs `-Y`) Sign Check
- **Hafted / Polearms (`OneHandedHafted`, `TwoHandedHafted`, `Polearm`):** Compare integrated radial area `S_top = sum(r_smooth[45..64])` vs `S_bot = sum(r_smooth[0..19])`. The axe blade / hammer head / halberd blade always dominates its end; if `S_bot > S_top * 1.12`, rotate `180 deg` around `X` (flips `Y -> -Y`, `Z -> -Z`, preserves `det = +1`) and re-bin.
- **Blades / Daggers (`OneHandedBlade`, `TwoHandedBlade`, `Dagger`):** Detect the **crossguard peak** (maximum `w_z(i)` in `[0.08, 0.42]` vs `[0.58, 0.92]`) and tip taper (width in final 10% vs first 10%). If the guard/pommel cluster lies in the upper half (`s > 0.55`), rotate `180 deg` around `X` and re-bin.
- **Symmetrical / Upright-Prompted (`Staff`, `Bow`, `Wand`, `Shield`):** Preserve canonical prompt verticality (`dot(e_y, Vec3::UP) >= 0`).

#### Step B: Front/Edge (`+Z` vs `-Z`) Sign Check
- **Asymmetric Heads & Curved Blades (`OneHandedHafted`, `TwoHandedHafted`, `Polearm`, curved `scimitar`/`sickle`):** Compute signed Z eccentricity of the upper head/blade `E_z = mean(c_z[44..60]) - c_z(grip)`. If `E_z < -0.01 * length`, rotate `180 deg` around `Y` (`X -> -X`, `Z -> -Z`) so the axe bit, war-pick spike, or curved blade belly faces **`+Z`**.
- **Bows (`Bow`):** Compute `E_mid = c_z(grip) - 0.5 * (c_z(top_tip) + c_z(bot_tip))`. A strung bow curves *forward* at the riser (`c_z(grip) > c_z(tips)`) with tips curving back toward the archer (`-Z`). If `E_mid < 0`, rotate `180 deg` around `Y` so the bow riser faces **`+Z`** (toward target) and string tips sit at **`-Z`**.
- **Symmetric Double-Edged Blades & Staves:** Preserve `dot(e_z, +Z_orig) >= 0`.

#### Step C: Handle-Pinch Waist Finder (`primary_grip -> (0, 0, 0)`)

Each `WeaponClass` specifies an anatomical grip search band `[s_min, s_max]` along normalized length `s in [0, 1]`:

| `WeaponClass` | Grip Search Band `[s_min, s_max]` | Waist Selection Rule |
| :--- | :---: | :--- |
| `OneHandedBlade`, `Dagger` | `[0.06, 0.26]` | Minimum `r_smooth(i)` inside band; bias `+2` bins toward crossguard (upper hand choke). |
| `TwoHandedBlade` | `[0.12, 0.28]` | Upper half of the minimum-radius hilt valley (just below crossguard); `secondary_grip_m` placed at lower hilt valley (`~0.06 * L`). |
| `OneHandedHafted` | `[0.10, 0.36]` | Narrowest shaft bin in band (above pommel knob, well below weapon head). |
| `TwoHandedHafted` | `[0.42, 0.66]` | Mid-upper shaft centroid (lead right hand); `secondary_grip_m` set `-0.36 m` down the shaft. |
| `Polearm` | `[0.26, 0.66]` | As `TwoHandedHafted`, `secondary_grip_m` `-0.55 m`; the band starts lower because a glaive's blade and hook take everything above `0.33`. |
| `Bow` | `[0.44, 0.56]` | Narrowest riser waist nearest geometric center (`s = 0.50`). |
| `Staff` | `[0.44, 0.58]` | Center-upper shaft waist (`s ~ 0.52`). |
| `Wand` | `[0.06, 0.24]` | Handle end waist nearest `s = 0.14`. |
| `Shield` | N/A | Center `(cx, cy, z_min)` (inner back face of shield sits flush on `LeftForearm` strap socket!). |
| `Crossbow` | `[0.18, 0.40]` along `Z` | Trigger-grip underside behind prod center; `secondary_grip_m` at fore-stock `+0.22 m` forward. |

**Handle rule (built 2026-12-12, replaces the radius waist above).** The grip is chosen on a thickness profile, not on a sampled radius: each triangle is clipped to each of the 64 slices it crosses, giving the cross-section's exact extent across `X` and across the other cross axis, and its *core* (the widest gap-free run, so a knuckle bow, quillon or trigger guard standing more than 6 mm off the handle is left out; blades and `Crossbow` are judged by the core, every other class by the whole section). A hand is 10 cm of handle at weapon scale 1, at most 22% of the weapon's length (wands, darts, foci). A hand-wide stretch is as thick as its thickest slice; it is *handle-like* when no thicker than 1.6 times the thinnest stretch in the class's band, and roughly round when `X` against the other axis is within 2 to 1. The main hand takes the handle-like (round, when any is) stretch of the band with the least `distance from the class's usual place / length + 0.25 * (thickness / thinnest - 1)`: under the guard for blades, daggers and thrown weapons, `0.22` for `OneHandedHafted`, `0.54` for `TwoHandedHafted` and `Polearm`, `0.50` `Bow`, `0.52` `Staff`, `0.14` `Wand`, `0.28` `Crossbow`. The origin is the slice's middle along the length and the core's centre across it. The off hand takes the handle-like stretch nearest the class's default spacing (`default_secondary_grip_m`; thickness does not move it, the arms' reach sets the spacing) on its class's side (toward the butt, or forward under a crossbow's stock), at least one hand from the main hand. No fixed shift is applied after the finder: the catalog's old `grip_shift_y` (+14 cm on the greataxe and halberd) is what had put those grips in their heads, and `bake_weapon --flip-primary` / `--roll-z-deg` now re-find the grip (`regrip_weapon_glb`) instead of re-centring at a fixed 16%.

Translate all mesh vertices by `-(c_x(s_grip), y(s_grip), c_z(s_grip))` and uniformly scale by `target_length_m / (y_max - y_min)`.

### 3.5 Baked Normalized GLB + `WeaponMeta` Sidecar

Just like `df_rig::turn_glb_y` (`crates/df-rig/src/glb.rs:651`), `df_rig::weapon::normalize_weapon_glb` bakes the final rotation, grip-origin translation, and SRD meter scale **directly into the GLB's float32 `POSITION`/`NORMAL`/`TANGENT` accessors**, updates accessor `min`/`max`, and repacks a 4-byte-aligned GLB. The browser WASM client performs **zero PCA and zero vertex mutation at load time**!

The pipeline writes a tiny deterministic JSON sidecar (`WeaponMeta`, `#[serde(deny_unknown_fields)]`):

```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponMeta {
    pub id: String,
    pub class: WeaponClass,
    pub length_m: f32,
    /// Primary grip in baked mesh space (always `[0.0, 0.0, 0.0]` after normalization).
    pub primary_grip_m: [f32; 3],
    /// Signed offset along weapon `+Y` (or `+Z` for `Crossbow`) where the off-hand grips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_grip_m: Option<f32>,
    /// Half thickness of the handle under the main hand, `[across X, across Z]` (`Y` for `Crossbow`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_handle_half_m: Option<[f32; 2]>,
    /// The same under the off hand at `secondary_grip_m`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_handle_half_m: Option<[f32; 2]>,
    /// How far the handle stays handle-like from the primary grip, `[toward the butt, toward the tip]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_run_m: Option<[f32; 2]>,
    /// Blade tip, weapon head impact center, staff finial, or crossbow/bow muzzle in mesh space.
    pub tip_offset_m: [f32; 3],
    /// Start of the cutting edge (just above crossguard / beard of axe) for VFX blade ribbons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blade_base_m: Option<[f32; 3]>,
    /// Upper/lower bow limb nock tips and resting string nock point (`Bow` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bowstring_top_m: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bowstring_bottom_m: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bowstring_nock_m: Option<[f32; 3]>,
    /// Natural grip cant angle around `X_w` in degrees.
    #[serde(default)]
    pub grip_cant_deg: f32,
    pub default_active_socket: SocketId,
    pub default_stow_socket: SocketId,
}
```

The three handle fields only measure the mesh (nothing is thinned): the middle value of the handle's core over the hand's width, in metres at weapon scale 1. The baked manifest carries the sizes of the low-poly mesh the battle draws; `measure_weapon_handle` reads them back from any baked GLB, and a test walks `assets/battle/weapons/manifest.json` to hold every weapon to "both grips on a handle-like stretch, sizes equal to the manifest". They are absent for `Shield` and in manifests written before 2026-12-12. In `manifest.json` an alias's `secondary_grip_m` replaces its mesh's in play, so `battle-weapon-generate.py manifest` writes the mesh's measured off-hand grip into the alias when the alias has the mesh's class.

### 3.6 Edge Cases Explicitly Handled

- **Curved weapons (`scimitar`, `sickle`, `bow`):** PCA `v_0` tracks the chord from pommel to tip; `v_1` tracks the curvature plane; signed `c_z` eccentricity guarantees the convex cutting edge / bow belly always faces `+Z`. For a `bow`, the grip centroid `(c_x, y, c_z)` at `s_grip` places `(0,0,0)` squarely on the wooden riser handle (NOT in the empty air between riser and string!).
- **Wide/flat props (`shield`, `spellbook`):** Detected statically via `WeaponClass::Shield` (or `lambda_2 / lambda_1 < 0.25`); origin is placed on the **inner back face (`z_min`)** rather than volumetric centroid so the shield rides flush against the character's bracer with zero forearm clipping.
- **Symmetrical staves & spears (`quarterstaff`, `spear`, `pike`):** Flat radial profile `r_smooth(i)` triggers center-band tie-breaking (`s = 0.52`) instead of hunting for a non-existent hilt pinch; `spear` head peak disambiguates `+Y`.
- **Two-handed polearms (`halberd`, `glaive`, `pike`):** `secondary_grip_m` is automatically clamped to the real shaft length (`-(0.28 * length_m).min(0.65)`) so the off-hand never falls off the butt end.

---

## 4. Two-Handed Weapon Coupling & Bow Aiming Solver (`TwoHandSolver`)

Mixamo clips (`assets/battle/models/clips/{axe_chop, charged_slash, hammer_swing, two_hand_parry, axe_stance}.clip.json`) were captured on a single human proportion. When retargeted via `RigProfile::pose_locals` onto a stout Dwarf (`1.40 m`), a nimble Halfling (`0.90 m`), or a broad Goliath (`2.30 m`), the two hands' world distance `|P_R - P_L|` diverges slightly from the original clip's grip spacing, causing a rigid single-hand weapon to clip straight through or float outside the left palm.

We solve this cleanly in `df-rig::solver` (pure Rust, ~60 lines total) using a two-layer solver:

### 4.1 Method A: Chord-Aligned Two-Hand Weapon Transform (Default -- Zero IK, ~25 Lines)

Always runs for every active 2H weapon (`TwoHandedBlade`, `TwoHandedHafted`, `Polearm`, 2H `Staff`, `versatile` with free off-hand, and 2H `Crossbow`):

Given dominant hand socket `(P_R, R_R)`, off-hand socket `(P_L, R_L)`, and signed `secondary_grip_m` (negative when off-hand trails toward the pommel, as in `axe_chop` / `charged_slash` / `hammer_swing` / `two_hand_parry`):

```rust
pub fn solve_two_hand_chord(
    right: SocketFrame,
    left: SocketFrame,
    secondary_grip_m: f32,
) -> SocketFrame {
    let raw_chord = if secondary_grip_m < 0.0 {
        right.origin - left.origin   // left hand trails below right hand -> +Y points L -> R
    } else {
        left.origin - right.origin   // left hand leads ahead of right hand -> +Y points R -> L
    };
    let chord_len = raw_chord.length();
    let fallback_y = right.rotation.rotate(Vec3::UP);
    // Smoothly fall back to RightHand orientation if palms momentarily overlap (< 4 cm).
    let blend = ((chord_len - 0.04) / 0.04).clamp(0.0, 1.0);
    let y_axis = raw_chord
        .normalized()
        .map_or(fallback_y, |c| fallback_y.lerp(c, blend).normalized().unwrap_or(fallback_y));

    // Derive blade/head twist from average cutting-edge vector of both hands, projected off y_axis.
    let edge_r = right.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    let edge_l = left.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    let avg_edge = edge_r + edge_l;
    let z_proj = avg_edge - y_axis * avg_edge.dot(y_axis);
    let z_axis = z_proj
        .normalized()
        .or_else(|| (edge_r - y_axis * edge_r.dot(y_axis)).normalized())
        .unwrap_or_else(|| {
            let any = if y_axis.y.abs() < 0.9 { Vec3::UP } else { Vec3::new(1.0, 0.0, 0.0) };
            y_axis.cross(any).normalized().unwrap_or(Vec3::new(0.0, 0.0, 1.0))
        });
    let x_axis = y_axis.cross(z_axis).normalized().unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    let z_axis = x_axis.cross(y_axis); // exact orthonormal triad

    let rotation = quat_from_basis(x_axis, y_axis, z_axis);
    // Anchor primary grip at RightHand (weapon shaft passes strictly through BOTH hands!).
    SocketFrame { origin: right.origin, rotation }
}
```

**Why Method A is so effective:**
- Even with zero skeleton IK, the shaft axis `y_axis` is **mathematically collinear with the line connecting both palms** on every frame of `axe_chop`, `charged_slash`, `hammer_swing`, `two_hand_parry`, and `axe_stance`.
- On polearms, greataxes, mauls, and staves (which have long shafts), small hand-spacing differences (`+/-8 cm`) simply look like the wielder naturally sliding their trailing hand along the haft!

### 4.2 Method B: Optional 2-Bone Analytic Off-Hand Arm IK (Short-Hilt Precision)

On short-hilted two-handed weapons like a `greatsword` (`secondary_grip_m = -0.18 m`), if a broad-shouldered `2.30 m` Goliath plays a human clip and `|chord_len - |secondary_grip_m|| > 0.06 m`, the left hand would slide below the pommel.

When `weapon.meta.clamp_offhand_ik` is true (enabled for `TwoHandedBlade` and 2H `Crossbow`) and `|chord_len - |secondary_grip_m|| > 0.05 m`, run a **zero-iteration 2-bone analytic IK pass** on `LeftUpperArm -> LeftLowerArm -> LeftHand` inside `ModelStage::update` (`model_stage.rs:954-959`) right before `skin.joint_matrices`:

1. Compute desired left palm world point on the chord-solved weapon:
   `P_target = chord.origin + chord_y * (secondary_grip_m * wielder_weapon_scale)`.
   Transform `P_target` back into rig space (`placed.inverse_affine()`).
2. Read posed rig-space positions `S = worlds[LeftUpperArm]`, `E = worlds[LeftLowerArm]`, `H = worlds[LeftHand]` (and palm offset `d_palm = H_palm - H`, so wrist target is `W_target = P_target_rig - d_palm`).
3. Measure exact limb lengths `L1 = |E - S|`, `L2 = |H - E|`, and clamped reach `d = |W_target - S|.clamp((L1 - L2).abs() + 1e-3, (L1 + L2) * 0.992)`.
4. **Law of cosines:**
   - `cos_a = ((L1^2 + d^2 - L2^2) / (2 * L1 * d)).clamp(-1.0, 1.0)`
   - `pole = ((E - S) - dir * (E - S).dot(dir)).normalized()` (preserves the Mixamo clip's natural elbow bend plane!)
   - `E_new = S + dir * (L1 * cos_a) + pole * (L1 * sin_a)`
5. Apply shortest-arc swing deltas `Quat::from_to(E - S, E_new - S)` to `locals[LeftUpperArm].rotation` and `Quat::from_to(H - E_new_rot, W_target - E_new)` to `locals[LeftLowerArm].rotation`, blended smoothly over `[0.05 m, 0.10 m]` drift so IK engages invisibly with zero popping.
6. Recompute `worlds` ONLY for the 3-node left-arm chain (`LeftUpperArm`, `LeftLowerArm`, `LeftHand` + tip), then run `skin.joint_matrices`. Cost: `< 2 us` per frame, deterministic, no allocations.

### 4.3 Bow & Arrow Special Case (`BowAimSolver`)

`assets/battle/models/manifest.json:82-90` already configures `archery_shot` with `from_s: 2.0`, `to_s: 4.6`, `speed: 1.4`, `release_s: 3.4`, `turn_deg: -90` (standing side-on with `LeftHand` extended toward the target), and `animator.rs:792` maps `AnimState::Ranged -> ReleaseHand::Left`.

1. **Bow grip & aim (`LeftHand`):**
   - Anchor the bow riser at `left_socket.origin`.
   - During `AnimState::Ranged`, compute `aim_dir = normalize(target_chest_world - left_socket.origin)` (falling back to the archer's facing aim vector `heading - turn_deg` when no live target chest is available).
   - Blend bow forward `+Z_w` from `left_socket.rotation * +Z` toward `aim_dir` using a smooth bell curve peaking at `release_s` (`from_s -> release_s -> to_s`), keeping bow stave `+Y_w` aligned with `left_socket.rotation * +Y` projected perpendicular to `+Z_w`.
2. **Dynamic bowstring & nocked arrow (`RightHand` draw):**
   - Compute world bowstring anchor points `T_top = M_bow * bowstring_top_m` and `T_bot = M_bow * bowstring_bottom_m`.
   - For clip time `t in [from_s + 0.15, release_s)`:
     - **Draw point:** Clamp `P_draw = right_socket.origin` within `[0.18 m, 0.78 m]` behind the riser along `-Z_w`.
     - **Bowstring:** Emit two thin `VfxShapes::ribbon` / line segments `T_top -> P_draw` and `P_draw -> T_bot` (taut cord colour). At `t >= release_s`, snap string cleanly to straight `T_top -> T_bot` with a 90 ms damped lateral vibration!
     - **Nocked arrow:** Place a transient rigid arrow along `normalize(bow_rest - P_draw)` with nock at `P_draw` and arrowhead passing cleanly across `bow_rest`.
   - **Exact handoff at `release_s`:** Hide the nocked arrow at `t >= release_s` -- the exact frame `VfxStage` spawns the flying `Form::Missile` (`Model::Arrow`) from `M_bow * meta.tip_offset_m` (`ModelStage::release_point_for` upgraded to use the bow's exact muzzle anchor!).

---

## 5. Dynamic Loadout, Swapping, Dual-Wielding & Stowing in Combat

### 5.1 Closed-Schema Wire Contract (`WeaponLoadout`)

Extend `CombatantVisual` (`crates/df-battlefield/src/wire.rs:453`, mirrored in `CombatantVisualPayload` in `crates/df-table-host/src/battle_session.rs:264` and sanitized in `crates/df-battle-host/src/encounter.rs:495`) with one optional additive field:

```rust
/// One equipped weapon, shield, or spellcasting focus carried by a combatant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EquippedWeapon {
    /// Canonical snake_case SRD 5.2.1 item id (`"longsword"`, `"greataxe"`, `"shield"`,
    /// `"arcane_focus_wand"`), resolved in `assets/battle/weapons/manifest.json`.
    pub weapon_id: String,
    /// Closed weapon archetype governing grip frame, 2H coupling, and stow sockets.
    pub class: WeaponClass,
    /// Optional same-origin URL to a bespoke magic-loot `.glb` (`/battle/weapon/{level}/{hash}.glb`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_model_url: Option<String>,
    /// Optional closed VFX family key (`"fire"`, `"cold"`, `"radiant"`, `"lightning"`,
    /// `"necrotic"`, `"arcane"`, `"poison"`) driving blade enchant glow and swing trails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enchant_family: Option<String>,
}

/// Closed per-combatant combat loadout for 3D multi-weapon attachment and dynamic stowing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponLoadout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_hand: Option<EquippedWeapon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_hand: Option<EquippedWeapon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranged: Option<EquippedWeapon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<EquippedWeapon>,
    /// True when a `versatile` main_hand weapon should be gripped two-handed (empty off_hand).
    #[serde(default)]
    pub versatile_two_handed: bool,
}
```

Security sanitization (`df-battle-host/src/encounter.rs::sanitize_visuals`):
- Validate `weapon_id` against the closed canonical ID table (lowercase ASCII + `_`).
- Validate `custom_model_url` via existing `sanitize_same_origin_url` (`encounter.rs:480-491`).
- Validate `enchant_family` against the closed VFX family key set.

### 5.2 Zero-Keyword Loadout Population (Heroes & SRD Monsters)

No prose parsing or keyword matching is ever used:

1. **Tabletop Heroes (`crates/df-table-host/src/battle_session.rs::collect_hero_and_npc_visuals`):**
   - Read `sheet.attacks[*].id` (structured canonical SRD weapon IDs already read by `derive_hero_anim_style` at `battle_session.rs:319-329`), normalized via `id.replace('-', "_")`.
   - Read `sheet.equipment` exact SRD names via `df_rules::srd_equipment_prices::equipment(&item_id(line))` (`srd_equipment_prices.rs:202-219`):
     - `EquipmentCategory::Shield` -> `off_hand = Some(shield)`.
     - Focus IDs (`arcane-focus-*`, `druidic-focus-*`, `holy-symbol-*`, `spellbook`) -> `focus = Some(...)`.
   - **Slot assignment rules (deterministic):**
     - First non-unarmed melee attack -> `main_hand` (preferring heavy/2H or martial over backup dagger).
     - If `off_hand` is empty AND `main_hand` is `light` (`scimitar`, `shortsword`, `dagger`, `handaxe`, `light_hammer`, `sickle`) AND a second `light` melee weapon exists (or count >= 2, e.g. Rogue's 2 daggers or Ranger's scimitar + shortsword) -> `off_hand = Some(second_light_weapon)`!
     - First ranged attack (`longbow`, `shortbow`, `light_crossbow`, `heavy_crossbow`, `hand_crossbow`, `sling`, `musket`, `pistol`, or `javelin`/`dagger` if thrown-only) -> `ranged`.
     - If `main_hand` is `versatile` and `off_hand.is_none()` -> `versatile_two_handed = true`.
   - **Custom magic loot overlay (Phase 3):** If the hero's `WorldBook` inventory has an equipped magic item linked to that weapon ID with a ready cached `custom_model_url` and `enchant_family`, attach them to the matching `EquippedWeapon`.
2. **Built-in Demo Heroes & SRD Monsters (`crates/df-battle-host/src/view.rs`):**
   - Read the Lua ECS `Stats` component (`stats.attacks`, `stats.shield`, `stats.focus` -- already populated by `assets/battle/rules/sheet.lua:329-344` and `assets/battle/data/monsters/*.lua`).
   - Any weapon with `attack.weapon != nil` (exact key in `assets/battle/data/weapons.lua`) maps directly into `WeaponLoadout` when `visual.loadout` was not already provided by `df-table-host`! Unarmed / natural-weapon beasts (`wolf`, `owlbear`, `dragon`) have `attack.weapon == nil` and cleanly receive `loadout = None`.

### 5.3 Automatic Socket Switching Driven by `FeedLine.cue` & `Animator`

Each modelled figure in `ModelStage` maintains a lightweight `LoadoutStance` (`Melee`, `Ranged`, `Caster`) plus an optional `active_attack_id: Option<String>` updated whenever `app.rs` processes a `FeedLine` with `line.cue`:

| Trigger (`FeedLine.cue` / `AnimState`) | Active Hand(s) | Stowed Slot(s) | Special Behavior |
| :--- | :--- | :--- | :--- |
| **Initial idle stance** | `Archer` style -> `ranged`; `ArcaneCaster`/`DivineCaster` -> `focus` (or `main_hand` staff); all others -> `main_hand` + `off_hand` | Inactive slots on `BackDiagonal` / `BackCenter` / `LeftHip` / `RightHip` | Weapons visible on back/hips from frame 0! |
| **`Melee` / `MeleeHeavy` / `Critical` / `Parry`** | `main_hand` (or specific weapon matching `cue.attack`) -> `RightHand` (+ `LeftHand` via `TwoHandSolver` if 2H or `versatile_two_handed`). If 1H: `off_hand` -> `LeftHand` (dual-wield blade) or `LeftForearm` (shield). | `ranged` -> `BackCenter` (bow) or `BackDiagonal` (crossbow); `focus` -> `RightHip`. | Dual-wielding (`dual_blade_spin`) renders BOTH `RightHand` and `LeftHand` blades simultaneously! |
| **`Ranged` (`cue.thrown == false`)** | `ranged`: `Bow` -> `LeftHand` (`BowAimSolver`); 2H `Crossbow` -> `RightHand` + `LeftHand` (`TwoHandSolver`); 1H `Crossbow` -> `RightHand`. | `main_hand` -> `LeftHip` (1H) or `BackDiagonal` (2H); `off_hand` shield -> `BackCenter`, off-hand blade -> `RightHip`. | Nocked arrow appears from `from_s` to `release_s`, then hands off to `VfxStage`. |
| **`Thrown` (`cue.thrown == true`)** | Weapon matching `cue.attack` (`javelin`, `handaxe`, `dagger`, `spear`, `dart`) -> `RightHand`. | Other melee/ranged weapons remain stowed. | **Hidden from `RightHand` at `release_s`** (the exact frame `VfxStage` spawns the spinning missile), then re-drawn after action ends. |
| **`Cast` (`spell_cast`)** | If `focus` is a `Staff`/`Wand`: hold in `RightHand` (or `LeftHand` for orb/spellbook), leaving the other hand free for somatic gesture! If 2H melee weapon is equipped: **temporarily release `LeftHand`** from `TwoHandSolver` during `Cast` (SRD 5.2.1 allows holding a 2H weapon in one hand while casting!). If 1H + shield (non-divine): stow 1H to `LeftHip` during `Cast`. | Unused weapons stowed cleanly. | Spell VFX (`ReleaseHand::Both` / `Cast`) anchors to `focus` tip when a staff/wand is raised! |
| **`Down` / `Death`** | Keep active weapon gripped (or drop/rest beside hand); no abrupt teleporting to back while collapsing. | Stowed gear stays parented to `UpperChest`/`Hips` and lies naturally with the body. | Preserves continuity through `dying_backwards`. |

**Stow conflict resolution (zero overlapping meshes on the back):**
If two stowed items both prefer `BackDiagonal` (e.g., a Fighter carrying both a `greatsword` and a `light_crossbow`), assign the second item a mirrored diagonal angle (`-32 deg` crossed X on the back, `+0.05 m` Z clearance) so weapons form a clean crossed-back silhouette instead of Z-fighting.

---

## 6. WebGPU Rendering & VFX Integration (`df-battlefield`)

### 6.1 Zero-Duplicate-Shader Rigid Weapon Rendering (`model_stage.rs` + `model.wgsl`)

`crates/df-battlefield/src/model.wgsl` ALREADY implements our full linear-light scene shading, directional key light (`LIGHT`), sky/ground hemisphere ambient (`SKY`/`GROUND`), tangent-space normal maps, specular anti-aliasing (`widened_alpha2`), side rim light, hit-flash, fade/dither (`in_the_way`), 4x MSAA layer compositing (`fs_model_layer` + `aa.wgsl`), depth occlusion against Gaussian splats, and per-pixel motion-blur velocity (`fs_model_motion`).

**Key Insight:** Look at `model.wgsl:99-137`:
```wgsl
let count = u32(figure.looks.y + 0.5);
let now = figure.model * skin(joint, weight, 0u);
let before = figure.previous * skin(joint, weight, count);
```

We render every attached rigid weapon through the **exact same `self.pipeline`, `self.aa.layer`, and `self.aa.motion` render pipelines** with **zero duplicate shaders**:

1. **Shared 1-joint identity storage buffer (128 bytes total, created once in `ModelStage::new`):**
   Contains `[Mat4::IDENTITY, Mat4::IDENTITY]` (1 joint for `now`, 1 joint for `before`).
2. **Rigid weapon GPU upload (`WeaponMeshGpu`):**
   Uploads `positions`, `normals`, `tangents`, `uvs`, `indices`, and PBR `pictures` bind group (`colour_map`, `colour_sampler`, `material_map`) identically to `Character` (`model_stage.rs:562-668`), plus two compact constant vertex buffers (`joints = [0, 0, 0, 0]`, `weights = [1.0, 0.0, 0.0, 0.0]`) -- or even simpler, a tiny `vs_rigid` entry point sharing the same `model.wgsl` module if we want to avoid the 24 bytes/vertex dummy skin stream (either works; 1-joint identity needs **zero** new pipelines, while `vs_rigid` saves ~100 KB VRAM across 20 weapons and takes ~15 lines in `model.wgsl`). **Recommendation:** Start with the **1-joint identity path** in Phase 1 (zero new pipelines, guaranteed 100% WebGPU validation parity across `pipeline`, `aa.layer`, and `aa.motion`!).
3. **Per-attachment uniform (`WeaponInstanceGpu`, 288 bytes = `FIGURE_BYTES`):**
   - `figure.model = M_weapon_now` (world transform from `SocketFrame` / `TwoHandSolver` / `BowAimSolver`).
   - `figure.previous = M_weapon_prev` (last frame's world transform -> **automatic motion blur on fast weapon swings!**).
   - `figure.looks.y = 1.0` (`count = 1`), `figure.looks.x = owner_look.fade` (weapon fades seamlessly with its wielder when `in_the_way`!).
   - `figure.tint`, `figure.flash`, `figure.rim` inherit the wielder's `ModelLook` so hit-flashes, invisibility shimmer, and side rim lights match the character seamlessly.
   - **Free elemental blade enchant shaders via `figure.frame` & `figure.body`!**
     Set `figure.frame = [0.0, blade_min_y, 0.0, 1.0 / blade_span_y]` so `input.body.y` runs `0.0 -> 1.0` from hilt to tip, and map `EquippedWeapon::enchant_family` onto `model.wgsl`'s existing `dress()` slots (`"fire"` -> `EMBERS`, `"cold"` -> `FROST`, `"poison"` -> `VEINS`, `"radiant"` / `"arcane"` / `"lightning"` -> `SHIMMER` tinted to the family's core RGB!).
4. **Small metallic specular upgrade to `model.wgsl:314-297` (~6 lines):**
   `model.wgsl:314` currently reads roughness from `material_map` layer 1 `.g` and ignores metallic `.b`. Reading `let metallic = textureSample(material_map, colour_sampler, input.uv, 1).b;` and tinting specular highlight colour toward `mix(KEY, dressed.colour * KEY, metallic)` while scaling diffuse by `1.0 - metallic * 0.65` gives steel swords, bronze axes, and gold shields crisp metallic glints -- and improves knight armor on characters at the same time!
5. **AA Scissor Rect Expansion (`model_stage.rs:1060-1063`):**
   When a figure carries a long polearm or greatsword, expand `state.reach.1` to `(height_m * REACH_HEIGHTS).max(max_weapon_tip_distance_from_center + 0.15)` so 4x MSAA composite (`aa::screen_rect`) never clips an extended pike tip!

### 6.2 Live World-Space Weapon Anchors & `VfxStage` Integration

Export per-frame world-space weapon anchors from `ModelStage` alongside existing `BodyAnchors` (`crates/df-battlefield/src/animator.rs:799-804`):

```rust
/// Live world-space VFX anchors for a combatant's active primary weapon (metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponAnchors {
    pub grip_world_pos: [f32; 3],
    pub blade_base_world_pos: [f32; 3],
    pub tip_world_pos: [f32; 3],
    pub enchant_family: Option<u32>,
}
```

How `vfx_stage.rs` and `vfx_play.rs` consume `WeaponAnchors`:
1. **Exact Arrow / Bolt / Spell Launch Origin (`vfx_play.rs:126` `Place::hand`):**
   - `ModelStage::release_point_for` (`model_stage.rs:820-870`) currently returns `own.release(release_hand(state))` (the raw `LeftHand` or `RightHand` bone origin).
   - Upgrade it to return:
     - **Bow / Crossbow (`AnimState::Ranged`):** `M_weapon_at_release * meta.tip_offset_m` (exact bow arrow-rest / crossbow muzzle!).
     - **Staff / Wand (`AnimState::Cast`):** `M_weapon_at_release * meta.tip_offset_m` (firebolts & eldritch blasts erupt from the glowing staff finial or wand tip!).
     - **Melee (`AnimState::Melee` / `MeleeHeavy`):** `M_weapon_at_release * meta.tip_offset_m` (strike flash & sparks erupt where the blade edge meets the target!).
2. **Live Blade Swing Ribbon Trails (`vfx_shapes::ribbon` + `Mask::Swing`):**
   - Today `vfx_play.rs:729-776` synthesizes a hardcoded circular arc `Piece::Blow` (`BLADE_M = 0.35`, `SWING_ARC_RAD = 2.0`).
   - With live `WeaponAnchors`, `ModelStage` records a fixed-capacity ring buffer (`MAX_TRAIL_SAMPLES = 10`, ~160 ms history) of `(blade_base_world_pos, tip_world_pos)` pairs whenever an actor is in `Melee`, `MeleeHeavy`, `Critical`, or has an active `enchant_family` / `Smite` rider.
   - `VfxStage` renders that exact quad strip through its existing `vfx.wgsl` `Mask::Swing` shader (steel glint for mundane weapons, blazing fire/radiant/cold trail for Smite, Flame Tongue, or enchanted loot!) -- tracing the **exact 3D sweep of the real blade**!
3. **Idle Elemental Aura Motes:**
   - Weapons with `enchant_family` emit subtle rising `Mask::Motes` / `Mask::Flames` / `Mask::Frost` particles sampled uniformly along the line segment `blade_base_world_pos..tip_world_pos`.

---

## 7. Asset Strategy, Cost Model & Phased Rollout Plan

### 7.1 Shared SRD 5.2.1 Starter Weapon Library (`$0` Runtime Cost)

Following `planning/coding-style.md` ("Swappable boundaries": assets are always found by ID through a manifest, never hard-coded paths), create `assets/battle/weapons/manifest.json` served through a single allowlisted route `GET /battle/weapons/{*file}` (`df-battle-host`, identical pattern to `df-battle-host/src/models.rs:62-95`!).

**18 Canonical Starter Meshes** cover all **38 SRD 5.2.1 weapons + 1 Shield + 11 Foci/Tomes** via exact manifest mapping (`weapons[srd_id] -> { mesh, class, length_m, ... }`):

| # | Canonical Mesh ID | SRD Items Covered (Scaled to Exact SRD `length_m`) |
| :-: | :--- | :--- |
| 1 | `longsword` | `longsword` |
| 2 | `shortsword` | `shortsword` |
| 3 | `greatsword` | `greatsword` |
| 4 | `rapier` | `rapier`, `whip` (fallback until dedicated mesh) |
| 5 | `scimitar` | `scimitar`, `sickle` |
| 6 | `dagger` | `dagger`, `dart` |
| 7 | `battleaxe` | `battleaxe`, `war_pick` |
| 8 | `handaxe` | `handaxe` |
| 9 | `greataxe` | `greataxe` |
| 10 | `mace` | `mace`, `club`, `morningstar` |
| 11 | `flail` | `flail` |
| 12 | `warhammer` | `warhammer`, `light_hammer` |
| 13 | `maul` | `maul`, `greatclub` |
| 14 | `spear` | `spear`, `javelin`, `trident`, `lance`, `pike` |
| 15 | `halberd` | `halberd`, `glaive` |
| 16 | `quarterstaff` | `quarterstaff`, `arcane_focus_staff`, `druidic_focus_wooden_staff` |
| 17 | `longbow` | `longbow`, `shortbow` |
| 18 | `light_crossbow` | `light_crossbow`, `heavy_crossbow`, `hand_crossbow`, `musket`, `pistol` |
| 19 | `shield` | `shield` |
| 20 | `wand` / `arcane_orb` / `spellbook` | `arcane_focus_wand`, `druidic_focus_yew_wand`, `arcane_focus_rod`, `blowgun`, `sling`, `arcane_focus_crystal`, `arcane_focus_orb`, `holy_symbol_*`, `spellbook` *(20-22 meshes total if orb & spellbook are dedicated)* |

*(Any shared silhouette -- e.g. `morningstar`, `trident`, `shortbow`, `musket` -- can be upgraded later to its own dedicated `.glb` by adding one file and updating one line in `assets/battle/weapons/manifest.json`, with zero Rust code changes.)*

#### Exact Cost Model (Integer Micro-USD, `df-commerce/src/margin.rs`)

| Tier | Asset Scope | Provider / Steps | Supplier Cost | Billed @ 20% Margin | Runtime Cost Per Battle |
| :--- | :--- | :--- | ---: | ---: | ---: |
| **Starter SRD Library** (offline, one-time build) | 20 canonical rigid PBR `.glb` meshes (10k-15k tris, 512px textures) | `20 x ($0.04 ref image + $0.40 Tripo standard PBR)` + `$0` pure-Rust `df-rig::weapon` normalization (NO Meshy rigging!) | **`$8.80`** (`8_800_000` uUSD) | N/A (repo asset) | **`$0.00`** |
| **Optional Bespoke Magic Loot** (Phase 3, async on loot equip) | Custom named magic weapon (e.g., *"Frost-Etched Greataxe"*) | `1 x $0.04` image (`Image`) + `1 x $0.40-$0.55` Tripo H3.5 (`ModelKind::Model3d`, **no rigging**) + `$0` `df-rig::weapon` auto-grip | **`$0.44-$0.59`** (`440k-590k` uUSD) | **`$0.528-$0.708`** | **`$0.00`** after first generation (cached by SHA-256 hash) |

**Metering & Resilience Guardrails (Phase 3):**
- Every custom weapon generation reserves credit through the single `SpendLedger` (`ModelKind::Image` + `ModelKind::Model3d`) before calling `BattleModelPort` (`crates/df-table-host/src/creation/model_3d.rs`).
- Content-addressed cache `<players_dir>/weapons/<sha256>.glb` + `<sha256>.meta.json` (bounded, LRU-evicted, idempotent per key -- never repeats a paid call).
- Never blocks gameplay or withholds loot: if `DF_BATTLE_3D_WEAPONS_CUSTOM=false`, if the call is still in flight, or if `SpendRefusal::InsufficientPool` occurs, combat immediately renders the `$0` starter SRD mesh dressed in the item's `enchant_family` shader glow!
- In `Profile::Development`, spend is logged (`WEAPON_3D ...` + `SPEND ...`) without blocking local play.

---

### 7.2 Concrete File-by-File Phased Implementation Checklist

#### Phase 1 -- Core Socket Frames, Rigid GLB Loader, Starter SRD Pack & 1H/Shield Attachment
1. **`crates/df-rig/src/rig.rs` & `crates/df-rig/src/lib.rs`:**
   - Add `RigidMesh` + `RigidMesh::from_glb(bytes: &[u8]) -> Result<Self, RigError>` (merges multi-node/multi-primitive static GLBs, bakes node transforms, preserves PBR textures).
   - Export `RigidMesh` from `df-rig`.
2. **`crates/df-rig/src/socket.rs` (new module) & `crates/df-rig/src/profile.rs`:**
   - Add closed `SocketId` enum (`RightHand`, `LeftHand`, `LeftForearm`, `BackDiagonal`, `BackCenter`, `LeftHip`, `RightHip`), `HandTipKind`, `SocketFrame`, and `RigProfile::socket_frame(&self, socket: SocketId, worlds: &[Mat4], figure_placed: &Mat4, figure_rot: Quat) -> Option<SocketFrame>`.
   - Precompute `HandMetric` (`Knuckle` vs `Fingertip` vs `ForearmFallback`) and torso/forearm offsets once inside `RigProfile::new`.
   - Unit tests (`socket_tests.rs`): verify palm-center invariance across `include_fingers: false` (`Middle4`), finger-rigged (`Middle1`), `0.01` Mixamo Armature scale, and `0.90 m` Halfling vs `2.30 m` Goliath scaling.
3. **`crates/df-rig/src/weapon.rs` (new module):**
   - Add closed `WeaponClass` enum (`ALL`, `key()`, `from_key()`), `WeaponMeta`, pure-Rust 3x3 area-weighted Jacobi PCA, sign disambiguation, handle-pinch cross-sectional waist detector, SRD meter scaling, and GLB vertex baker (`normalize_weapon_glb`).
   - Unit tests (`weapon_tests.rs`): synthetic tilted/inverted blade, hafted axe, curved bow, flat shield, symmetrical staff, and crossbow meshes normalize to exact `(0,0,0)` grip, `+Y`/`+Z` orientation, and SRD meter length.
4. **`assets/battle/weapons/manifest.json` + starter 20 `.glb`/`.meta.json` meshes + offline CLI tool:**
   - Add a small pure-Rust subcommand/bin (`df-rig` tool) to batch-normalize raw `.glb`s into `assets/battle/weapons/`.
   - Map all 38 SRD weapons + `shield` + 11 foci/tomes in `assets/battle/weapons/manifest.json`.
5. **`crates/df-battlefield/src/wire.rs` & `crates/df-battlefield/src/weapons.rs` (new module):**
   - Add `EquippedWeapon`, `WeaponLoadout`, and `CombatantVisual::loadout` (additive, `#[serde(default, skip_serializing_if = "Option::is_none")]`).
   - Add `WeaponManifest` loader + validator (`is_safe_manifest_path`, closed `WeaponClass`, exact SRD lengths).
6. **`crates/df-battle-host/src/weapons.rs` (new module), `encounter.rs`, `view.rs`, `routes.rs`:**
   - Serve `GET /battle/weapons/{*file}` strictly allowlisted by `WeaponManifest` (mirroring `df-battle-host/src/models.rs:62-95`).
   - Sanitize `CombatantVisual::loadout` in `encounter.rs::sanitize_visuals`.
   - Populate fallback `WeaponLoadout` from Lua `Stats` (`attacks`, `shield`, `focus`) in `view.rs::combatant_view` when no custom loadout is supplied.
7. **`crates/df-table-host/src/battle_session.rs`:**
   - Mirror `loadout` onto `CombatantVisualPayload` and populate deterministically from hero `CheckSheet` (`attacks[*].id` + `equipment` exact SRD lookup via `df_rules::srd_equipment_prices`).
8. **`crates/df-battlefield/src/model_stage.rs` & `model.wgsl`:**
   - Lazy parallel fetch & GPU upload of `WeaponMeshGpu` (1-joint identity storage buffer, zero duplicate shader pipelines).
   - Render active `main_hand` (`RightHand`) and `off_hand` (`LeftHand` / `LeftForearm` shield) inside `draw_figures` (both single-sample and 4x MSAA `aa.layer` + `aa.motion`!).
   - Add the 6-line metallic specular read (`material_map` `.b`) in `model.wgsl`.
   - Update `planning/built-interfaces.md` entries for all new public types and routes.

#### Phase 2 -- Two-Handed Coupling, Bow Aiming, Dynamic Stow/Swap & Dual-Wielding
1. **`crates/df-rig/src/solver.rs` (new module):**
   - Implement `solve_two_hand_chord` (Method A), `solve_two_hand_offhand_ik` (Method B analytic 2-bone left-arm IK), and `solve_bow_aim` (`BowAimSolver` + draw clamp + string endpoints).
   - Unit tests (`solver_tests.rs`): verify shaft passes within `< 1 mm` of both hands across `axe_chop`, `charged_slash`, `hammer_swing`, `two_hand_parry`, and `axe_stance` on Dwarf, Human, and Goliath rigs.
2. **`crates/df-battlefield/src/model_stage.rs` & `app.rs`:**
   - Track per-combatant `LoadoutStance` (`Melee`, `Ranged`, `Caster`) driven by `FeedLine.cue` (`cue.kind`, `cue.attack`, `cue.thrown`, `cue.heavy`, `cue.spell`).
   - Render stowed weapons on `BackDiagonal`, `BackCenter`, `LeftHip`, and `RightHip` with crossed-back conflict offset.
   - Implement thrown-weapon hand hide at `release_s`, bowstring & transient nocked arrow synced to `archery_shot` `release_s`, and somatic-hand release during `Cast`.
   - Expand `Drawn::reach` radius for polearms/greatswords so 4x MSAA composite never clips long tips.
   - Log stance/weapon swaps as `anim:<id>:weapon` audit entries in `ModelStage::log` and expose loadout state in the dev CLI inspection view (`planning/coding-style.md` section 8.8).

#### Phase 3 -- Live Blade VFX Trails, Exact Weapon Muzzles & Metered Bespoke Magic Loot
1. **`crates/df-battlefield/src/model_stage.rs`, `vfx_stage.rs`, `vfx_play.rs`:**
   - Export `WeaponAnchors` (`grip_world_pos`, `blade_base_world_pos`, `tip_world_pos`) and a bounded 10-sample swing ring buffer per combatant.
   - Route `ModelStage::release_point_for` through weapon `tip_offset_m` (exact bow arrow-rest, wand/staff tip, blade impact point).
   - Render live swept weapon ribbons via existing `vfx_shapes::ribbon` + `Mask::Swing` and bind `enchant_family` to `model.wgsl`'s `Figure.body` slots (`EMBERS`, `FROST`, `VEINS`, `SHIMMER`) + idle motes.
2. **`crates/df-table-host/src/creation/weapon_3d.rs` (new module) & `crates/df-battle-host/src/custom_weapon.rs`:**
   - Add async metered custom magic-loot mesh generation reusing `BattleModelPort::generate_mesh` (`ModelKind::Model3d`, **no rigging**), `df_rig::weapon::normalize_weapon_glb`, content-addressed `<players_dir>/weapons/<sha256>.glb` cache, and `GET/POST /battle/weapon/{level}/{hash}.glb` (strictly bounded, host-authorized, mirroring `df-battle-host/src/custom_model.rs`).
   - Wire `WorldBook` equipped magic items into `CombatantVisualPayload::loadout`, falling back cleanly to starter SRD mesh + `enchant_family` glow whenever custom generation is disabled, pending, or pool-refused.

---

## 8. Weapon in hand (`df-rig::hold`)

Built 2026-12-12 in `crates/df-rig/src/hold.rs` (ported from the Rig Explorer prototype); called by the battle page for a figure its motion machine poses (`df-battlefield/src/weapon_hold.rs`; `planning/battle-models.md`, "The motion engine"), not for one the manifest's clips pose. It makes any figure hold any weapon whatever its size, from the model's own skin, with no finger bones and no per-model table:

- **Measure.** `HandMeasure::new(model, profile, convention, side, rig_unit_m)` reads one hand from the skin the hand bone carries: its length, the fingers' thickness, the thumb's side, and the fingers' middle line from knuckles to tip. The palm's side is the side of the fingers the thumb lies on (over 1 cm), else the rig's standard frame's, and only then the side the fingers curl to (`palm_votes`): a splayed glove's fingers bend backward. `rig_unit_m` is the figure's drawn height in metres over its bind height in rig units.
- **Fit.** `WeaponHold::new(hand, meta, weapon_scale, wielder_height_m)` draws the weapon at `weapon_scale` (the caller's rule; the hold adds no scale rule of its own) and slims its handle (`girth`, 0.35 to 1, never fattened) so the handle is 0.19 of the hand's length across, from the handle's measured half thickness (`WeaponMeta::primary_handle_half_m`). The hand's length counts as 0.09 to 0.13 of the wielder's height; a crossbow keeps its own thickness. `in_hand` is the weapon's place under the hand bone: shaft toward the thumb, edge the way the knuckles head, canted by the weapon's grip cant.
- **Close.** `hand.close(radius)` winds the fingers' skin about the handle in the bind pose and returns the edits (`ClosedHand`); the skin then carries the closed hand through every pose. `apply_amount` (or `ClosedVertex::at`) closes it by degrees.
- **Aim.** Generated motions carry no usable wrist angle, and their two hands cross, meet or lie across the weapon at the bottom of a strike. Each frame `WeaponHold::aim` turns the weapon hand about its grip (through the arm's two-bone solve) so a blade, haft, dagger, wand, polearm or staff points as a held weapon would. The direction wanted is the motion's own, turned: away from the body's middle (0.35 of the way from hips to mid-shoulders), leaning up (0.9) and toward the way the body faces (0.6), by up to 0.75 of the way as the grip stands 0.25 to 0.5 of the arm's length from that middle; on in the line from shoulder to grip as the weapon arm straightens (0.6 to 0.9 of its length), an arm hanging down carrying it ahead of the body; onto the line through the motion's two hands while the off hand is more than 0.5 (wholly at 0.9) of the grips' spacing from the weapon's grip and that line is within 0.8 rad (fading out by 1.3) of the direction so far, the tip's end of the line being the end nearer that direction, never read off the hands' order; and so that neither end is under the floor (the lowest of the feet less 0.08 m, hips and upper chest less 0.12 m, head less 0.10 m, plus 0.03 m; a weapon near straight down is laid toward the way the body faces). The weapon's direction is kept in the world and trails the direction wanted with a time constant of 0.04 s plus 0.035 s a metre of the weapon's length, at 25 rad/s at most, the floor applied again after; a jump of more than 0.25 s of the motion's time takes it at once. A staff's off hand takes whichever side of the weapon hand is nearer here. A bow, crossbow, shield or thrown weapon keeps the motion's wrist.
- **Off hand.** `OffHandHold::new` readies the other hand for a weapon of two hands (closed on the second grip) or a crossbow (open under the stock). Each frame, after the aim, `steady_off_hand` bends the off arm onto the weapon; past its reach the weapon hand gives way toward the off shoulder by the shortfall (at most 0.45 of its arm, a staff's 0.15), and the off hand lets go of a grip 0.35 of that arm further, or behind the chest. Behind is measured in the trunk's own frame (a bowed figure keeps its hold), and a grip above the shoulders may lie as far behind as it is above. The weight is eased at 5 shares a second of the motion's time, and the off hand's fingers open with it (`OffHandOutcome::closed_share`).
- **Shield.** `ShieldStrap::new` places a shield on the back of the forearm, where `WeaponSocket::LeftForearm` puts it, on either arm; the fist closes on the grip bar. Each frame `face_out` turns it about the forearm (at most 1.7 rad, 6 rad/s) so its face looks away from the chest.

What the game must call:

1. **At equip** (once per figure and weapon, after `RiggedModel::repair_skin`): `HandMeasure::new` for the weapon hand (and the other hand for a two-handed weapon or crossbow; a measure may be kept per model and height). Then `WeaponHold::new` (kept, mutable, with the figure: it carries where the weapon last pointed, in the world, between frames), `hand.close(hold.handle_radius_m)`, and write the edits to the figure's own vertex buffer (`ClosedHand::apply` on a mesh, or the `vertices` list on a GPU buffer). For the off hand: `OffHandHold::new` (kept, mutable, with the figure: it carries the hold's weight between frames), and `off_hand.close(radius)` when `closing_radius_m()` is `Some`. For a shield: `ShieldStrap::new` (kept, mutable) and `hand.close(strap.bar_radius_m)`. A hand that cannot be measured is a `RigError::InvalidHold`: fall back to the palm socket (`RigProfile::socket_frame`).
2. **Per frame**, after the pose is set and before the joint matrices are made: `hold.aim(rig, profile, locals, worlds, &placed, off.as_mut(), dt_s)` for every held weapon, one-handed ones too, with the motion's time since the last frame; then `steady_off_hand(rig, profile, locals, worlds, &placed, &mut off, dt_s)` if there is an off hand; write the off hand's fingers at `outcome.closed_share` when it changed (the prototype skips changes under 0.02); then draw the weapon at `placed * worlds[hand] * hold.in_hand.matrix()` (read after both: the weapon hand is aimed and may have given way; `hold.frame` gives the same as a rigid frame). A shield: `strap.face_out(profile, worlds, &placed, dt_s)`, then draw at `placed * worlds[forearm] * strap.on_forearm.matrix()`.
3. **At unequip**: put the fingers back (`ClosedHand::undo`, or the `open_position` and `open_normal` of each edit) and drop the holds. A figure whose vertex buffer is shared with others of its model needs its own copy while its hand is closed.

Open, the owner's to decide: the weapon's length scale for its wielder (the prototype used height / 1.75 clamped to 0.35..4.0; `wielder_weapon_scale` uses size bands). Wiring it into the game is a separate task: there it would take the place of the chord coupling and girth of sections 4.1 and 4.2 (`df-battlefield/src/weapons.rs`).

Known limits of the aim rule (found porting it, 2026-12-12; behaviour left as it is, for the refinement pass to start from):

- **The laid heading can jump.** A weapon pointing near straight down is laid toward the way the body faces by adding that way to its level part and taking the heading of the sum. For a weapon leaning against the facing the sum passes through zero and the heading flips: with the tip's limit at -0.83 (a 1.2 m tip gripped 1.2 m up), at about 0.18 rad of lean the laid direction jumps 68 degrees. The floor is applied again after the trailing, so the weapon as shown can make that jump in one frame.
- **Trailing lag in fast swings.** The weapon trails by the turn rate times its time constant (0.04 s + 0.035 s a metre): a longsword (0.9 m, 0.072 s) is 41 degrees behind its hands at 10 rad/s and 61 at 15; a greatsword (1.42 m, 0.090 s) 51 and 77; a pike (2.5 m, 0.128 s) 73 and 110. On a hit frame the blade can be well short of its target. A wrist that flips for one frame still moves a 0.9 m weapon by up to 0.42 rad in that frame at 60 frames a second (the 25 rad/s cap).
- **Roll about the shaft is not eased.** Only the weapon's direction is kept; each frame the hand is turned the short way from the motion's wrist onto it. A wrist that flips keeps the weapon's direction but can turn its edge about the shaft by up to half a turn in one frame.
- **Re-facing a figure.** The direction is kept in the world. A caller that turns or moves a figure at once (a new facing between turns, a teleport) must pass a time step over 0.25 s on the next `aim`, or the weapon trails round from where it pointed.

---

## 9. Rig fit at hero creation (`df-rig::onboard`, `df-table-host` `creation/rig_fit.rs`)

Built 2026-12-12. A newly generated hero's skeleton is fitted into the standard skeleton when its
rigged model arrives, so any rig source can be played by the clip library, the sockets and the hand
measure, not only one that already uses a convention of `skeletons.json`.

- **The fit.** `df_rig::fit_rig(glb, height_m, conventions, proposal)` returns a versioned
  `RigFit` (JSON, `RIG_FIT_FORMAT`): the node of every standard bone and tip, how the map was found
  (`FitSource`: a convention of the table, `inferred` from structure, or `advised`), the file's up
  and facing axes, the rest pose kind (T, A, I, other), the measured body (unit, hip height,
  widths, arm span, bone lengths), the seven sockets, both hands' measures or the typed reason a
  hand has none, and a report. Each convention of the table is tried first, then the structure
  (the joint tree, bind positions, mirrored limb pairs, which joints carry skin; no name is read).
  Every candidate is judged by the same checks, so a convention whose names put the left arm on
  the figure's right fails and the structural map is used instead.
- **The checks** (`FitCheckId`, each pass, warn or fail with its numbers): `one_skeleton`,
  `bones_mapped`, `chain_order`, `axes` (a file not Y-up facing +Z warns), `sides`, `symmetry`,
  `proportions` (only ever warns: short arms are flagged, not refused), `skin_coverage` (after
  `repair_skin`), `hands` (only ever warns: a hand with no measure takes the palm socket),
  `feet`, and `motion_smoke` (rest, a walk frame, an overhead strike and a crouch: finite, no bone
  stretched, limbs where the pose sends them, the skin with its joints). A fit passes when no
  check fails.
- **The advisor.** When the fit fails a check, `df-table-host` asks a `RigFitAdvisor` (a port):
  it is shown a `SkeletonOutline` (node indices, names, parents, bind positions, lengths, skin
  counts), the failed checks and the stated height, and nothing of the hero or the player. It
  answers a closed `RigProposal` (a node index for each standard bone, and the axes). The proposal
  is only a candidate: `fit_rig` judges it with the same checks, a proposal that does not pass is
  refused, and the next round is told which checks it failed. Rounds and time are bounded
  (`RigFitLimits`: 2 rounds, 45 s a round, 90 s in all). `DF_RIG_FIT_ADVISOR` picks the adapter:
  `text` (the default; the host's text service, so `DF_TEXT_BACKEND` picks the model behind it) or
  `off`. A faithful scripted fake drives the tests.
- **What is stored.** A passing fit is conformed (`conform_glb`): fitted nodes take the names the
  battle's convention has for them and the figure is turned upright at its roots, so the battle
  host and the client load it like any other rig. The fit is stored beside the model as
  `hero-<id>.rigfit.json`; the model's status holds a summary (`rig_fit`: state, source, warnings,
  failed checks, advisor, rounds, timing) and passes through `fitting_rig` and, when the advisor
  is asked, `advising_rig_fit`. Each step logs a `HERO_3D fit ...` line with its timing.
- **The fallback.** If neither the structure nor the advisor gives a passing fit, creation still
  completes: the model is stored as it came, the status says `fell_back`, and the battle does not
  load it, so the hero plays as its 2D standee, exactly as when rigging itself fails.
- **On the phone.** The studio view the phone polls (`LookStudioView::model`, a closed
  `HeroModelStage`: `generating`, `rigging`, `fitting_rig`, `advising_rig_fit`, `ready` with
  `fitted`, `fitted_with_warnings`, `advised` or `fell_back`, `failed`) carries the stage once
  the look is locked in; the locked-in screen says it in one plain line, and says the hero will
  appear as a standee in battle when the fit fell back or no model could be made. The host maps
  its status to the stage (`HeroModelStatus::stage`); the phone only says it.

`cargo run -p df-rig --example fit_report -- <skeletons.json> <model.glb> <height_m>` prints a
model's fit and report.

The fit goes by node index throughout: the copy under trial has every node named by its index,
so names that nodes share (generated files have them) cannot fail it. Of nodes that share a name
of the table, the name means a joint of the skin first. The count is told (`bones_mapped`,
`names_shared`), and the conformed copy shares no fitted name. The advisor's text requests are
background work at the Codex gate (`BACKGROUND_OPERATIONS`, kind `rig_fit`).

Open: a Claude Code connector needs a text backend the host does not have; a model in other
units is measured (`unit_m`) but stored unscaled; the account's copy of the model
(`accounts/<id>/models/`) holds the GLB alone, neither its status nor its fit.
