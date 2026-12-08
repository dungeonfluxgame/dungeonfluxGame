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
2. Rig Maren with Meshy, `skeleton_template: mixamo`, plus one animation, to see the skeleton and
   its weights.
3. `df-rig`: GLB skeleton import, convention tables, rig profiles, standard clips, retarget,
   with tests that move a clip between two rigs of different proportions.
4. Skinned figures on the battlefield, one clip looping.
5. Feed-driven animation states with crossfades.
6. A second character, to prove the clips carry over unchanged.
