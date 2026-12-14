# Battle models: rigged 3D figures and reusable animations

Status: built 2026-12-08 for the six heroes with models (see "Built"); design text below. Owner
request: "use Tripo via fal.ai and then create a system where we can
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

The system has three parts, all in the crate `df-rig` (pure Rust, no GPU, native and wasm). It
reads GLB with its own small reader (serde over the glTF JSON, binary chunk accessors), not the
`gltf` library: we need one skinned primitive, its skin and node animations, and the reader keeps
the wasm page small and its errors typed (`RigError`, `GlbCause`):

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

## Built

- **Clips are converted offline.** `cargo run -p df-rig --example import_clip -- <skeletons.json>
  <convention> <clip.glb> <id> <out.clip.json>` writes a standard clip (format `df-rig standard
  clip 1`, 30 frames a second, the planted foot's ground speed in hip heights a second). The page
  loads the small JSON clips once and parses each character's rigged GLB on load (its profile is
  built then, in milliseconds). `walk`, `run` and `cast` were imported once, from Maren's Meshy
  clips; every other character plays them unchanged. Each rig's own Meshy walk is kept only as a
  test cross-check (mean bone difference 0.2-0.9 degrees, worst 2.6-4.3).
- **Serving.** `assets/battle/models/manifest.json` (`df_battlefield::models::ModelManifest`):
  `characters` (model, `height_m`, convention), `clips`, the `states` table (a clip, a procedural
  motion or a named fallback per state), `locomotion` (`run_from_squares`, `square_ms`) and `art`
  (figure art id to character). A combatant's art comes from the sprites' own lookup
  (`SpriteManifest::art_for`), then `art` names its character. The host serves only listed files
  at `/battle/models/{*file}` (`df_battle_host::models`); models may be cached, the rest are sent
  fresh.
- **Height.** A model is scaled to its species' height at its size (the manifest names each
  character's `species` and `size`; the heights are `assets/battle/data/heights.json`, see
  "Scale"), so a Medium dwarf stays short.
