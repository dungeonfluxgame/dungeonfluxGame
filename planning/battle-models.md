# Battle models: rigged 3D figures and reusable animations

Status: design, 2026-12-08. Owner request: "use Tripo via fal.ai and then create a system where we can
adapt skeletons to the characters quickly so we can reuse animations, think this through and
analyze first". The owner chose Meshy on fal for rigging (2026-12-08).

## Why

The battlefield draws figures as flat sprites. Rigged figures make attacks, hits, falls and deaths
read as motion, and they suit the camera feel already built (`planning/battle-integration.md`). The
expensive part of animation is the clips, so every character must share them: an animation is
made or bought once and plays on any humanoid.

## Pipeline

1. **Reference sheet to mesh.** Crop the full-body front view from the character's sheet (Maren:
   `assets/playground/media/ref-6.png`), send it to Tripo `tripo3d/h3.5/image-to-3d` on fal
   (standard texture, detailed geometry, face limit 60,000; $0.55). Tripo's multiview endpoint
   wants true front/left/back/right views in fixed slots; our sheets have a front and a
   three-quarter view, so the single-image endpoint is the safer input.
   Tool: `development/battle-model-generate.py` (one call, recorded in
   `assets/battle/models/models.json`, never retried). Tripo returns the figure facing +X;
   `development/battle-model-turn.py --degrees -90` bakes the turn to +Z into the mesh, and the
   turned file `<id>.glb` is the one kept.
