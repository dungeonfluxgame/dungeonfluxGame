//! The motion database: imported base clips indexed by weapon class and move, fitted for the
//! [`MotionMachine`](crate::MotionMachine), and the one front door to all of a figure's motion.
//!
//! # The front door
//!
//! A caller holding a [`MotionDatabase`] asks by typed keys only (a df-rig
//! [`WeaponClass`](df_rig::WeaponClass), a [`MotionMove`], a [`MotionFit`], a
//! [`PaceLevel`](crate::PaceLevel)); a string is only ever a key read from the index file:
//!
//! * [`MotionDatabase::load`] reads and validates the whole index and every clip file, and
//!   reports every problem at once
//!   ([`AnimError::InvalidMotionDatabase`](crate::AnimError::InvalidMotionDatabase));
//! * a caller that cannot read every clip up front (a page) makes it of the index alone
//!   ([`MotionDatabase::of_index`]), asks which clip files it lacks
//!   ([`MotionDatabase::missing`], [`MotionDatabase::missing_for_machine`],
//!   [`MotionDatabase::missing_for_move`]) and gives each as it arrives
//!   ([`MotionDatabase::insert`]); until then a move is refused as
//!   [`AnimError::MotionNotLoaded`](crate::AnimError::MotionNotLoaded), naming the file, and once
//!   every clip is in the database is the loaded one. Nothing here reads a file or the network;
//! * [`MotionDatabase::answer`] gives everything about one move in one [`MotionAnswer`]: the
//!   shared clip, whether it takes the whole body or the upper body (and through which mask),
//!   when its blow lands or its evasion peaks, how long it is, how far it travels, the guard
//!   it starts from and returns to, what the build did to its source, and where it came from
//!   and under what licence;
//! * a move has one take or several, best first, and the caller chooses: `answer`,
//!   [`MotionDatabase::answers_to`] and [`MotionMachine::play`](crate::MotionMachine::play) take a
//!   `variation` the caller owns (a `u64`: 0 the best take, any other number that take modulo the
//!   number of takes), and the answer says which take it is of how many. Nothing in here is random;
//! * fallbacks are decided in one place: the weapon class's own clip of the move, then the
//!   class's own clip of the weapon move standing for a catalog move
//!   ([`WeaponMove::standing_for`]), then the same two for any weapon, then
//!   [`AnimError::NoMotion`](crate::AnimError::NoMotion) naming the class and the move;
//! * [`MotionDatabase::weapon_classes`] and [`MotionDatabase::moves`] list what it holds,
//!   [`MotionDatabase::moves_of`] one kind of it (every dance, every taunt) and
//!   [`MotionDatabase::spells`] the spells of a shape ([`SpellQuery`]), and
//!   [`MotionDatabase::answers_to`] pairs an attack with every defence that answers it, each
//!   with the lead that puts the defence's evasion peak on the attack's release;
//! * [`MotionDatabase::machine`] builds a figure's ready [`MotionMachine`](crate::MotionMachine)
//!   (its guard, its gaits, its weapon class and hand), and
//!   [`MotionMachine::play`](crate::MotionMachine::play) plays a move on it by its typed key.
//!   Every figure shares the database's clips and gait cycles: nothing is copied.
//!
//! ```
//! use df_anim::{
//!     AnimError, BodyProportions, Handedness, MotionDatabase, MotionFit, MotionMachineConfig,
//!     MotionMove, PaceLevel, StrikeDirection, WeaponMove,
//! };
//! use df_rig::WeaponClass;
//!
//! fn swing_and_dodge(database: &MotionDatabase, hip_height_m: f32) -> Result<(), AnimError> {
//!     let blade = Some(WeaponClass::TwoHandedBlade);
//!     let body = BodyProportions::standard(hip_height_m);
//!     let config = MotionMachineConfig::default();
//!     let mut attacker = database.machine(&body, blade, Handedness::Right, config)?;
//!     let mut defender = database.machine(&body, blade, Handedness::Left, config)?;
//!     let cut = MotionMove::Weapon(WeaponMove::Strike(StrikeDirection::Down));
//!     // The caller owns the choice among a move's takes: 0 is the best one.
//!     let variation = 0;
//!     let attack = database.answer(blade, cut, MotionFit::WholeBody, variation)?;
//!     let defences = database.answers_to(&attack, defender.weapon(), variation)?;
//!     let Some(dodge) = defences.first() else {
//!         return Ok(());
//!     };
//!     // Both start in step: whichever comes later waits out the lead.
//!     let (attack_at_s, dodge_at_s) = ((-dodge.lead_s).max(0.0), dodge.lead_s.max(0.0));
//!     let (mut time_s, dt_s) = (0.0, 1.0 / 30.0);
//!     let (mut struck, mut dodged) = (false, false);
//!     while time_s < attack_at_s.max(dodge_at_s) + attack.length_s {
//!         if !struck && time_s >= attack_at_s {
//!             attacker.play(database, cut, variation)?;
//!             struck = true;
//!         }
//!         if !dodged && time_s >= dodge_at_s {
//!             defender.play(database, dodge.answer.motion, variation)?;
//!             dodged = true;
//!         }
//!         let (_strikes, _evades) = (attacker.advance(dt_s), defender.advance(dt_s));
//!         time_s += dt_s;
//!     }
//!     attacker.set_pace(Some(PaceLevel::Walk2));
//!     Ok(())
//! }
//! ```
//!
//! # The file
//!
//! The clips are df-rig standard clips (bone turns and hips travel in hip heights, so any
//! profiled rig plays them). The index (`assets/battle/models/motions.json`,
//! [`MOTION_DATABASE_FORMAT`]) lists one entry a clip:
//!
//! ```json
//! { "format": "df-anim motion database 2", "clips": [ {
//!     "id": "two_handed_blade__strike_down", "file": "motions/<id>.clip.json",
//!     "kind": "attack", "weapon_class": "two_handed_blade", "move": "strike_down",
//!     "variant": 0, "release_s": 1.1,
//!     "fit": { "trunk_pitch_deg": 0.0, "cycle": null, "loop": null },
//!     "spell": null,
//!     "source": { "model": "...", "prompt": "...", "seed": 101, "licence": "..." } } ] }
//! ```
//!
//! An index of an earlier format is refused
//! ([`MotionDatabaseCause::UnknownFormat`](crate::MotionDatabaseCause::UnknownFormat)): the
//! build writes the whole index again.
//!
//! `kind` is a [`MotionKind`] key and must be the move's own; `weapon_class` is a df-rig
//! [`WeaponClass`](df_rig::WeaponClass) key, or null for a clip any weapon plays; `move` is a
//! [`MotionMove`] key; `variant` numbers the takes of one weapon class and move from 0, the best
//! (the build names take n over 0 `<id>-v<n>`); `spell` is what casting a spell looks like
//! ([`SpellShape`]: `hands`, `direction`, `effort`, `needs_free_hand`), null for any other
//! clip; `fit.loop` is the stretch of a dance that loops ([`MotionLoopCut`]);
//! `release_s` is when the blow lands (or, on a defence, when its evasion peaks: left out, the
//! peak is read from the clip); `fit` says what the build did to the source
//! ([`MotionImportFit`]); `source` says where the clip came from and under what licence
//! ([`MotionSource`]). `file` is whatever the caller's loader resolves: this crate reads no
//! path.
//!
//! [`MotionDatabase::load`] fits every clip once:
//!
//! * a stance or a looping state is closed into a loop (its last frames eased onto its first
//!   pose);
//! * a dance and a taunt end where and facing as they begin and are free between, and so is
//!   a spell whose hips turn 150 degrees or more, since the turn is the point of it: the
//!   place and the facing they end off by are taken out evenly along the clip, and nothing
//!   else of their turning is touched; a dance also gets its looping form
//!   ([`MotionFit::Loop`]);
//! * any other one-shot move that starts and ends on its feet keeps facing ahead: its hips turn at
//!   most 25 degrees from straight ahead, the rest of the source's turning taken out and its
//!   steps over the ground turned back with it (df-rig's `facing_held`; a generated strike
//!   turns its whole body up to 150 degrees and strikes that way), so a blow is delivered at
//!   what the figure faces and the figure ends facing as it began;
//! * an attack lands straight ahead: up to its release the figure is turned about where it
//!   starts (by no more than 45 degrees, and never so far that its hips face over 25 degrees
//!   off at the release) and its hips carried across what is left, so that its weapon hand at
//!   the release is on the line the figure faced, whichever way the source drifted as it
//!   struck; after the release both are eased out again;
//! * a shield is carried on the left arm: a clip played with a shield (the shield class's
//!   own, and the shield moves for any weapon) whose source blocks with the right arm is
//!   mirrored, and its answer names the arm ([`MotionAnswer::shield_arm`]);
//! * a guard's arms are posed by the rule of its weapon class, whatever the source did with
//!   them (a generated stance carries its weight well and its arms anywhere): the weapon hand
//!   low in front of its hip and the free hand lower, a shield's forearm level across the
//!   front, a bow lowered, a staff or a long haft across the body, each from the hips in
//!   shares of the body's own shoulder width and arm length, with half the clip's own sway
//!   of each hand kept; its legs, hips, spine and head stay the clip's. The two-handed
//!   blade's, the polearm's and the crossbow's stances, and the one for no weapon class,
//!   keep their arms (the crossbow's carried a little ahead of the belly);
//! * a dodge made on the feet gives no ground toward the attacker: what its hips travel
//!   forward of where they start is taken out (a duck ducks where it stands), so a defender
//!   never closes on the blow; [`MotionAnswer::travel`] says where each defence goes;
//! * a one-shot move is eased at each end onto the pose the body rests in there: the guard of
//!   its weapon class where it starts or ends on its feet, the database's lying pose where it
//!   starts or ends on the ground ([`MotionFit::WholeBody`]). A move for any weapon (a dodge,
//!   a flinch, a fall, a taunt, a spell) is eased onto the guard of the weapon class that
//!   plays it, fitted the first time that class asks for it, so every move a figure makes
//!   starts and ends in the one stance it stands and walks in;
//! * a move the machine plays over walking or running legs also gets an overlay form, its
//!   hips' turning made a trunk twist before the same easing ([`MotionFit::Overlay`]);
//! * a walk or run is sampled once into the gait cycle every figure's machine travels by.
//!
//! The clips are right-handed; a left-handed figure's machine plays them mirrored
//! ([`MotionMachine::with_handedness`](crate::MotionMachine::with_handedness)).
mod fit;
mod index;
mod measure;
mod moves;
mod query;
mod stance;
mod store;
mod types;

#[cfg(test)]
pub(crate) use fit::blocking_arm;
pub use index::{
    MOTION_DATABASE_FORMAT, MotionCycleCut, MotionImportFit, MotionIndex, MotionLoopCut,
    MotionRecord, MotionSource,
};
pub use measure::{loop_cut, spell_release_s, spell_shape};
pub use moves::{
    AttackLine, BlockLine, DanceMove, DefenceKind, Evasion, GaitMove, MotionDirection,
    MotionFamily, MotionKind, MotionMove, SpellDirection, SpellEffort, SpellHands, SpellMove,
    SpellQuery, SpellShape, StrikeDirection, TauntMove, WeaponMove,
};
pub use store::MotionDatabase;
pub use types::{MotionAnswer, MotionArrival, MotionDefence, MotionEntry, MotionFile, MotionFit};