- **Pace.** A modelled figure walks at its clip's speed: its time over a square is the square
  width over (planted speed x its hip height), held to `square_ms` [360, 1200] ms, and the clip
  plays faster or slower by the clamp so its feet do not skate; it does not hop. A clip's
  planted speed is measured over the frames a foot is planted, never over a run's flight. A move of three
  or more squares runs. Over the next four squares the speed target rises smoothly from
  89% to 112% of the species-adjusted run speed. Both ends apply the same time limits.
  Sprites keep 150 ms a square and their hop. Footsteps follow the same
  step time. Moves therefore take several times longer for modelled figures than for sprites.
  One function times a move for both ends (`animator::move_pace`, with `Pace::walk_ms` and the
  figure's `hip_height_m`): the page walks by it and the host holds by it.
- **The move hold** (`df_battle_host::models::{ModelTiming, MoveHold}`). After each paced tick the
  host sums, per modelled figure, the walks and actions (`animator::action_ms`) of the tick's new
  events, one after another as the page plays them, and holds the paced ticks for the longest,
  beside the dice hold, so no turn starts while a figure still walks or casts. Sprites add
  nothing. Measured: Maren running 12 squares holds 8132 ms (678 ms a square), 3 squares 2033 ms,
  2 squares (walking, held to 900 ms a square) 1800 ms, a cast 1667 ms, 12 squares then a cast
  9798 ms. Logs `BATTLE move hold level= who= squares= ms=` and `BATTLE move hold resumed level=`.
- **Cast timing.** A clip entry's `speed` (default 1) plays it faster as an action and its
  `release_s` (in the clip as imported) is when its effect leaves the figure: the cast plays at
  1.6 (1667 ms) and releases at 1.7 s, when the hands thrust forward at shoulder height (1063 ms
  played). The page starts
  a modelled caster's spell effects, lines and the targets' reactions at the release; sprites
  keep their own timing.
- **Bought clips** (owner approved, 2026-12-08; Meshy library, cut from fresh rigs of Maren's
  mesh, imported against each clip's own rest). A clip entry may play only a window of its clip
  (`from_s`, `to_s`, in seconds as imported) at its `speed`, release at `release_s` (its contact
  frame, inside the window), turn the figure off its aim by `turn_deg`, and `hold` its last frame
  as a lasting state. Played: `combat_idle` (89 Combat_Stance, the whole 1.67 s loop) for idle;
  `attack` (4 Attack, 0.35-2.4 s at 1.3 = 1577 ms, the blade lands at 1.08 s = 562 ms) for
  melee; `axe_chop` (237 Charged_Axe_Chop, the one overhead chop 3.3-4.9 s at 1.1 = 1455 ms,
  landing at 4.42 s = 1018 ms) for heavy and critical; `archery_shot` (224 Archery_Shot, one draw
  and loose 2.0-4.6 s at 1.4 = 1857 ms, loosed at 3.4 s = 1000 ms, side-on: `turn_deg` -90 puts
  the bow arm toward the target) for ranged and thrown; `hit_reaction` (178 Hit_Reaction,
  0.1-1.6 s at 1.85 = 811 ms) for hurt, parry and dodge; `dying_backwards` (189, from 0.35 s,
  1850 ms, held) for down and death. Down becoming dead keeps the held fall; getting up from it
  fades over 900 ms. Impacts, sparks, the two-shot and the server's move hold are timed from the
  same data (`release_ms`, `action_ms`), so no code changes when a window is retuned. The dice
  moments play in the tray before the outcome and are held separately; they are not tied to
  the swing. The six-character sheet at the stance, each hit frame, the hurt and the fall's end:
  `artifacts/tmp/df-rig/clips-{front,side,three-quarter}.png`.
- **Grounding** (`animator::ground_lift`, `sole_contact::fit`). Each boot has its own set of
  weighted mesh samples around the ankle and toes. The page checks the terrain below each
  sample, translates the root to the supporting tread and bends the leg on the higher tread.
  Swing clearance fades that leg out of the root correction. Large height discontinuities
  are discounted to keep walls in a scanned level from lifting the figure. A fallen figure
  uses the full body support samples and the physical fall path described below.
- **Facing.** Between actions each standing figure (model or sprite) turns at 9 radians a second
  toward its nearest living foe on the grid (`motion::nearest_foe`: squares apart with a diagonal
  counting one, then straight distance, then id; foes at 0 hit points, unconscious or dead do not
  count), following it as it walks; it first faces that foe when placed. An attacker or caster
  holds toward its target for 1.8 s from when it acts. A prone, down or dead figure does not
  turn. A new foe faced logs `recipe=anim:<id>:face part=foe:<id>`.
- **States** (`df_battlefield::animator`). From the feed: `attack_roll` by its cue (melee,
  `heavy`, critical, ranged, `thrown`; a spell's attack roll is acted by its `spell_cast`), a
  missed target parries (melee) or dodges (ranged) as the blow lands, `spell_cast` casts and the
  caster turns to its target, `damage` plays hurt when the target's hit flash shows (at most
  1.5 s later without one). Base states: idle, walk or run, lying for prone, the held fall for
  down and dead. Actions play once over the base; everything crossfades over 200 ms; the heading
  turns at most 9 radians a second.
- **Procedural fallbacks** (named in the table only where no clip exists; kept for a manifest
  without the bought clips): idle is breathing on the rig's own bind pose, arms down; prone is
  procedural lying (buckles at the knees, then tips back over 900 ms); melee is a procedural strike in time with the lunge
  (450 ms), kept inside natural joint limits: the elbow bends first, the upper arm lifts forward
  to about 25 degrees below level with the forearm up by the head as the hips and spine turn back,
  then chops forward and down as the elbow straightens and the hips, spine and chest turn and lean
  into the blow (rendered for the party at front, side and three-quarter views); melee_heavy, critical, ranged and thrown fall back to it; parry and dodge fall back to
  hurt, a procedural flinch laid over the base (400 ms); prone is procedural lying; down and death
  fall back to prone.
- **Drawing** (`model_stage`, `model.wgsl`). Six vertex streams (position, normal, tangent, uv,
  4 joints, 4 weights), this and the last frame's joint matrices in a per-figure storage buffer, the base
  colour decoded by the browser at most 1024 px a side (about 5.3 MB with mips per character), and
  the normal and metallic-roughness maps when the GLB has them (flat otherwise). Lit by a
  hemispheric ambient (sky over ground by the normal), the key light with a roughness highlight,
  and a rim in the figure's side colour (`sprites::side_rim`) from its outline; a soft contact
  shadow ring under each model on its base (`status::add_base_shadow`). Tinted, greyed, flashed
  and faded like the sprites, depth-tested against the
  splats and drawn after the bases and before the effects and motion blur.
- **Conditions on the body** (`status::{BodyLook, body_slots}`). The vfx manifest's `body_looks`
  maps a condition to a look as data (blood, veins, embers, frost, shimmer) drawn in the model
  shader in the condition family's colour; the dead wear none. Renders:
  `artifacts/tmp/df-rig/{lighting,condition-looks}.png`.
- **Effects from the body** (`animator::{BodyAnchors, body_anchors, release_pose, release_hand,
  aim_turn}`, `ModelStage::{anchors, release_point}`). A modelled figure's missile or spell leaves
  from its posed release point (the weapon hand, the bow hand, or between the hands for a cast),
  facing what it aims at, at the release; impacts land on the target's posed chest; melee sparks
  sit at the weapon hand's reach. Sprites keep their anchors. One skeleton walk a frame.
- **Camera.** An attack or spell by or against a modelled figure gets a low two-shot
  (`Cinema::two_shot`, `feel::Kick::TwoShot`, `follow::lean_into`): eases in over 550 ms, holds
  through the blow and 700 ms after, eases back over 1 s, never below 0.35 rad pitch or the lowest
  eye, kept out of dice moments, the opening and finishers. A critical gets a 0.3x slow-motion
  beat (90/330/160 ms); a kill keeps the death beat. Logged as `feel:two_shot` and
  `feel:slow_motion` effect lines and `BATTLE feel start kick=` lines.
- **Frame time** (`PerfPanel::log_entries`). Every 5 s the page logs `BATTLE vfx start ...
  recipe=perf:frame part=presented-fps|interval-us|worst-us|cpu-us|gpu-us|gpu-<span>-us seq=<models
  drawn>` (duration holds microseconds; frames for presented-fps). Native bench, six models
  (351,392 triangles) at 1920x1080 on an RTX-class GPU: 1.0-1.56 ms a frame submit to idle; the
  animate, pose and skin-matrix work for all six about 22-24 microseconds a frame. Characters load
  lazily (only those the battle's figures need) and in parallel; a figure keeps its sprite until
  its model is ready and when its model fails. A modelled figure keeps its base, soft shadow
  and status looks.
- **Logs.** Through the effect log as `BATTLE vfx` lines: `recipe=anim:loaded:<character>
  part=bones-<n>-of-22 duration_ms=<load ms>`, `recipe=anim:failed:<character>`, and each change
  of state `recipe=anim:<figure>:<state> part=from:<state>/clip:<clip or procedural:kind>
  [/fallback:<states>]` with its start and length.
- **Outcomes wait for their dice (repair round 2).** The page queues a read's dice moments
  first and predicts each roll's reveal (`DiceQueue::reveals`, `dice_moment::outcome_at`). A
  line's actor starts so its effect leaves its hand (a modelled spell or missile) or its blow
  lands as the roll deciding the line lands; a sprite's effect starts then; a hurt waits for the
  roll that hit; a fall, a death and the turns away from the fallen wait for the read's last roll
  (`held_poses`); the read's kicks wait for its first roll and its numbers for its last
  (`cinema::Landed`). The DM's line waits for every roll queued plus 400 ms, then caption and clip
  start together for the whole clip and its beat (`feel:caption` start and end lines); the host
  holds its ticks from the dice hold's end for the line's time left
  (`dice::CaptionHold`, `BATTLE narration caption hold`). A modelled actor's own gesture is the
  wind-up: its effect leaves at the release, the glow building before it. A walker passes beside
  anyone standing on its path (`motion::around_occupied`). A modelled figure's label stands over
  its posed head bone. A replay seek drops the queued dice moments and replays no earlier roll,
  and the host's dice and move holds count only what plays after the seek (`clear_to`). Dev check
  of falls: `--preset heroes_fall` (two Ogres): on an open 18 by 20 grid seed 1 downs Wren, Maren
  and Lyra; seed 4 downs Bram twice and Wren, and Kaelen lands a melee critical (the axe chop).
- **Repair round 3 and the pause screen.** A fall, a death and their sounds wait for the last
  roll leading to them (the damage die), the panels too: the turn order, the plates and the feed
  tell nothing a queued roll still decides (`dice_moment::told_by`), and the tray's hit points
  show the change only once its die lands. A spell's cast is timed so its release lands as its
  attack or save die does, and its bolt leaves the caster's hands then. Name plates point just
  over each model's crown (from its head bone) or a picture's top, with no metre lift in `hud`.
  A throw plays the melee arm (`thrown` falls back to `melee`) until a throw clip is bought. An
  opening's initiative throw stops once a later turn is under way. Dev preset `heroes_fall` is
  three Medium Berserkers (Large Ogres find no path on the church's narrow floor); on the church
  level (34eb266d), seed 19 downs Bram at tick 56, Vex lands a melee critical at tick 69 and Bram
  swings his Greatsword (heavy) at tick 112; seed 16 kills Kaelen (tick 201) and Lyra (tick 214).
  The pause screen (`pause`, `pause_page`): while the battle is paused a play clock stands still,
  so dice, walks, effects and the DM's caption resume where they stopped; sound is suspended;
  idle figures and pictures keep breathing; the scene greys, darkens and softens in the post
  pass; the screen tells only what the panels show and rises clear of a dice moment's tray. The
  host freezes its dice, move and caption holds while paused and moves their ends on by the pause
  when it resumes (`BATTLE pause resumed`; round 4). Logs `feel:pause` part `pause` and part
  `overlay`, start and end with durations.
- **Repair round 4.** A paused hold never runs out: polled while frozen it stays held, so no turn
  starts before the die lands. A music cue or stinger carries the feed event it marks (`at_seq`)
  and the page plays it once the roll deciding that event lands: the hero-down stinger waits for
  the damage die, a critical's for its attack die, victory and defeat for the last blow's. Every
  rules event reads as a sentence in the feed (`feed_words`, a test walks every `state.emit` in
  `assets/battle/rules`). While paused the screen dims the panels and the turn order and hides the
  name plates, banner, caption, floating numbers and turn sweep; the tray stays above it. A
  repeated advantage reason shows once. Plates rise at most two plates' height and a plate with
  no room fades until there is (the acting one's stays); the turn order is a panel they avoid.
  A figure without art shows the turn order's stand-in (silhouette shadow and initial) on the pause
  screen. One log clock: every page `BATTLE vfx` line's `at_ms` is the page's (wall) clock and a
  part the battle's clock timed adds `play_ms=` (dice, figures, effects, captions). The logged
  `interval-us` is a smoothed average, so a short hitch lowers the chip but barely the log.
- **Directed battle shots (2026-12-12).** The follow camera selects a repeatable
  lens and angle for each action (`follow/take.rs`). It checks both subjects against
  the HUD, the scenery and other figures before choosing the direction of the move.
  A wide lens follows movement or establishes an area. Duels use a profile, reverse
  or shoulder view. The camera moves inward on the stage clock and pulls focus from
  the acting figure to the opposing upper body around contact. A cut clears motion
  history. Landing and victory have separate framing and the winners get a slow push.
  The optical lens reads scene depth and retains sharp world dice. The graphic tilt
  band still spares all figures. The battlefield exposes the chosen take, lens in mm,
  aperture and focus in metres on the camera status attributes.
- **The TV camera, layout and focus (2026-12-08).** The follow films the acting figure, not the
  party: `follow::compose` frames it at a third to a half of the view's height (aiming at 0.42)
  from about 29° down (43° for an area spell), turning only for a two-shot, which it sees from
  behind the actor's nearer shoulder with both figures in frame. A walker is framed 0.6 s ahead
  of itself, and an area spell pulls back just enough to show its area. The pose (look-at point,
  distance, turn and tilt) glides on critically damped springs, about 0.8 s with ease in and
  out, the short way round. Its eye stays over the roof cutaway's cut and the floor by the
  clearance; Home is the only whole-battle view. Following, the feel's own two-shot is not
  queued (the follow frames the pair), and a dice moment keeps the shot: the tray sits in the
  lower left corner, a quarter of the page wide. Logs `feel:camera`: a start line with the
  planned `distance_m`, `figure_px`, `view_px` and `pitch_deg`, and an end line once the glide
  settles with the distance and the figure's height measured on the filmed frame.

  No other figure blocks the shot: of the turns the follow may film from (near its current one,
  or behind either shoulder of a two-shot's actor), it takes the one with the fewest standing
  figures in its way, that is nearer the eye than 2.5 m or nearer than a filmed figure and over it
  on the screen. One still in the way fades to a quarter (its model dithered, its base and plate
  with it) over 0.3 s, and back as it clears. A two-shot holds both figures even twelve squares
  apart: it may look from almost behind the actor, at the actor, and a little lower (about 23°)
  so a far target stays under the frame's top; under a roof cut it looks down more and refits at
  that tilt, so the target never leaves the frame (under a cut 5.5 m up, a target 18 m away
  leaves the actor a fifth of the height, the most both allow).

  The default page is a TV presentation: the level and keys panel, the feed, the look settings
  and the performance chip are hidden until the backquote or F2 key (or `?dev=1`) shows them
  (body class `dev-panels`, logged `feel:dev_panels`). Every key works while they are hidden.
  What stays keeps a 5% TV-safe margin: the smaller banner and the DM's line top centre, a
  slimmer turn order right, small name plates (no kind or hit point numbers), and the dice in the
  lower left. Name plates keep clear of the dice tray. Sound starts at load where the browser
  allows; otherwise one quiet note asks for any key or tap, and never comes back once sound
  plays.

  The tilt-shift focuses on the figures (`focus`): its sharp band spans the screen rows of
  every figure in view, plus a margin, eased over 0.5 s. With the camera looking down, rows
  are depths, so only the floor and the room nearer and farther than the fight soften. Each
  figure's own box (at most 16, the acting figure first, fallen ones lying) is also kept out of
  the blur, so no figure softens while the band eases. Strength by shot: the whole battle keeps
  the settings' blur, the close follow 45% of it, and a view from straight above none. The
  settings' "Focus on the figures" toggle switches back to the fixed screen band. Logs
  `feel:focus` (subject, `far`, `near`, `figures`, `blur_px`) when the subject changes or the
  band moves by 6% of the screen. The post shader is `post.wgsl`, held to the shader tests'
  uniformity rule.

  An attacker's swing is chosen by weapon and style, never by the roll: it starts before the die
  lands, so a critical hit swings like any other blow, and its slow motion begins as the blow
  lands, after the reveal. A model's name plate points just over its own crown: its head bone
  plus the height its crown stands over that bone in its bind pose (`Footing::crown`), so a
  crouched stance lowers it and its base does not move it. An ended battle's pause screen
  shows "Victory" or "Defeat" and the rounds fought, never before the die that ended it lands.
  The pause screen's party fits an 800 px screen. The perf chip's rate is the recent frames over
  the time their intervals span, so a steady 30 fps reads 30.
- **Effect coverage (2026-12-08).** Every spell (230), weapon (38, every hero sheet's among
  them) and stat block action (266) has its own entry in `vfx/manifest.json`, with a form for
  each cue it makes, and 38 class features the rules emit as events (`rage`, `sneak_attack`,
  `divine_strike`, ...) have a look under `features` (the feed makes each a cue with
  `CueView::feature`; the host rereads the keys when the manifest is saved). Eight families
  join the sixteen: steel (weapons; slashing and piercing), earth, holy, moon, shadow, hellfire,
  venom and nature, and nine forms: chain (lightning leaping on from target to target), breath,
  smite, smoke, ward, and four blows, thrust, smash, claw and bite, besides slash. A blow is a
  swing ribbon along the attacker's arc timed to its clip's release (`BLOW_AT_MS`), landing with
  its impact (`damage_impacts`: a cut for slashing, a puncture for piercing, a shock for
  bludgeoning, thunder and force, a flare otherwise) and, when it deals a second damage, its
  rider's flare (a hell hound's bite burns). A shared action id (`bite`, `claw`) is shaded only by
  what all its creatures share; a creature's own extra damage is its cue's damage type. An
  action that casts a spell looks like that spell; one whose damage the data does not give takes
  its cue's damage type's family. `every_spell_weapon_monster_action_and_feature_has_its_own_look`
  (df-battle-host) fails when the rules gain an id the manifest lacks, or the manifest names one
  the rules do not. The gallery plays every look without a battle that makes it: `?gallery=1`,
  or E with the tool panels shown, plays each entry for 3.2 s between the first standing hero
  and foe on the current level, as the cue it makes most (an area round the foe, a shot, a blow,
  a mark), filmed as a two-shot, with a caption naming its id, cue, form and family; the arrows
  step back and on (left, right) and keep to one family after another (up, down). Each look is
  logged as `gallery:<section>:<id>` beside its effect's own lines.
- **Evaluation round 6 (2026-12-08).** A feature an attack delivers (a Sneak Attack, a smite)
  waits for that attack's die, whichever side of it the feed tells it
  (`dice_moment::delivering_attack`), and takes its form from the delivery: a strike accent
  (thrust, slash, smash, claw, bite) rides a ranged attack as a glowing bolt in the feature's
  family, and stays its swing on a melee one (`VfxManifest::delivered`). A blow struck from
  beyond reach (Arcane Hand's smash) comes down at its target. The follow keeps the filmed
  figures inside the free part of the screen (`follow::Frame`): inside the TV-safe margin, left
  of the turn order and of the tool panels (read from the page each frame), and out of the dice
  tray's corner and the other panels where a turn of the camera can; it slides its look-at so
  the subject sits in the middle of that area. It scores each turn by the sight lines from the
  eye to the figures' middles and heads that pass through solid squares (2.5 m tall) or walls
  on the grid (`follow::Scenery`); with the view cut on, what the cut clears no longer counts.
  The keys, a drag and the wheel hold the camera on the stage's clock (a pause used to stretch a
  4 s hold by its length), a new turn takes the camera back, and every hand-over is logged
  (`feel:camera` part `follow/suspended|resumed/focus:/reason:`), as is a camera left filming
  no one (`none/focus:`). At the battle's end the follow frames the winners standing. The
  tray, pushed in on its dice, moves back inside the TV-safe area (`dice_mesh::kept_on_screen`);
  it sits at 12% from the left, and its stamp is centred on it, breaking between words past
  34vw. The pause screen shows one chip per hero, its most severe state (dead, down with its
  saves, else its most severe condition), never broken inside a word. The open gallery pauses
  the battle on the host and plays on; closing it resumes the battle.
- **Turn-order status glyphs (owner request, 2026-12-08).** Each row of the turn order shows its
  combatant's conditions and effects as small round badges between the name and the initiative,
  each a line glyph tinted by kind (harmful ember red, helpful gold, neutral such as concentrating,
  hidden and invisible pale silver), most severe first in the pause chip's order, four and "+N"
  for the rest, slightly larger on the acting row. The glyphs are data:
  `assets/battle/ui/status-glyphs.json` (id, plain name, kind, SVG path), built into the page; a
  state without a glyph shows its initial by a dot. Each badge is named by the state's plain name
  (title and `aria-label`). A glyph pops in and fades out over 200 ms without changing the row's
  height; a dead row shows none. A row's change is logged `feel:status_glyphs` (part
  `<actor>:<states>`).
- **Roll for initiative (owner request, 2026-12-08).** The opening's initiative beat now shows:
  the rules roll initiative and start the first turn in one read, and the page dropped the
  held throw as a turn already under way; while the host holds the opening its throw now keeps
  its moment, held or playing, and an opening that ends before its throw drops it. The throw
  beat shows a "Roll for Initiative" card in the pause screen's navy and gold, right of the
  middle and left of the ladder, a row per roll (one per group of alike foes) in the order the
  cards came: a d20 tumbling until its die comes to rest in the tray (by 85% of the beat at the
  latest), the owner's name (2.6vh), the bonus, and the total in bold gold (3.4vh), which pops
  as the die lands, and the notes: a natural 20 (gold) or 1 (grey), Advantage or Disadvantage
  and why, a group's shared roll, a tie kept in the encounter's order. The order beat (1.6 s)
  sorts the rows into the turn order, with the words of what changed it, while the ladder fills
  in, then flies each into its ladder row. About 5.5 s in all (the tray's throw, about 3 s, the
  order and the first turn's call). The host's hold stands still while the battle is paused, as
  the page's opening does. Logged `feel:initiative` (`card`, `throw`, `settle`, `sort`,
  `handoff`) and `BATTLE intro hold frozen|thawed`.
- **Patina (owner request, 2026-12-08).** The post pass lays a light patina over the graded
  picture (`patina`, `post.wgsl`): dust motes in the air between the camera and the fight, in
  three layers, the near ones larger and softer, each drifting and glinting slowly and brighter
  where the picture is lit, sliding with the camera's turn, tilt and pan (near ones most); they
  are the air's dust, where the world's own (`vfx_stage`, 36 small motes over the battle area that
  figures hide) is the room's. Soft light shafts fan from the sun's side above the screen, two
  slow sets of bands breathing, let through where the picture toward the sun is bright and
  strongest looking toward the sun. A fine film grain changes 24 times a second, strongest in
  the mid-tones. A warm falloff darkens the edges, deeper while the battle is paused. The motes,
  shafts and grain keep off every figure's box (`focus::clear_of_figures`); the dice tray is
  drawn after the pass and the captions, plates and pause screen are HTML, so they stay clean.
  No chromatic aberration, lens dirt or flicker. Each scene sets its own under `post.patina`:
  the church sunlit (dust 1.0, shafts 0.55, grain 0.03), the barn dim and rainy (dust 0.3, no
  shafts, grain 0.05, a deeper edge). The tool panel's "Patina" section switches it and sets its
  amounts; each change is logged `feel:patina`.
- **Grid lines and figure bases (owner request, 2026-12-08).** The grid no longer drapes bump
  by bump: each square side is one straight line (`grid_glow::grid_edges`), fitted through the
  side's four drape points, raised until none stands above it, plus 4 cm; lines meeting at a
  corner on one level share its height, and floors more than a step (0.3 m) apart keep their own
  lines. The grid on the TV is now a quiet hint (owner, 2026-12-08: the phones carry the exact
  grid; `grid.wgsl`): a hairline (a pixel wide, never over 1.5 cm) of muted parchment gold,
  added to the picture, drawn as a cross at each intersection, its arms 22 cm along each side,
  the sides between at 22% of the marks. The marks rest at 0.22 opacity with a 3.5 cm glow
  rising from them (0.45 of the line at its foot). The light gathers round the acting figure
  (1.25 times within 2.5 m, down to 0.12 by 10 m; it glides after a walker with a 450 ms time
  constant and eases in or out over 600 ms when no one acts). A move's path or an area's squares
  light up for 800 ms (rising over 180 ms, up to 3.2 times as bright, the sides between filling
  in), logged `feel:grid:highlight`. The reveal ripple stays, its flare at 0.4. L switches to the
  full lines (every side whole, 0.5 opacity, a 9 cm glow) and back. The height marks start
  hidden (G shows them): opaque near-black wall ticks floating over raised rubble read as navy
  slabs (evaluation round 5); shown, they are translucent 4 cm lines on the higher floor (wall
  ticks 0.5 opaque, climb and drop edges 0.6). The opaque side discs give way to smoke
  (`bases`, `bases.wgsl`): per figure a pool fading out by 0.4 of a square per square of its
  space, curling once in about 90 s, a mist ring drifting out of the middle every 7 s, and a low
  wisp (0.9 of the radius tall) leaning at the feet; heroes a greyed teal, foes a dim ember, at
  most 0.3 opaque so the floor shows through. The acting figure's is 1.4 times as dense and
  breathes 20% over 2.6 s (eased over 0.6 s); a downed or dead figure's drains to grey 0.2
  opaque over 1.6 s, its rings fading. Each figure runs its own clock (offset from its id), and
  fades with it when it stands in the camera's way. One instanced draw in the marks pass,
  procedural noise only.
- **Directed takes.** The follow camera selects a lens and a path for each shot
  (`follow/take.rs`). Ranged actions with room for two shots use the release and
  impact times to cut from the draw to the receiving figure. An insert shows its
  subject alone, and a critical melee shot keeps both participants. The models
  continue to animate during a cut. Camera visibility leaves the combat grid,
  roll and hit times unchanged. The quiet grid and selection rings clear on
  close shots. Use L for full lines or I for inspection. A die stays on its
  original patch of floor across the edit. Its repeated face label hides if it
  would cover the result card.
- **View cutaway (2026-12-08).** The close follow's lens sat in grass, rubble and walls, which
  filled the frame with blur. A cut through the scan clears what stands between the camera and
  what it films: a capsule round the acting figure and its two-shot target, a walker's way ahead
  or an area spell's ring (every combatant once the battle is over), 0.6 m round each figure,
  cut wherever it is nearer than them by more than 0.6 m, and everything within 2 m of the lens
  (less for a subject nearer than 3.3 m). Splats lower than 0.25 m above the subjects' highest
  feet are the floor and stay, and so does everything behind the subjects. Each edge (the
  outline, the depth limit, the near clearing) fades over 0.3 m: a splat on it keeps the rest of
  its opacity, never a stipple, and a splat whose largest deviation is over 0.1 m is cut wherever
  the cut reaches it, since a big blurry splat half faded read as dirt on the lens in the end
  shot (review, 2026-12-08). A splat's own size (three deviations, when the footprint cull can
  read the scales) widens the outline for it. The volume fades in and out over 0.4 s and glides
  to a new subject in about as long. On by default following and on a held combatant; on Home's
  whole-battle view and a free camera the capsule runs across the whole grid away from the eye,
  so the roof and walls before the battle area go and the floor and everything past its far edge
  stay. It replaces the roof cutaway as the way the camera sees the fight (owner, 2026-12-08:
  keep the ruins above the cut line): the roof cut is off unless a scene's `cutaway.on` says
  otherwise, C toggles it only with the tool panels shown, and the eye's lowest height is the
  floor's clearance alone. The cut happens in CounterSplat's depth-key pass (the vendored crate's
  `sort::ViewCut`, beside the roof cutaway's `Cutout`), so a cut splat leaves the colour and the
  depth the grid, figures and effects are tested against alike; an edge splat's opacity goes
  through the crossfade shares, which are all written again while the cut is on. Added cost,
  measured natively with a 3 M-splat sort on this machine's GPU (wall clock over 36 alternating
  rounds, the cut evaluated for every splat while cutting none): 3.66 ms off, 3.62 ms on, inside
  the noise, so well under 0.5 ms; cutting splats only shortens the sort and the draw. X toggles
  it with the tool panels shown. Logs `feel:view_cut` when its subject changes (part
  `subject:<camera subject>/from_r_m:/to_r_m:/floor_y_m:/ease_s:`, `subject:ended`,
  `subject:battle`, `subject:none`, or `off`).
- **Weapon attacks (owner request, 2026-12-08: "the ranged attacks and melee attacks look
  ugly").** Only how they look changed; every part's start, end and landing (`ready_ms`, the
  contact `BLOW_AT_MS` after the wind-up, the `Landing` records the sound cues read) is as
  before. A swing (slash, smash) is a short smear (`vfx_play::draw_blow`): its head runs round
  an arc about the attacker's shoulder through the weapon hand at the contact (`Place::hand`,
  the clip's contact pose; straight at the target unposed), the blade's middle 0.35 m past it,
  from 100 ms before the contact, speeding into it, to the end of an 80 ms follow-through; its
  tail runs 70 ms behind, so the smear shrinks to nothing once the head stops, and grain eats
  it from the tail over 110 ms (`Swing` mask: thin at the tail, a hot edge line over a faint
  streaked body). A slash cuts from high on one side, tilted 0.55 rad, down across the
  contact; a smash comes over the shoulder down onto the target. A stab (thrust) is a 0.38 m
  tapered streak driven in at the chest, stopping 0.1 m short, with a 140 ms glint: never a beam
  across the gap, and within 0.6 m of the chest whatever the gap. A claw rakes three thin
  streaks down across the chest; a bite's jaws are 0.3 m and close over the contact. A miss is
  a whiff at half strength (a stab or claw slides 0.2 m aside) and strikes nothing. A weapon's
  hit (`draw_strike`: a cut, puncture or shock impact; a flare stays the spells' look) is a
  110 ms flash 0.13 to 0.22 m each way, its mark at 0.24 to 0.36 m fading by 70% of the impact,
  sparks (7 for a cut, 5 a puncture, 4 a shock) flying out at 2.4 to 4.2 m/s under gravity for
  240 ms as tapered streaks, and for a puncture or shock a puff of grit; a miss lands a little
  dust and a faint ripple, never sparks. A missile is its model (an arrow's shaft 16 mm, its
  fletching pale) with a soft tapered streak behind it, at most a fifth of its flight and
  1.2 m, at 0.6 strength. The shapes: a ribbon turns to the eye about the path at each point
  (the mean of the stretches meeting there), so it bends without a crack; the trail mask tapers
  to its tail. A neutral family's sparks burn warm and its grit is earthen (`Spark` and `Puff`
  masks); a coloured family keeps its colour (a flame blade's sparks are fire). Steel is a cold
  silver-white (core 2.3, 2.3, 2.5; edge 0.5, 0.5, 0.58: green never leads, since a cool light
  added over the grass read mint) and physical a brighter dust (core 0.95, 0.88, 0.76).
  The smear follows the weapon hand's contact pose, not the hand frame by frame; following the
  posed hand each frame needs the model stage's anchors passed into `VfxPlay::build`.
- **Footstep dust (owner request, 2026-12-08: "add a step dust cloud at the players' and NPCs'
  walk, for ambience").** Every figure walking or running on the grid (hero or monster, model
  or sprite) kicks a small, soft puff of grit at each footfall (`footsteps::Footsteps`, fed each
  frame from `VfxStage::set_figures`, drawn after the dust motes). Steps come from the distance
  travelled (the clips' foot contacts are not exposed): one every 0.7 m, 1.0 m faster than
  2.5 m/s, the first half a step in, alternating 0.12 m to each side of the path, on the grid's
  floor under the foot (a sprite's hop does not lift it). A puff is 0.32 m wide and 0.22 m tall
  for a Medium walker (0.6 to 1.8 times by size, 1.25 times running), lasts 0.7 s, swells,
  drifts back and up a little and fades, at most 0.22 strong (capped 0.25) in the `physical`
  family, which the `Puff` mask turns earthen. A figure that falls prone, down or dead lands in a
  1.6 times puff lasting 0.9 s. A move of over 2.5 m in a frame (a teleport) kicks nothing. At
  most 48 puffs live; a new one replaces the oldest. The scene's `footsteps.strength` (0 to 1,
  default 1) scales them: the church 0.5 (grass), the barn 0.8. Each walk with footfalls is
  logged once when it ends: `feel:footsteps` part `walker:<id>/steps:<n>/strength:<s>`, at the
  walk's start with its length. Wiring (the stage, the scene setting, the floor) is in the
  coordinator's patch `artifacts/tmp/footsteps/app.patch`.
- **Gaps.** Diagonal steps are longer than straight ones at the
  same step time (slight skate). The bought clips hold no weapon or bow mesh. The fall travels
  back about a square, so a figure dying beside a wall or another may overlap it. Generated textures are decoded in the browser, a GLB is parsed
  on the page's thread (a short stall per character as each arrives). No get-up clip (a blend
  stands in), victory, climb or jump states yet.

## Anti-aliasing

Owner request (2026-12-08): "add another agent for antialiasing of the polygonal models". With
the camera close, the six skinned heroes showed stair-stepped silhouettes and shimmer on thin
parts (weapons, hair, fingers) and on their glossy highlights.

- **Chosen: MSAA 4x on the figures alone, plus specular anti-aliasing and anisotropic
  filtering.** The jaggies are geometric edges (silhouettes, thin limbs and weapons are triangles,
  not cut-outs), which only more coverage samples fix cleanly and stably frame to frame; MSAA
  shades once a pixel, so the figures' fragment cost barely changes. The shimmer inside the
  figures is the Blinn-Phong highlight (power up to 514 at roughness 0.25) narrower than a pixel,
  which MSAA does not touch, so the highlight is widened by the normals' change across a pixel.
- **How it draws** (`aa.rs`, `model_stage.rs`, `model.wgsl`, `aa.wgsl`). The figures are shaded
  (`fs_model_layer`) into their own four-sample Rgba16Float layer, cleared transparent, with its
  own four-sample depth that sorts them among themselves; the scene's one-sample depth (splats,
  bases), bound as a texture, hides a fragment pixel by pixel, so splats in front still occlude
  them. UVs are interpolated at the centroid, so an edge sample never reads past its UV island.
  The layer resolves (box mean) to one sample, which carries each pixel's coverage in alpha; a
  second, one-sample pass (`fs_model_motion`) writes the figures' depth and velocity for the
  effects and the motion blur, then the resolved layer is blended over the scene (one, one minus
  alpha) inside the figures' screen rectangle only (`aa::screen_rect`, a sphere of 1.25 heights
  round each figure's middle). The multisampled targets are discarded after the resolve and
  dropped while anti-aliasing is off.
- **Scene edges** (`post.wgsl`). The compositor smooths high-contrast diagonals along
  their edges in the resolved scene. It leaves depth, velocity, straight edges and the text
  overlay alone. Use the Scene edges slider or `?edges=0` to compare with it disabled.
  The default strength is 0.8 and the range is 0–1. Figure multisampling is independent.
- **Specular anti-aliasing** (`aa::widened_alpha2`, Tokuyoshi and Kaplanyan's screen-space
  normal variance): alpha squared gains `2 * 0.25 * (|d n|^2 + |d m|^2)` across a pixel (vertex
  normal `n`, normal-map vector `m`), at most 0.18, and the peak is scaled by the power ratio
  (`aa::highlight_scale`) so a widened highlight reflects the same light. Toksvig from the
  mip-averaged normal's length is not used: the close camera samples mips 0 to 1, where the
  screen-space term already covers the normal map's detail; it is the cheap next step if distant
  figures still sparkle.
- **Filtering.** The figures' sampler filters anisotropically (16x, WebGPU's most); base colour,
  normal and roughness already have their mip chains (`vfx_stage::write_layer`).
- **Rejected.** Alpha-to-coverage: every base colour is an opaque JPEG and the materials are
  opaque, so nothing is alpha-cut. A post FXAA/SMAA restricted by a model mask: blurs texture
  detail, does not steady sub-pixel limbs from frame to frame, and needs a target and pass the post
  owner holds. Analytic edge softening in the shader: does not reach interior silhouettes or thin
  parts.
- **Cost.** Expected 0.4 to 0.8 ms of GPU at 1080p on a desktop GPU, inside the 1.0 ms budget:
  the layer pass shades as before plus edge-sample writes into a fast-cleared target, one resolve,
  a second vertex skinning (about 350,000 triangles for six heroes) with a one-texture fragment,
  and a composite over the figures' rectangle only. Memory: about 115 MB at 1080p (66 MB colour
  and 33 MB depth at four samples, 16 MB resolved). Measure with `perf:frame`'s `gpu-models-us`,
  switching the mode.
- **Switch and logs.** The tool panel's "Figures" section (shown with the dev panels) has an
  "Anti-aliasing" toggle; the page starts with it on. Each mode drawn is logged once as `feel:aa`
  (part `multisample` or `off`). The browser checks the anti-aliasing pipelines in their own
  error scope: refused, they are logged as `anim:failed:aa` and the figures are drawn one sample a
  pixel; a refused figures' shader still leaves them sprites.

## Scale

Owner, 2026-12-08: "character scale relative to each other and relative to the environment seems
improperly scaled". Reviewed by measurement (scratch tools and logs in
`artifacts/tmp/scale-review/`).

