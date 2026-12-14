# df-anim: character motion goals

The owner's goals for character rigging, animation and physics in DungeonFlux battles. They cover
`df-anim` and `df-rig`. Prove each goal in the Rig Explorer (`scratch/rig-explorer/`) and get the
owner's approval there before wiring it into `df-battlefield`.

## The dream

A physically alive character system in the spirit of the active-ragdoll characters in GTA IV:
every character is always a physics body that follows its animation, and hits, falls and uneven
ground change how hard it follows instead of swapping to a canned ragdoll. Our own implementation;
never call it "Euphoria" in the product.

## The six goals

1. **Universal rig** for any character shape and size.
2. **Dynamic animation**, not only canned clips.
3. **Smooth tweens** between frames and between motions.
4. **Footstep IK** that plants feet on real ground.
5. **Realistic limb limits** so no limb ever bends past a human range.
6. **Ragdoll physics** for fun effects, growing into the active-ragdoll dream.

In an active-ragdoll system these are one pipeline, not six features:

```
clip or procedural motion        <- dynamic animation (2)
  -> transition blending           <- smooth tweens (3)
  -> foot IK and ground fit        <- footstep IK (4)
  -> joint limits                  <- limb limits (5), one table shared with physics
  -> physics body with joint motors <- ragdoll (6), always on, stiffness varies
  -> behaviors (balance, brace, stumble, get up)
  -> skinned onto any rig          <- universal rig (1)
```

## Refined goals and "done when"

### 1. Universal rig
- One standard skeleton per **body plan** (humanoid first, then quadruped and others), not one rig
  for everything.
- Measure limb lengths from each model and store clips relative to proportions, so one clip fits a
  halfling and a goliath.
- Detect bone naming automatically (Mixamo, Tripo, Meshy, hand-made rigs).
- **Done when:** a new model file plays every clip with feet planted and hands clear of the body,
  with no hand setup.
- **Open decision:** which body plans "any character shape" must cover.

### 2. Dynamic animation
- Authored clips stay the base; procedural layers go on top: look-at and aim, breathing and weight
  shift, hit reactions, and the physics layer.
- **Done when:** the same swing looks different depending on terrain, hit direction and body size.

### 3. Smooth tweens
- Inertialization on every switch.
- No bone moves more than 40° in one frame; no foot sliding.
- **Done when:** all clips and every clip-to-clip switch pass the Rig Explorer checks.

### 4. Footstep IK
- Detect planted feet and lock them (no skating).
- Fit heel and toe to the ground and lower the hips on slopes.
- Work on battle-map tiles, stairs and rubble.
- **Done when:** on a 25° ramp and on stairs, feet never sink, float or slide.

### 5. Realistic limb limits
- Swing-twist limits (a swing cone plus a twist range) for shoulders, hips, spine segments, neck
  and wrists, not only one-axis hinges for knees and elbows.
- **One limits table** read by IK, the animation clamp and the physics joints.
- **Done when:** no pose from a clip, IK or physics ever breaks the table.

### 6. Ragdoll, growing into active ragdoll
Build in this order:
1. **Limp:** deaths and knockbacks, using the shared limits table.
2. **Powered:** the physics body follows the animation; a hit lowers stiffness briefly, then the
   body recovers.
3. **Balance:** keep the center of mass over the feet; take a stumble step when it drifts.
4. **Behaviors:** brace for a fall, protect the head, roll and get up, writhe on the ground.

- **Done when:** a hit from any direction gives a different, believable stagger, and the character
  recovers or falls on its own.

## Where the code stood (2026-12-12)

| Goal | State |
|---|---|
| Universal rig | `StandardBone`: 22 humanoid bones; `skeletons.json` knows only `mixamo` naming |
| Dynamic animation | `df-anim` layer mixer, blend spaces, retiming, motion synthesis |
| Smooth tweens | `df-rig` motion inertializer; Rig Explorer cubic spline and spring smoother |
| Footstep IK | `df-rig` two-bone IK (Keel and native backends); `df-anim` foot placement on ramps and stairs |
| Limb limits | Joint guard: knee and elbow hinges 0–150°, collarbone limits; no shoulder, hip, spine, neck or wrist limits |
| Ragdoll | Rapier `Collapse` and `Knockback` (limp), `ActiveStagger` with joint motors (the seed of active ragdoll) |

At that date 8 of 29 clips broke the 40°-per-frame rule (`attack`, `throw_weapon`, `arcane_bolt`,
`divine_slam`, `dying_backwards`, `dual_blade_spin`, `sword_thrust`, `run`).