2. **Mesh to rigged mesh.** `fal-ai/meshy/rigging` takes the mesh's public GLB URL
   (`model_url`), `height_meters` and `skeleton_template` ($0.20; $0.32 with one animation).
   Every biped asks for the same template, `mixamo`, so all our rigs share bone names. Meshy needs
   a textured humanoid GLB facing +Z in an A- or T-pose, at most 380,000 triangles; an unriggable
   pose is refused and refunded. fal exposes no quadruped rigging (the wolf needs another route:
   Tripo's own API `rig_type: quadruped`, or a hand rig).
3. **Import.** A native tool reads the rigged GLB, matches its bones to our standard skeleton and
   writes the character's rig profile (below) next to the model. Models, profiles and clips are
   found by id through the battle manifest, never by a path in code.

## The standard skeleton and retargeting

The system has three parts, all in a new crate `df-rig` (pure Rust, no GPU, native and wasm; the
`gltf` library stays inside it):

- **Standard skeleton `biped`.** Our own bone ids, modelled on the VRM 1.0 humanoid set: `hips`,
  `spine`, `chest`, `upper_chest`, `neck`, `head`, and left/right `shoulder`, `upper_arm`,
  `lower_arm`, `hand`, `upper_leg`, `lower_leg`, `foot`, `toes`; fingers optional. A reference
  rest pose (T-pose, metres, +Z forward) defines each bone's rest direction.
- **Rig profile (per character, generated at import).** For each standard bone: the model's
  joint index, and the rotation that takes the standard bone's rest frame to the model's bind
  frame (the rest correction). Plus the hip height, which scales root motion. Bones are matched
  by the naming convention the rig was made with (a table per convention in
  `assets/battle/models/skeletons.json`: `mixamo`, `meshyrig`, `ue5_mannequin`, `unity_humanoid`,
  `vrm`), so a new rig source is a data entry, not code. Bones outside the standard set (Maren's
  tail, braids, horn rings) keep their bind pose; a later step may sway them procedurally.
- **Standard clips.** A clip stores, for each standard bone, its rotation as a change from the
  standard rest pose, and the hips' travel divided by hip height. Importing a clip from any rigged
  source (a Meshy library animation, a Tripo preset, a Mixamo download converted to GLB) runs the
  retarget backwards through that source's profile, so the clip library is independent of
  whichever rig it came from.

Playing a clip on a character: for each mapped joint, local rotation = bind rotation × correction
× clip change × correction⁻¹, and hips travel = clip travel × the character's hip height. Missing
bones (no `upper_chest`, no fingers) take their parent's share. About 25 bones a figure: cheap
enough to retarget every frame on the page, so no per-character baking is stored.

## Drawing and driving

- **Drawing (df-battlefield).** A skinned-mesh pipeline: per-vertex 4 joint indices and weights,
  joint matrices in a storage buffer, depth tested against the splats like the sprites, before
  the motion blur. Characters without a model keep their sprite or rim-lit stand-in.
- **Driving.** The server stays authoritative; the page picks clips from the server's feed, as it
  already does for effects: idle, walk along a move's path (speed from distance and time), melee
  attack, ranged attack, cast, hurt, dodge, fall/prone, death, get up. The event-to-clip table is
  data in the battle manifest. Clips crossfade over about 0.2 s; nothing snaps.

## Battle animation set

One clip per state below, bought once and shared by every biped through the standard skeleton.
Ids are Meshy library action ids (docs.meshy.ai animation library, read 2026-12-08); the first is
the pick, the rest are alternatives to compare. Walking and running come free with every rig call.
The trigger is the server's feed event the page already receives; the page only picks and blends.

| State | Trigger (feed) | Meshy clip |
| --- | --- | --- |
| Combat idle | between events, on the figure's own turn | 89 Combat_Stance (0 Idle off turn) |
| Walk | `move`, short paths | free walking clip (30 Casual_Walk, 21 Walk_Fight_Forward) |
| Run | `move` after `dash`, or long paths | free running clip (16 RunFast) |
| Sneak / crouch | `move` while hidden or Hide action | none verified; query the library (`search: sneak`, `crouch`) |
| Climb | `move` with height gained | 441 Climb_Stairs (438 Ladder_Climb_Loop for walls) |
| Jump | `move` across a gap | 86 Basic_Jump |
| Fall | `fell` | 366 falling_down, then Knock down if prone |
| Melee, one hand | `attack_roll`, melee weapon | 4 Attack (97 Left_Slash, 240 Thrust_Slash) |
| Melee, heavy | `attack_roll`, heavy or two-handed weapon | 237 Charged_Axe_Chop (128 Heavy_Hammer_Swing) |
| Unarmed | `attack_roll`, unarmed strike or natural weapon | 192 Right_Jab_from_Guard |
| Critical | `attack_roll` with `critical` | 242 Charged_Slash |
| Bow / crossbow | `attack_roll`, ranged weapon | 224 Archery_Shot (222 Draw_and_Shoot_from_Back) |
| Thrown | `attack_roll`, thrown weapon | 421 Over_Shoulder_Throw (239 Crouch_Pull_and_Throw) |
| Spell, attack or save | `spell_cast` | 125 Charged_Spell_Cast (129 mage cast for cantrips) |
| Heal / buff | `healed`, `temp_hp`, Bardic Inspiration | a soft cast: 130-137 mage casts, pick by eye |
| Parry / block | target of a missed melee `attack_roll` | 147 Sword_Parry (138 Block1) |
| Dodge | target of a missed ranged attack, passed Dex save, `disengage` | 156 Stand_Dodge (158 Roll_Dodge) |
| Hurt | `damage` | 178 Hit_Reaction (179 Hit_Reaction_1) |
| Big hit | `damage` from a critical, or over half max HP | 175 Face_Punch_Reaction_1 (7 BeHit_FlyUp) |
| Knocked prone | `condition_added` prone | 187 Knock_Down, holds its last frame |
| Stand up | `stand` | 344 Stand_Up1 |
| Down at 0 HP | `damage` to 0, `death_save` | 189 dying_backwards, holds its last frame |
| Death | `died` | 188 Fall_Dead_from_Abdominal_Injury (8 Dead) |
| Victory | battle won | 59 Victory_Cheer (403 Victory_Fist_Pump) |

Feed gap: `attack_roll` names the weapon but not its kind. The Lua attack resolution adds
`ranged` (already an attack option in `tactics.lua`), `thrown` and `heavy` to the payload, so the
page never guesses from a weapon's name.

Buying the set: fal takes one library clip per rig call, $0.32 each, so about twenty clips cost
about $6.40. Two cheaper routes: Meshy's own API applies up to ten library clips to an existing
rig per request (3 credits a clip; needs a Meshy Pro account), and Mixamo's free library uses the
same `mixamo` skeleton (needs an Adobe account; clips download as FBX, so a converter step).
Quadruped clips (the wolf: 1257 wolf_run_fight_forward, 1250 wolf_dead) are only on Meshy's API.

## Costs (fal, 2026-12-08)

Per character: mesh $0.55 + rig $0.20. Clips are bought once and shared: $0.12 per Meshy library
animation (697 biped actions) taken through a rig call. A first set of about ten clips is about
$1.20 plus $0.20 per rig call used to fetch them.

## Risks

- Robes, the tail and long braids skin poorly with automatic weights; the test on Maren shows how
  much.
- Tripo's output faces +X (turned to +Z by the turn tool) and copies the sheet's pose: Maren
  stands with her arms down, not in the A-pose Meshy asks for, so the armpits may skin poorly or
  the rig may be refused (refunded). An A-pose source image is the fix if it is.
- Faces and hands are the weakest parts of generated meshes.
- Quadrupeds (the wolf) need a route fal does not offer.

## Build order

1. Maren's mesh from Tripo: done 2026-12-08, `assets/battle/models/maren/maren.glb`
   (58,928 triangles, 0.98 units tall, textured with PBR maps, turned to face +Z).
2. Rig Maren with Meshy, `skeleton_template: mixamo`, plus one animation: done 2026-12-08 in 61 s,
   $0.32. `maren-rigged.glb` has 28 joints (`mixamorig:` hips to toes, no fingers, plus a
   `headfront` helper) and four weights per vertex. Clips `maren-walking.glb` (1.03 s),
   `maren-running.glb` (0.63 s) and `maren-action-125.glb` (Charged_Spell_Cast, 2.67 s) are kept
   as node tree and animation only (40-90 KB; the generator strips the duplicate mesh). Skinned
   frames look clean: arms lift overhead without tearing despite the arms-down source pose; the
   tail and robe have no bones of their own and follow the hips and legs, so the robe stretches
   in a deep crouch and the tail swings stiffly. Clip channels animate rotation and translation on
   every joint, so import keeps only the hips' translation.
3. `df-rig`: GLB skeleton import, convention tables, rig profiles, standard clips, retarget,
   with tests that move a clip between two rigs of different proportions.
4. Skinned figures on the battlefield, one clip looping.
5. Feed-driven animation states with crossfades.
6. A second character, to prove the clips carry over unchanged.