**The scans are metric.** World space is the splat turned half a turn about Z, unscaled; the
voxels and the 5 ft (1.524 m) grid share it. Doorways measured in the collision voxels, clear
height over the floor (`every_scanned_doorway_is_a_door_s_height`, df-battle-host):

| Level | Reference | Measured |
|---|---|---|
| Barn `58d333ae` | partition door at (0.2, -1.0), 4 m wide | 2.25 m |
| Barn | side aisle ceilings; nave 6.1 m wide, eaves 4.75 m, ridge 8.0 m, bays 3.5-4.9 m | 2.2 m |
| El Romeral `b0ff3cb9` | door between rooms at (11.7, 0.0), 0.8 m wide | 2.1 m |
| Office lobby `942c5f7e` | entrance opening at (-13.05, 13.2); mezzanine over the floor | 2.5 m; 3.3 m |
| Church `34eb266d` | a ruin: no standing doorway; terrace 2.6 m, a tree 10-12 m | - |
| Ghost town `fb3b5ed5` | no standing doorway; a car about 4.5 by 2.2 m from above | - |

So no level needs a scale factor, and the square stays 1.524 m (the scene manifests'
unused `BattleGrid.square_size_m` said 1.5; now 1.524).

**One height rule.** Every figure kind stands by `assets/battle/data/heights.json`
(`figures::heights`, built into the page and the host): a species at its size (SRD 5.2.1 gives
each species' height range in feet; the figure stands at a typical height inside it), else the
creature's size. A model's manifest names its hero sheet's `species` and `size`; it has no height
of its own. Pictures and stand-ins stand at their size's height, which is a human's of that size,
so a human hero drawn as a picture (Tamsin) and one drawn as a model match.

| Figure | Species, size | Rule (m) | Was drawn (m) | Drawn standing / combat stance (m) |
|---|---|---|---|---|
| Maren | tiefling, Medium (4-7 ft) | 1.75 | 1.70 | 1.75 / 1.53 |
| Kaelen | human, Medium (4-7 ft) | 1.75 | 1.80 | 1.75 / 1.56 |
| Lyra | human, Medium | 1.75 | 1.70 | 1.75 / 1.54 |
| Bram | orc, Medium (6-7 ft) | 1.95 | 1.90 | 1.95 / 1.71 |
| Wren | dwarf, Medium (4-5 ft) | 1.40 | 1.30 | 1.40 / 1.28 |
| Vex | human, Small (2-4 ft) | 1.10 | 1.20 | 1.10 / 0.98 |
| Tamsin, a Medium stand-in | human, Medium | 1.75 | 1.70 | 1.75 |
| Small picture or stand-in (goblin) | Small | 1.10 | 1.35 | 1.10 |
| Large (ogre, 2 by 2) | Large | 2.80 | 2.60 | 2.80 |
| Tiny, Huge, Gargantuan | size | 0.6, 4.5, 6.0 | 1.0, 3.6, 4.8 | same as the rule |

A model's skinned bind pose measures its rule height exactly; its combat stance crouches to 0.87-0.89
of it, so a modelled hero reads about 12% shorter than an upright picture of the same height.
Bases cover 0.86 of their space (a Large one 2 by 2 squares). Figures stand on the floor: feet
0.02 m over it, a lying figure 0.04 m (`sprites::{FEET_LIFT_M, LYING_LIFT_M}`, followed by the
stand-ins, `animator::figure_matrix` and the models' contact shadow).

**Known gaps.** The page knows a combatant's size, not its species, so a non-human hero drawn as
a picture (Wren while her model loads) stands at its size's height. Sending a species or height
on `CombatantView` (host `view.rs`) and through `vfx_stage::FigureState` would close it. The
rules' Lua eye heights (`rules/grid.lua` `HEIGHT`: 0.6, 1.2, 1.8, 3.0, 4.5, 6.0 m) are a separate
table from this one.

**Where the fight stands.** Each battlefield is placed where its scan is sharp: a square is sharp
with at least 200 small (under 3 cm) opaque splats a square metre from 0.5 m under its floor to 3 m
over it, and at least 90% of a battlefield's open squares must be
(`every_level_s_battlefield_stands_where_its_scan_is_sharp`). Heat maps:
`artifacts/tmp/scale-review/<level>-sharpness.png`.

| Level | Was | Now |
|---|---|---|
| Church | 18 by 20 at (0.3, 17.5): fitted 16 by 18, 120 open, 81 soft (median 33 a m2) | 16 by 16 at (5.0, 9.0): fitted 10 by 16, 76 open, 2 soft (median 2765) |
| Ghost town | none (24 by 24 at its most structure, (15.9, -19.6)): 293 open, 135 soft | 12 by 12 at (14.0, -20.0), new `scenes/ghost-town.json`: 87 open, none soft |
| Barn, El Romeral, office lobby | sharp where they stood (10th percentile 1624, 7537, 1278) | unchanged |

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

## Battle animation TODOs

### Next combat review

1. **Verify planted feet through attack and recovery.** Recheck melee, shots, throws,
   casts, interrupts and the handoff to guard at 30 Hz on flat ground, ramps and stairs.
   Keep the skinned sole drift tests on both IK backends.
2. **Review every weapon grip immediately after footwork.** Enumerate the live weapon
   manifest, including aliases, versatile grips in both modes, left-hand items, shields,
   bow draw and release, crossbows, throws, staves, foci and unarmed transitions. Review
   both wrists and elbows from front, side and rear through idle, approach, windup,
   contact, parry, recoil, recovery, swap and drop. Measure local bend, twist, sudden
   rotation changes, hinge inversion, support-hand slip and palm-to-handle alignment.
   Check each rig and randomly generated proportions. Record failing frames and add
   regression cases to the shared solver. Keep the visual review open until the
   rendered fingers, sleeves and silhouettes agree with the numerical checks.
   - [x] Builds 256–258. Fit stowed props and ground contacts to the
     measured body. Test fall framing at three aspect ratios. In the tower
     replay (seed 32), compare events 72, 77, 82 and 83. The engine started
     four distinct moves. Vary the path at contact as well as the clip.
   - [x] Build 259. Reproduced the two dagger strikes at events 77 and
     84 of seed 87839033. The hinge passed while the elbow rolled above
     the shoulder-to-contact line. Guide the elbow relative to the torso.
     Six takes across five rigs reduced high-elbow samples from 389 to
     zero. Keep the two original clearance checks and check angled grips
     against the measured hand, including take 3 of the thrust.
   - [ ] Inspect both arms through the handoff to the unarmed combo,
     left-handed and newly generated proportions, and sparse frames.
   - [ ] Recheck recovery silhouettes, overlaps, first-use spell loads
     and the transition from a stagger into a cast. Inspect timing across
     action types with uneven frames and at the 30 fps target.
   - [x] Build 255, tower, seed 32. Use pelvis-local support for the
     belt sash and contact with the posed legs. Test the bend at 0.93,
     1.72 and 2.86 m. Resolve the cape against the floor with compression
     under the body and contact shading. Compare 254 frame 69 to 255
     frame 40 and 254 frame 90 to 255 frame 60. The long loop beneath
     the jaw is gone. Both hands stayed on the handle in 69 logged
     poses at 0.01 mm reporting precision. 274 focused checks passed,
     including 3,744 catalog fits on 18 rigs and 52 equipment entries.
     On 204 action frames the median was 36.5 ms, p95 37.2 ms, peak
     72.9 ms. The 33.3 ms target remains open.
   - [ ] Opus 5.5 requested revision on build 255. Check the sash from
     the side in the deepest bend (50 and 54), the cape at the thigh
     and shoulder, and the sling against the body and terrain. The
     dropped sword can balance on its edge. Review the shadow and the
     rectangular patch near Bram's leg in 71, the margin on the fallen
     figure, the first d20 near the shin in 92, and faded casters with
     solid shadows as the turn order comes back in 143.
   - [x] Builds 250 to 254, tower, seed 32. On a confirmed melee hit,
     rotate a raised blade clear of the chest before recoil. A two-hand
     guard uses the shoulder axis to preserve both arm chains. The last
     pre-contact projection placed Harl's guard base 72 px below the
     chest, up from 15 px on build 249 at 1280 x 720. Keep real parries.
     Check the falling sword separately from the last gripped frame.
   - [x] The camera leaves the tracking hold when the attack starts.
     Both heavy shots check the release and closing lens for the d20s.
     Fit damage against the current roll even on a same-frame handoff.
     Six frames of advantage dice crossed the TV margins on build 251.
     All 175 throw and result samples on build 254 have every die centre
     inside those margins. At the first damage reveal the three centres
     span 81 px, up from 10 px on build 252. These are centre projections,
     not a test of corner, boot or HUD occlusion.
   - [x] Build 254 shows damage at full opacity starting on the attack
     reveal frames 162 and 274. The damage result and reaction share
     frames 168 and 279. Carry the kept and dropped d20 faces through
     the cut. Use the same health colours as the HUD. Track reaction
     labels by combatant ID and posed head. The 219 frames across
     shoulder, landing and second cut had median 36.4 ms, p95 36.8 ms
     and peak 72.8 ms in the private capture. All 273 focused tests
     passed. Web Clippy and formatting checks passed.
   - [ ] Build 254, Opus 5.5 requests revision. Prioritise the flat
     cape on the fallen knight (capture 90) and the thin blue loop by
     the attacker during the bend (59 to 90). Compare isolated layers
     and an orthogonal view before changing geometry. Verify separation
     of the dropped sword, stowed crossbow and fall. Review contact shadows.
     Check the first d12 sample against the defender's moving boot (130).
     Check full dice paths and silhouettes, distinguish 6 from 9, separate
     touching dice, and source modifier names from rules where available.
     Review projected face and shin overlaps, hit strength in the two
     reactions, and the occasional ground smear on the return shot.
   - [x] Builds 248 and 249, tower, seed 32. Follow the original two-hand
     motion below the strike instead of retargeting the chest on recoil.
     Keep the measured palms on the same shaft. Reserve the handle behind
     the support hand and clear the torso and floor with the loaded mesh
     bounds. No character IDs or fixed world-space reach in the correction.
     The greataxe and maul tests sample 108 combinations of the heavy,
     charge and return takes across 16 built-in rigs and two target height
     variations. In 2,700 poses the minimum shaft distance from the torso
     axis went from 0.002 to 0.383 shoulder spans. Below-floor samples
     went from 38 to zero. The worst impact error was 3.8 mm. Separate
     catalogue coverage includes 3,744 fits on 18 rigs including two
     unregistered local GLBs, and 1,168 moving grips on 16 built-in rigs.
     These checks cannot rule out contact with arbitrary costume geometry.
   - [x] Build 249, second shot has more room above the overhead motion.
     All 70 sampled grips stayed centred at 0.01 mm logging precision.
     Damage starts with the reveal on frames 472 and 582. The results
     and reactions appear on frames 479 and 588. Captured 212 frames
     between the two shots at 35.3 ms median, 36.4 ms p95, 89.2 ms peak.
   - [ ] Opus 5.5 requests revision on build 249. Separate Harl's guard
     from the flash so the killing hit reads as a body shot. Check
     Corvin's boots against the projected d20 pair in the return shot
     (frames 101 and 115 of the capture). The Impact landing window
     penalizes horizontal movement outside 50 to 56 percent of the view.
     Check the whole throw and the moving camera before changing it.
     Keep the trail inside the top matte, the stowed bow off the face,
     and the reaction text tied to the moving head. Review the dark
     armour and flat cape against the landing shadow. The ground streaks
     also occur with motion blur disabled. Check splat detail and grading
     before attributing them to post processing. Review the long frame.
   - [x] Build 247, tower, seed 32. Sashes and scarves no longer get
     cloak clearance. The shoulder view keeps the weapon core visible
     in motion. All 218 logged primary prop samples had a ready mesh.
     Both hands were centred in 70 two-hand measurements. Damage starts
     on frames 184 and 293 as the d20 reveals. The damage result and
     reaction appear together on frames 189 and 299. Median frame time
     35.5 ms, 95th percentile 36.6 ms, peak 71.3 ms in the two shots.
   - [ ] Build 247, Opus 5.5 requests revision. At frames 37 to 41 the
     raised axe blends into rubble. Separate the edge with grazing light,
     check projection through the overhead lift, and reserve space under
     the matte for the tip trail. Compare the second cut return at 119
     and 125 to the first follow-through using the actual motion clip.
     Review ground streaks with the shutter disabled, the fallen shadow,
     face washout on Corvin, sash and rage attachment during the bend,
     the fading rail, and separation of dice, card and boots. Check other
     body scales before adjusting the shared solver. The changed lens
     angle and animated matte are intentional.
   - [x] Builds 241 to 243, tower, seed 32. The swing history follows
     the world path of the rendered edge. Impact lights use the first
     contact. The second push waits for the raised blade to descend.
     Both damage rolls start on the attack reveal frame (199 and 308).
     The HP strip preserves the kept d20, the mixed die sizes and Frenzy.
     All 70 recorded two-hand samples have both grip centres on the handle
     at 0.01 mm precision. The stow audit passed 22 character setups.
     The full catalog passed 3,744 size and hand variations across 18 rigs
     including two custom GLBs. The motion test covered 1,168 hand and
     item combinations on 16 rigs, 78 frames each. These checks cover
     joint limits and placement. They cannot prove finger visibility.
   - [ ] Opus 5.5, build 243. Investigate the lost axe silhouette at
     frame 40, the bow gap above the shoulders at 64, and near-edge-on
     wind-up at 106 to 110. Check cloak versus sash spacing, fall notice
     timing, the rail fade and the second dice throw near the boots.
     Check distant sky detail and corner blur against the source scan.
   - [x] Build 240, tower seed 32. Measure the closed fingers in hand
     bone space through the final elbow pass. All 36 greataxe and maul
     cases on the 16 rigs pass. At events 128 and 135 the 72 acting
     samples have both centres on the handle to 0.01 mm log precision.
     The second swing now clears the face in the raised pose. Both
     attack results hand off to damage on the same frame (228 and 338).
   - [ ] Review the same events from the far side at contact and through
     recovery. Separate visible overlap of hands and blades from real
     surface penetration. Check the edge-on wind-up, sash silhouette,
     cape under the fallen figure, glove visibility during the hunch,
     ground contact shadows and the location of the bright arc and sparks.
     Keep die values legible through rolls and identify the retained d20
     and source of bonus dice without adding a delay. Recheck the top
     matte fade, attack card over boots, ground smear and distant horizon.
     Opus 5.5 still requests revision. Median capture interval 35.3 ms.
   - [ ] Build 234, tower seed 32, events 128 and 135. In the second
     wind-up the axe covers Bram's face. The support glove disappears
     behind his torso in profile. Check the skinned palm on the shaft
     from a reverse angle through recovery before changing the solve.
     Review the stowed gear silhouette, trail contact, amber foot glow,
     dice shadows and tags, floating defeat label, terrain streaks and
     face lighting across the cut. Check the turn-order resize and the
     first legible attack card frame. Opus 5.5 still asks for revision.
   - [ ] The live idle check passes 64 combinations. The separate stateless
     idle audit still flags 78 greataxe turns and seven ogre longsword
     translations. Check the unsmoothed placement path without removing
     either test or relaxing the thresholds.
   - [ ] Build 230, tower seed 32, events 128 and 135. Compare the
     shoulder and counter angles with a reverse view of the support glove.
     At frame 277 Harl's sword tip is 44.6 cm off the line between the
     torsos but aligns with Bram's face on screen. Log the full segment
     against the attacker's head before changing the grip. Both axe blows
     read as thrusts. Check edge orientation through the swing, the spark
     against the surface hit, the bright bow straps and the red thigh haze.
     Check the stiff landing and cape at event 134 and scale the next
     flinch against the actual HP loss and remaining health.
   - [ ] For seed 32 on 2828afe4, replay Bram versus Harl at events 128–134
     from the opposite side. Check the axe at the face, the sword at the
     shoulder, the lower-left result card over the follow-through and the
     rear boot against the ground through the fall. Measure actual depth
     before treating overlapping silhouettes as penetration.
   - [ ] In the build 210 replay the first hit and Frenzy share frame 187.
     Check the support glove against the tunic during recovery from a
     second angle. Check the open hand in Corvin’s flinch at event 136.
     Repeat with generated proportions and transitions between held items.
   - [ ] Review the settling boots, cape and stowed gear during Harl’s fall.
     Measure time balanced on end for the dropped prop. Check focus on the
     landing, the disappearing dice at the cut and the floating HP text.
     Check the maximum HP in the result strip at both 720p and 1080p so
     20 → 13 of 52 is unambiguous even for a long generated name.
   - [ ] Build 211 TV capture, seed 32, frames 187–196. Follow Bram’s
     support glove behind the tunic on recovery. Inspect the head turn
     during the 117 ms gap after contact. Check the dropped sword against
     Bram’s shin in depth, then Corvin’s blade against the axe at frame 282.
     Separate an overlap in projection from an actual mesh intersection.
     The critic also flagged a stiff cape, a soft face at the cut to Harl,
     the bright foot aura and a missing defeat caption after the HP strip.
   - [ ] Repeat the boot contact review on a step edge and during a
     recoverable fall. The build 211 correction covers the death pose only.
     Test the transition through sleep and a terrain change on a settled body.
     Compare a second camera angle before attributing a gap to the animation.
     Check the terrain mesh against the splat where the contact shadow lands.

3. **Film hits, damage and death in widescreen.** Fade the turn order and turn strip
   on confirmed hits by either side. Keep the bars up through damage numbers, recoil,
   passive damage, splash and the final fall insert. Check that no HUD flash separates
   the hit and death, and the bars never cover a result. Retest misses, combinations,
   pause, restart and reduced motion on TV.

4. **Review timing for every action on TV.** Keep a separate open case for each Lua
   action and alias in `rules.actions.HANDLERS`, turn action, reaction, feature and
   monster ability, every attack mode, spell, status and every motion take. Rebuild
   the inventory as content changes. Include runtime-generated combinations, fallback
   clips and actions that never appear in the default 10v10. A missing cue or
   unreachable action stays open with its reason. A representative clip cannot
   clear the rest of a group.
   - [ ] Export a local TV timeline for each run with
     `python crates/df-battlefield/review_battle.py <host.log> <timeline.csv> --actions <actions.csv>`.
     The actions sheet gives each rule event its own row. Group by span to see a
     cast and each target together. Compare the attack reveal frame with the damage
     start frame, then check damage reveal against the HP change and reaction. A
     blank means no matching record. For area effects, follow `area_cast_seq` to the
     cast and `shared_roll_seq` to the single owner of the save or damage throw.
     The other targets keep their own results. A missing or ambiguous throw has
     no owner. Dice counts use projected centres only. Check
     the footage for occlusion. Lens and workload samples follow every submitted
     frame. Compare visible figures, active cloth and CPU figure placement with
     GPU timing samples in the perf channel. The model count is separate from
     the rule sequence. A `stale_snapshot` records a discarded rollback within
     the same music epoch.
     For moving and acting figures inspect `rig_pose` after the final arm fit.
     Negative bend indicates a reversed hinge. Elbow and forearm distances use
     shoulder widths from the trunk axis as a clipping check. Verify mesh contact
     in the footage. Compare sole positions in world metres only for the same
     actor, side and probe index during support. Ignore the swing and toe-off.
     During an advance, `arc` gives the planned lift of that foot in metres.
     `gap` gives the height of the lowest world-space probe above the floor
     at that probe. On a slope another probe may be closer to its local floor.
     The native slope tests check all probes against their local floor.
     For active death falls, inspect `fall_pose`. Its `left` and `right` fields
     are the minimum signed clearances in metres across each boot’s weighted
     probes, sampled after the final pose correction against the local floor.
     Negative means below the surface. An airborne foot should have positive
     clearance. The trace stops when the renderer reuses a settled pose.
     `support` and `close` report the off-hand IK and finger closure weights
     for the held item. Both rows carry the same values. Review the actual
     palm and handle in profile even when the weights are one.
     Use one TV per test host. Group by page session, reset epoch, action span and
     sequence. Compare the original `action_selected`, `action_span` and `rule_event`
     entries with the TV receipt. Host events are ordered by the rules. Their
     display anchor is the first receipt on the page, never a measured server time.
     Check all warnings and the log tail before reviewing a take.
   - [ ] Follow `roll`, `verdict`, `exchange`, `landing` and `motion` plans into
     dice and effects start/reveal/end, actual motion cues, `shown` HUD changes,
     audio offsets and the enclosing `frame` records. The page clock runs during
     pauses. The play clock pauses. The stage clock also slows for reactions.
     Use the stage column on frames for comparisons with stage targets. Audio
     offsets use Web Audio latency estimates. Check the recording for actual sync.
     A frame records submission, not a measurement at the TV panel. Baselines
     describe already-resolved history. A closed page can lose its final batch.
     Local TV capture is automatic on loopback. Use `review=0` for overhead checks.
   - [ ] Record the level, seed, event sequence, participants, rig sizes, loadout,
     move, clip variant and replay time. Inspect the TV replay at actual speed
     and frame by frame. Record frame times at 30 fps, including skips and stalls.
   - [ ] Compare host events, the stage clock and what the viewer actually sees and
     hears. Mark anticipation, foot plants, hand contact, launch, travel, intercept,
     contact, hit stop, reaction, recovery and the next action. Check camera motion,
     focus, cuts, bars, HUD, sound effects and music against those same frames.
   - [ ] Recheck the Broken Tower, seed 32, round 7, events 936–940. On the
     recorded 30 fps TV run the hit and damage start map to frame 900. Both d8
     centres stayed outside the shot through all 16 rolling samples and returned
     on frame 916 with impact, recoil, HP text and the damage reveal. Inspect the
     camera handoff, d20 face versus kept roll, HUD fade, bar drain, string hand,
     actual contact and ground shadows at full frame rate. Compare the hit sound
     against submission and recorded playback. The sampled stills cannot prove
     contact or audio sync. Keep this case open until the roll reads on TV.
   - [ ] Verify initiative, approach, walk through sprint, stops, turning, equip,
     stow, multiattack, interruptions, opportunity and readied reactions, parry,
     block, dodge, cast, summons, teleport, reinforcements, healing, knockdown,
     saves, death, recovery, turn handoff and victory. Include overlapping actions.
   - [ ] Check hit, miss, critical, advantage, disadvantage and saves. Confirm the
     damage roll starts as soon as a hit resolves. Check every target of a burst,
     chained attacks, passive damage, status ticks and expiry separately. Keep the
     camera on the right participant and the letterbox through damage and the fall.
   - [ ] Retest cold and warm loads, crowded and sparse scenes, slow motion, pause,
     resume and replay. Record early or late offsets, duplicate cues, dead air,
     clipping and any missing feedback. Fix, replay the same case and retain the
     before and after evidence before closing it.

### Motion coverage

The 2026-12-13 inventory of `assets/battle/models/motions.json` contains 468 clips.
Of 224 move and weapon class combinations, 93 have just one take.

The database includes procedural `equip` and `stow` for every weapon class.
Long thrown items use a second take for the back sling. The release marker
times the handoff. The renderer mirrors off-hand props, keeps feet on their
current gait and yields immediately to a fall or combat action. To regenerate
these takes, run `cargo run -p df-anim --example build_motion_database -- --equipment assets/battle/models`.
The regular database build also generates them.

The local TV demo accepts `rev=latest` to request fresh renderer and stylesheet
URLs on each load. Numbered revisions are cache keys. The dev host polls the Lua
sources as play advances. A changed Rust move key requires rebuilding the host
and renderer together because both validate the motion index.

- [ ] **Prioritize getting up.** Review the five face-up and five face-down takes already
  indexed. Check which ones play after a knockdown, stabilization and revival. Fill gaps
  for side falls, kneeling, injured rises, quick recoveries and getting up with occupied
  hands. Match the start to the actual grounded pose and finish in the equipped stance.
- [ ] **Expand the motion database.** Audit missing moves, unusable takes and single-take
  combinations by body type and equipment. Add distinct left and right reactions, parries,
  dodges and recovery variants. Track which clips ship and which the engine selects.
- [ ] **Smooth the blends.** Add transition clips where the source poses or velocities
  do not match. Cover fall to prone, prone to rise, rise to guard, guard to locomotion,
  gait changes and attacks interrupted by hits. Preserve planted feet, grip and facing.
- [ ] **Verify in battle.** Replay transitions on different body sizes and loadouts at
  normal speed and frame by frame. Check for sliding, snapped joints, repeated takes,
  clipping and movement between grid cells. Record remaining gaps and fallback use.

## The motion engine (owner request, 2026-12-12)

The page can drive a rigged figure with `df-anim`'s `MotionMachine` over the motion database
instead of the manifest's clips. `manifest.json` names it:

```json
"motions": { "index": "motions.json", "driver": "engine" }
```

`driver` is `engine` (the default) or `clips` (the page never fetches the database and every
figure plays the manifest's clips as before). With no `motions` entry there is no engine.

- **Behind `Animator`.** `Animator::attach_engine(machine, weapon_class, square_m)` gives a figure
  its machine. While it stands, the machine poses it: the stance, walking and running at the
  figure's real pace over the ground (`set_speed`), and cued moves, with the weapon class set so it
  carries its weapon. The table's state machine keeps the state and the times (weapon placement, a
  thrown weapon's release and the camera read them). A figure with no machine, lying, or playing
  an act no cue replaced is posed exactly as before; the two poses change over in 200 ms
  (`HANDOVER_MS`), and moves inside the machine are eased by the machine alone.
- **Stance and weapon shown.** The machine is the one for the class of the weapon shown in the
  figure's hand. The shown weapon changes when a feed line is read (ahead of its act); on the
  next frame the figure stands ready the machine is changed with it
  (`Animator::attach_engine` on a figure that has one), the cues waiting on it stay, and the
  figure eases from the old stance into the new one in the same 200 ms, never through the
  manifest's clips. Only a cued move that plays is first let end (`Animator::engine_mid_move`).
- **Arms and weapons** (`weapon_hold`). While the machine has any of the pose
  (`Animator::arms_by_hold`: its share over 0, the figure standing and not a ragdoll), the page
  runs none of its older arm and weapon corrections: the low guard, the bow draw, the striking
  reach and the thrown point solved toward tuned offsets, the two-handed chord hold with its
  weapon-hand pull, guard levelling and settling, the aim arcs and the body clearance of a held
  weapon. In their place it holds each weapon with `df_rig::hold`, in this order each frame:
  machine pose, feet, then `FigureHolds::pose` (the weapon in the hand its loadout socket names,
  measured once per character as `FigureHands`; `WeaponHold::aim` with the play clock's step;
  `steady_off_hand` for a weapon in both hands; `ShieldStrap::face_out` for a shield), then the
  skin. One hold per figure and loadout slot is kept across frames and made again only when the
  weapon, its hand, its size or its number of hands changes. The weapon is drawn at the frame
  the hold returns, at the hold's own girth (a bow keeps its mesh's, which its limbs and string
  ends are shaped at). The fingers close on the handle on the figure's own copy of its model's
  positions and normals (`finger_closing`, `closed_skin`), written again when the closing
  changes by a fiftieth. A bow's string runs to the string hand while the shot's draw is on and
  that hand is behind the string within 0.6 bow lengths (`held_bow_string`). During the draw,
  `HeldPose::sight_bow` turns the spine and both hands together to put the nock and arrow rest
  on the line to the target chest. It preserves planted feet and the tracked gaze. The last
  drawn nock determines the flight origin (`VfxPlay::align_arrow`). The action clock
  leads the short authored release with a gradual lift of the arms. The shaft
  follows the moving torso during the impact effect. A stagger keeps the legs
  near the planted guard and lets the chest and head carry the reaction.
  A strapped shield adds its
  guard to the left arm while the main hand keeps its own stance. On a measured, continuous
  staff or polearm handle, the supporting hand can slide toward the other hand as it reaches
  or the shaft passes behind the chest. A hand that cannot be measured, a book or other shield-class thing carried
  in a hand, and everything stowed keep the socket placement. A figure the manifest's clips
  pose (driver `clips`, no machine, an act no cue replaced once the hand-over is done, the
  ragdoll) is posed and armed exactly as before.
- **Cues.** A feed line's `motions` (`wire::MotionCueView`, `planning/battle-lua.md`, "Motion
  cues") name a move for a figure. The cue takes the place of the figure's act on that line and is
  fitted to the act's time (`motion_driver::fit_cue`). A move plays at its own pace, never slower:
  an actor's move waits in its stance and starts so its release falls where the act's does, so
  dice, projectiles and contact keep their moments; a move whose release comes later than the
  act's is hurried by a quarter at most. The move can start up to 120 ms early when the
  feed has enough lead time and no explicit delay. The log records any remaining lateness. For a scripted parry or dodge, `after_defence_ms` delays the attacking act and
  its effects together if the defender needs more time to reach the peak at contact. A defence
  uses the same hurry limit. Other cues start `delay_ms` after the figure's moment. The table's act keeps the
  feed's clock whenever the move starts. A cue with no act (a cheer, a stop) plays when its line
  is shown. Each cue id plays once.
- **Falls and recovery.** The rules change of condition starts the selected whole-body
  knockdown or collapse alongside the ragdoll. Over the first 320 ms it hands the body to
  physics. An already fallen figure that dies releases its defensive reflex without replaying
  the fall. To stand, `RagdollRecovery::plan` picks the front or back get-up from the settled
  chest orientation, aligns the hips to the selected take and blends back to the live mover.
  Missing clips leave the physics fall and synthesized recovery available.
- **Falling back.** A cue the machine cannot play is played as the act it replaces, as before the
  engine, and logged with why: `no_machine` (the figure has none: a figure not drawn as a rigged
  model, such as the wolf, plays nothing and is logged the same), `not_loaded` (its clips had not
  arrived by its moment), `not_standing`, `refused`, `fall` (no physical transition for the
  cue), or the database's reason (`unknown_move`,
  `no_motion`, ...). Every cue the host sends leaves a log entry on the page.
- **Fetching.** The database is 36 MB, never fetched whole. After the manifest: the index
  (`motions.json`), then victory, fall and recovery takes and their required rest poses.
  Per drawn figure: its stance, gaits and its weapon class's own moves
  (`MotionLibrary::missing_for_figure`), once per file. Any other clip on the first cue that
  names it; a cue waits for its clips until its moment, then falls back. The host serves the
  database's clip files from the models route (`/battle/models/motions/<id>.clip.json`), only
  those the index lists.
- **Logs** (the page's effect log, `motion_driver::motion_entry`): recipe
  `motion:<figure>:<move>`, part `cue:<id>/take:<n>/driver:<engine|ragdoll|clips>/why:<why>`.
  Physical cues log a start with reason `physical`. Machine moves record a start and
  an end with `at_ms` and `duration_ms`. A machine's start adds its fit:
  `/rate:<pace>/start:<ms after the figure's moment>/late:<ms its key moment falls after the
  feed's>`. Start whys: `cued`, `looped`, or a fall-back reason above. End whys: `finished`, `stopped`, `interrupted`, `down`. A figure given its machine logs
  `motion:<figure>:engine` with `class:<class|none>`.

The choreography checks the creature's body before assigning a humanoid move. The wolf
keeps the page's quadruped animation. Missiles without a live string still use the act's
release pose for their starting point.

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
   with tests that move a clip between two rigs of different proportions: done 2026-12-08.
4. Skinned figures on the battlefield: done 2026-12-08.
5. Feed-driven animation states with crossfades: done 2026-12-08.
6. More characters: Kaelen, Wren, Vex, Lyra and Bram rigged the same way and tested with Maren's
   clips (directions, feet on the ground, heights, the native walk cross-check): done 2026-12-08.
   Tamsin (hero-5) has no model and keeps her sprite.