## Motion database

`assets/battle/models/motions.json` indexes fitted motion clips in `assets/battle/models/motions/`:
stances, gait cycles, attacks, defences, reactions, falls, spells, dances, taunts and other actions, each filed
under a weapon class (or under none, for any weapon) and a move from a closed list. `MotionDatabase`
loads it, fits every clip once (ends eased onto the guard or the lying pose it starts and ends in;
an overlay form with the turn taken out of the hips, for moves played over moving legs) and answers
by weapon class and move: the class's own clip, else the clip for any weapon, else none. It gives
the machine its stance, gaits and actions, and fills a `CombatCatalog`; a move it lacks stays
synthesized.

- **Built by** `cargo run -p df-anim --example build_motion_database -- <mocap manifest.json>
  <bvh folder> <motion-skeletons.json> <convention> <models folder>`. It converts each chosen,
  usable BVH of a generation run, cuts walks and runs to one looping cycle in place, corrects a
  backward-leaning trunk (up to 8°), and skips, with the reason, a clip with no database key or
  one that breaks the 40°-per-frame rule. The same input gives the same bytes. The fitting
  functions are `df-rig`'s (`StandardClip::{cut_gait_cycle, overlay_fitted, eased_to,
  trunk_pitched}`).
- **Gait cycles.** A walk or run is cut where its source repeats itself best: the two frames
  whose run-ups (a quarter of the cycle each) are most alike pose by pose. The loop is closed
  by cross-fading the cycle's last quarter into the frames that ran up to its first, so pose
  and velocity are continuous at the seam and the rest of the cycle is the source untouched.
  A cycle is fit only if no bone then turns over 40° in a frame and neither the hips' height
  nor the stride jolts more about the seam than 1.5 times the cycle's own worst elsewhere; an
  unfit take is skipped with the reason, and a gait's takes are numbered cleanest loop first
  (take 0 is the one a machine travels by). Built, per hip height a second: walk 1.31 (1.13 s
  a cycle, source gap 0.013), brisk walk 2.38 (0.83 s, 0.058), jog 2.69 (0.77 s, 0.186), run
  2.88 (0.73 s, 0.136), sprint 4.54 (0.60 s, 0.077).
- **Licence.** The clips are HY-Motion 1.0 outputs. They may be used commercially, but not outside
  the model licence's territory (it excludes the EU, the UK and South Korea), and must not be used
  to train another model. The owner accepted this for a US-only pilot. Every entry carries its
  source model, prompt, seed and licence note.
- **Takes.** A move may have several takes; `variation` chooses among them and is the caller's
  to own: 0 is the best, any number names take `variation % takes`. Nothing in the engine is
  random.
- **Emotes and spells.** Dances (`MotionKind::Dance`, 16) and taunts (`MotionKind::Taunt`, with
  the catalog's taunt and victory cheer) start and end in the guard; a dance has a stretch that
  loops (`MotionFit::Loop`). A spell (`SpellMove`) carries its measured shape (`SpellShape`:
  hands, direction, effort, whether it needs a free hand) and `spells(weapon, &SpellQuery)`
  lists by shape.
- **Built on 2026-12-12:** format `df-anim motion database 2`, 442 clips, 200 moves, 129 of
  them with more than one take.

## Integration

One door: `MotionDatabase`. No call here reads a file or the network; the caller hands over
bytes. Everything is in `df_anim`'s public API and builds for `wasm32-unknown-unknown`.

**At load (server, native).** Everything at once:

```rust
let database = MotionDatabase::load(&index_bytes, |file| read(file))?;
```

**At load (browser).** The index first, clips as they arrive (36 MB of clips are not fetched
up front):

```rust
let mut database = MotionDatabase::of_index(MotionIndex::from_json(&index_bytes)?);
for needed in database.missing_for_machine(weapon) { /* fetch needed.file */ }
database.insert(id, &clip_bytes)?;   // Ready, Waiting (its guard is not in yet) or AlreadyIn
```

`missing(weapon)` lists every file a class can play in fetch order (the machine's needs, the
poses others are eased onto, then every take); `missing_for_move(weapon, motion, variation)`
lists what one move needs. A move whose clip is not in is refused as
`AnimError::MotionNotLoaded { id, file }` by `answer`, `machine` and `MotionMachine::play`: a
typed "not yet", never a panic. Once every clip is in, the database equals the loaded one
(tested on the built database, clips given last to first).

**Per figure.** One machine, made once the class's guard and gaits are in:

```rust
let body = BodyProportions::standard(hip_height_m);
let mut machine = database.machine(&body, weapon, Handedness::Right, MotionMachineConfig::default())?;
let mut feet = FootPlacementEngine::new(FootPlacementConfig::default());
```

**Per frame.**

```rust
machine.set_speed(speed_m_s);            // or set_pace(Some(PaceLevel::Run1)); negative walks backward
let frame = machine.advance(dt_s);       // MotionFrame: pose, speed_m_s, phases, action, off_feet, events
feet.solve(FootPlacementFrame { rig, profile, pose: &frame.pose, figure_placed, terrain,
    phases: frame.phases, dt_s, stride_scale: 1.0, off_feet: frame.off_feet }, &mut locals, &mut worlds);
```

The caller moves the figure by `frame.speed_m_s` along its heading and turns it; the pose is in
place. `frame.events` reports `ActionStarted { id, interrupted }`, `ActionReleased` (the blow
lands, the spell leaves) and `ActionEnded`. Pass `off_feet` every frame and never call
`reset()` for a fall: the foot engine lets go of the feet and takes them up again by itself
(`FEET_HANDOVER_S`).

**Per move (a server cue).**

```rust
match machine.play(&database, motion, variation) {
    Ok(ActOutcome::Started | ActOutcome::Queued | ActOutcome::Refused) => {}
    Err(AnimError::MotionNotLoaded { file, .. }) => { /* fetch it; the machine plays on */ }
    Err(other) => return Err(other),
}
```

`play` takes the whole-body form at a stand and the overlay form (legs keep their gait) while
the figure is asked to travel. A looped dance, or a move at another rate, goes through the same
public calls the preview uses: `database.answer(weapon, motion, MotionFit::Loop, variation)?
.action()` (then `.with_rate(rate)`) and `machine.act(action)`; `machine.release_hold()` lets a
held or looping move go.

**Facts without playing (the rules side).** `database.answer(weapon, motion, fit, variation)`
gives a `MotionAnswer`: `length_s`, `release_s`, `evasion_peak_s`, `key_moment_s()`, `kind()`,
`takes`, `variant`, `loops`, `holds`, `body`, `starts`, `ends`, `travel`, `spell`,
`needs_free_hand()`, `answers()` (the attack lines a defence answers). `answers_to(&attack,
defender, variation)` pairs an attack with the defences that answer it and the lead that puts
each one's evasion on the release. `moves`, `moves_of`, `spells` and `weapon_classes` read the
index alone.

**What the game still does itself.** Skinning; the weapon's hold (`df-rig`'s hold solver, from
the pose this gives); the hand-over to the ragdoll and back (`MotionMachine::act_from_pose` for
the get-up); `df_rig::enforce_humanoid_limits` before retargeting a pose it made itself
(database clips already keep their knees and elbows inside their hinges); the duel planning the
preview does for its film (who attacks when, distance, step-in) belongs to the battle rules,
which have `answers_to` for the timing.

**What the preview does that a frame-loop caller cannot:** nothing for database moves. Facing,
aim, guard return and hinge limits are fitted when a clip enters the database; release and
end are in `MotionFrame::events`. The preview's own extras are its JSON request shapes, the
duel planner and the offline track.

**Proof.** `cargo test -p df-anim --example animate_any_model` plays every model of
`assets/battle/models/manifest.json` (sixteen today, none named in code) through this exact
loop with the foot placement on; `cargo run -p df-anim --example animate_any_model --
assets/battle [model id]` prints one line a model and weapon class.

**Licence limit.** The clips are HY-Motion 1.0 output: US-only pilot (accepted by the owner),
not for the EU, the UK or South Korea, and not for training other models.

## Blending

- **One stance a class, its arms by rule.** A weapon class's guard keeps its clip's legs, hips,
  spine and head; its arms are posed when the clip enters the database
  (`motion_database/stance.rs`, no file changes): each hand at a goal measured from the hips
  in half shoulder widths (sideways) and arm lengths (up, ahead), so the pose is the same on a
  goblin and an ogre, the elbow down and a little out, and half the clip's own sway of that
  hand kept. One-handed blade and haft, dagger, wand and thrown: weapon hand in front of its
  hip at navel height, free hand lower in front of the other hip. Shield: the left forearm
  level across the lower chest. Bow: lowered in the left hand (df-rig's socket), the right
  hand relaxed. Staff and two-handed haft: weapon hand at the hip, off hand before the chest.
  Two-handed blade and polearm keep the clip's arms; the crossbow's are carried 0.02 arm
  lengths further ahead. The guard for no weapon class is the clip's. The machine stands in
  this stance, carries it as it travels, and every one-shot move starts and ends in it: a
  move for any weapon (a dodge, a flinch, a fall, a taunt, a spell) is eased onto the guard of
  the class that plays it, fitted the first time that class asks (`MotionDatabase::answer`).
  `stance_tests.rs` holds every manifest model with every class to it.
- **Entry blends live in one table:** `CombatMove::entry_blend_s()` (`src/combat.rs`). A state
  or a move that starts lying 0.4 s; a reaction 0.1; a defence 0.15; going down, an attack or
  a spell 0.2; a utility move, taunt or dance 0.25. A move cut short or ended eases out over
  the same time.
- **Every start, cut and end is inertialised** in the mixer from the pose and velocity the
  body has; two poses far apart take longer than the time asked (no bone's offset is carried
  away faster than 15° a frame).
- **Feet by figure size.** The foot engines' distances in metres (heel, toe and edge
  margins, foothold reach and step, flatness, step clearance, lock release, the pelvis's
  rates; the planner's level step, sole plane, foothold search, toe gap and sole margin) are
  the 1.75 m figure's (0.9275 m at the hips) and are used by the figure's hip height over
  that one's. A sole longer than the tread it climbs onto stands on the ball of its foot
  (from 0.3 of the ankle-to-toe length behind the toe joint to past the toes), its heel
  behind the tread's edge; going down such stairs is not done.
- **Feet.** The foot engine takes each rig's own sole from its bind pose
  (`df_anim::sole_heights`: the ankle's and toes' heights over the rig origin), keeps
  both no lower, eases a swing that starts part-way and a foot put down in mid-swing, and
  hands the feet over when a body leaves them or gets up: while it takes them up again a foot
  the animation carries under the ground is held at the ground, so a body comes down onto the
  floor and not through it. A swing that begins again while the foot is in the air (a move
  starts as a foot steps) goes on from where the foot is. In a gait a machine gives it a foot
  as planted only while the ground holds its ankle (the ankle slides back at 0.75 of the
  ground speed or more): a foot still coming down, or rolling up onto its toes, is the
  animation's, or its lock would be left behind and the leg pulled straight. A swing shorter
  than 0.2 s (a foot a move shifts for a frame or two) lifts by as much less of the step
  clearance.
- **Paces.** The three walks use 62% of normal walk speed, normal and brisk.
  The three runs use jog, run and sprint. When the two increases are very uneven,
  the middle target uses their geometric midpoint. On the 1.75 m reference body
  the six speeds are about 0.76, 1.22, 2.21, 2.49, 3.24 and 4.21 m/s.
  `set_speed` blends on a common stride phase and retains the captured cycle speeds.
- **Weapon carry.** While a figure with a weapon travels, the arms that hold it keep 0.85 of
  the guard's hold over the gait's legs and hips (the chest 0.25, the upper chest 0.5); a
  one-handed class keeps its free arm's swing (`state_machine.rs`, `carry_mask`).
- **The engine-side test** is `battle_mix_tests::every_model_plays_a_battle_mix_smoothly_with_
  every_weapon`: every manifest model with every weapon class through walk, run, strikes on the
  run, parries cutting strikes, flinch, stagger, taunt, knockdown and get-up.

## The duel request

`df_anim_preview` renders two figures attacking each other with every attack dodged or
parried: `{"duel": {"database": {"index"}, "figures": [{"height_m", "hip_height_m",
"weapon_class", "rig"?, "left_handed"?} x2], "distance_m"?, "variation"?, "exchanges"?,
"fps"?}}`. The output has `distance_m`, `events` (each `attack_release` with its time) and for
each figure its frames and `machine_track` (each cue's `asked`, `outcome`, `fit`, `variant`,
`takes`). Development tool only; the game plans its own exchanges.

## Refinements owed

The three former DEV-12 regressions now run in the normal test suite.
The gait planner measures each leg for reach, keeps knees slightly bent through
extension and raises the pelvis earlier on a high step. The grip correction
preserves hand spacing after smoothing. The existing limits apply to all three
checks. The independent mesh audit still finds clearance issues on sharp risers.

Bounds that pass today and are not the rule (`battle_mix_tests.rs`):

- Velocity jolt through a blend: 30 over the clips' own holds; the rule wanted is 10. Worst
  23.3 (wren, a knee at the walk cue), 17.0 to 22.7 on the other models (most at the walk
  cue or as a backstep cuts a parry). With the feet's distances by figure size the goblin
  went from 24.7 to 22.0 and vex from 26.6 to 17.0; wren went from 20.2 to 23.3 and the
  ogre from 17.3 to 22.2.
- Bone step through a blend: 12 over the clips' own holds; wanted 10. Worst 8.8 (goblin, a
  knee as a strike ends), 8.2 to 8.4 on the other models (a bow figure's forearm as a parry
  starts).

Feet under the floor: all sixteen stand 0.000 m under on their feet and as the engine takes
them up after a get-up (the rule, 0.02 m, holds for both; the ogre's toes were 0.032 m under
getting up).

Not done:

- **Hands' path in a far blend** (a polearm whirls when a parry cuts a taunt): the mixer blends
  each bone alone; blending the arms in a body frame, or longer for hands far apart, is owed.
  Only the 15°-a-frame offset rate is in.
- **Strike started on the run:** the weapon's turn rate at the start and the release timing
  over a gait were not measured after the carry went in.
- **Weapon carry and eased starts were not seen on film** by this crate's author.
- **Stance arms were tuned by numbers and stick figures**, not on a skinned model: the checks
  are the skeleton's (wrists under the shoulders, in front of the chest plane, clear of a
  trunk oval and thigh bars made from the joints), so a hand inside a wide body's skin, or a
  weapon through a leg, is not caught. The battlefield applies the shield arm separately
  when a one-handed character carries a shield.
- **A move for any weapon is fitted for a class on first ask:** how long that takes in the
  browser was not measured.
- **Stand to walk** eases through the mixer; the arms' one-frame change at the walk cue was not
  re-measured.
- **Faster than the sprint:** `set_speed` over the fastest gait's speed plays the sprint faster
  than it was captured. Nothing limits the speed asked for, and how the legs turn there was
  not measured after the paces became the gaits' own speeds.
- **Planned footsteps** still treat the whole stance as planted. Each leg now uses its
  own length for heel rise and hip drop. The planner uses mean ankle and toe dimensions.
  The battlefield measures terrain under each boot separately after posing.
- **The pacer and the paced plan are not by figure size:** `GaitPacerConfig`'s accelerations
  and foothold slack, and `PacePlan`'s accelerations, are metres for any body.
- **Facing** is handled by the battlefield. The standalone engine still expects
  its caller to orient the figure.
- **`roll_dodge`** seed 703 is a stationary crouch. The battle motion API excludes
  this move until a valid take replaces it.
- **Short-swing clearance** (a swing under 0.2 s lifts by less) has no test of its own; the
  battle mix test fails without it (a knee jolts 47° to 50° as a parry cuts a strike).
  TODO(DEV-12).
- **Lying figures in the any-model table:** the 16 "any weapon" rows are over the limits only
  in a knockdown (a lying body's foot counted as planted: 12 to 25 cm of slide, 6 to 12 cm
  under), as before.
- **Joint limits** beyond knee and elbow hinges (`StandardClip::within_hinges`): none.
- **Defect 3a** (foot placement snapping in `db:<class>` scenarios): covered by the battle mix
  test only; no test of its own.
- **Cleanup:** `clip_from_poses` (`clip_io.rs`) still stands beside
  `StandardClip::from_poses`.
- **Lying and getting up:** nothing keeps a lying body's limbs over the floor; the weapon
  through the floor is the hold's (df-rig).
- **Loading in the browser:** `answers_to` leaves out a defence whose clip is not in yet; no
  byte budget or eviction.

## Project constraints

- **Rules decide, physics only animates.** Lua battle rules decide hits, deaths and knockback tiles;
  physics shows the character getting there and never changes where it ends up.
- **No changing turn timing.** A stagger or fall fits the time the server gives it.
- **Phone and TV match.** Seed the physics and use deterministic Rapier, as the dice do.
- **Performance:** about 8 characters in WASM at 30 FPS; target about 2 ms per frame for physics.
- **Swappable:** Rapier stays behind the `RagdollBackend` port.

## Build order

1. Shared limits table and humanoid body plan.
2. Fix clip snaps and lock planted feet.
3. Limp ragdoll using the shared limits.
4. Powered ragdoll that follows the animation, with hit reactions.
5. Balance and stumble steps.
6. Behaviors: brace, get up.
7. Battle integration after owner approval in the Rig Explorer.
8. Other body plans.
